//! `foremain waits` (design 54): everything that waits at this moment, for
//! whom and how long, those past their limit first. Read from what foremAIn
//! already holds: the heartbeats of the live machines with their sessions,
//! job queues and free disk (45), the lanes' leases (45.4) and the last pass
//! of each `dag.graphs` program (43). Without `--keep` it reads and prints;
//! with it, and in the keeper's pass, it also writes the record of the waits
//! ([`record_path`]), so a wait keeps its start from one run to the next.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use clap::{Arg, ArgMatches, Command};
use foremain_core::fleet::{Lease, MachineFile};
use foremain_core::session_view::{self, JobKind, Rest, Row, View, ago};
use foremain_core::time::utc_seconds;
use foremain_workgraph::WorkGraph;
use foremain_workgraph::actual::PrFacts;
use foremain_workgraph::goldilocks;
use foremain_workgraph::reconcile::{NodeStatus, Outcome, Status};
use foremain_workgraph::waits::record::{Change, Record, VERSION};
use foremain_workgraph::waits::{self, Disk, Doing, Finished, Job, Lane, Node, States, Wait};

use crate::repo::{Ctx, Io};
use crate::say;
use crate::sessions::ctx::Ctx as SCtx;

/// The `waits` command.
pub fn command() -> Command {
    Command::new("waits")
        .about("Everything that waits now, for whom and how long, those past their limit first")
        .arg(
            Arg::new("format")
                .long("format")
                .value_name("FORMAT")
                .value_parser(["text", "json"])
                .default_value("text")
                .help("How to print it"),
        )
        .arg(
            Arg::new("keep")
                .long("keep")
                .action(clap::ArgAction::SetTrue)
                .help("Also write the record of the waits, as the keeper's pass does"),
        )
        .arg(crate::output::json_flag().help("The same as --format json"))
}

/// Run `foremain waits`.
pub fn run(m: &ArgMatches, ctx: &Ctx, io: &mut Io<'_>) -> u8 {
    match show(m, ctx, io) {
        Ok(()) => 0,
        Err(e) => {
            say!(io.err, "foremain waits: {e}");
            1
        }
    }
}

/// The record of the waits: their starts, first deadlines and longest days.
pub fn record_path(ctx: &SCtx) -> PathBuf {
    ctx.state.join("waits/record.json")
}

/// The record in its file; an empty one when there is no file yet.
fn load(path: &Path) -> Result<Record, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Record::default()),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let r: Record = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    if r.schema_version != VERSION {
        return Err(format!(
            "{}: version {}, this foremAIn reads {VERSION}",
            path.display(),
            r.schema_version
        ));
    }
    Ok(r)
}

/// One reading of everything that waits, set against the record.
struct Pass {
    found: Vec<Wait>,
    unread: Vec<String>,
    record: Record,
    change: Change,
}

/// Read what waits now. With `keep`, the record is written, one writer at a
/// time; without it nothing is.
fn pass(sctx: &SCtx, keep: bool) -> Result<Pass, String> {
    let path = record_path(sctx);
    let _one = keep.then(|| lock(&path)).transpose()?;
    let mut record = load(&path)?;
    let seen = crate::hunger_cmd::seen(sctx)?;
    let states = states(
        &seen.machines,
        &seen.leases,
        &seen.passes,
        seen.min_disk_gib,
    );
    let mut found = waits::waits(&states, sctx.now);
    let read: BTreeSet<String> = seen
        .machines
        .iter()
        .map(|m| m.machine.clone())
        .chain(seen.passes.iter().map(|(_, p)| p.program.clone()))
        .collect();
    let change = record.pass(&mut found, &read, sctx.now);
    if keep {
        let text = serde_json::to_vec(&record).map_err(|e| e.to_string())?;
        crate::hook::state::write_private(&path, &text)
            .map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(Pass {
        found,
        unread: seen.unread,
        record,
        change,
    })
}

/// Held while the record is read, changed and written.
fn lock(path: &Path) -> Result<std::fs::File, String> {
    let p = path.with_extension("lock");
    let err = |e: std::io::Error| format!("{}: {e}", p.display());
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).map_err(err)?;
    }
    let f = std::fs::File::create(&p).map_err(err)?;
    f.try_lock()
        .map_err(|_| "another pass is writing the record".to_owned())?;
    Ok(f)
}

fn show(m: &ArgMatches, ctx: &Ctx, io: &mut Io<'_>) -> Result<(), String> {
    let sctx = SCtx::from_repo(ctx)?;
    let p = pass(&sctx, m.get_flag("keep"))?;
    let json = m.get_flag("json") || m.get_one::<String>("format").is_some_and(|f| f == "json");
    if json {
        let over = p.found.iter().filter(|w| w.overdue.is_some()).count();
        crate::output::write_json(
            io.out,
            &crate::output::stamped(
                foremain_core::schema::Output::Waits,
                &serde_json::json!({
                    "at": sctx.now,
                    "over": over,
                    "waits": p.found,
                    "not_read": p.unread,
                    "longest_today": p.record.today(),
                    "moved": p.change.moved,
                }),
            ),
        );
        return Ok(());
    }
    for l in lines(&p.found, &p.unread, sctx.now) {
        say!(io.out, "{l}");
    }
    for l in kept(&p, sctx.now) {
        say!(io.out, "{l}");
    }
    Ok(())
}

/// What the record adds: the day's longest wait, and forecasts that moved.
fn kept(p: &Pass, now: i64) -> Vec<String> {
    let mut out: Vec<String> = p
        .change
        .moved
        .iter()
        .map(|m| {
            format!(
                "moved: {} was to go on by {}, now by {}; first given {}",
                m.who,
                utc_seconds(m.from),
                utc_seconds(m.to),
                utc_seconds(m.deadline)
            )
        })
        .collect();
    if let Some(l) = p.record.today().filter(|l| l.secs > 0) {
        out.push(format!(
            "longest unplanned wait today: {} · {}",
            l.who,
            ago(now, now - l.secs)
        ));
    }
    out
}

/// The waits' inputs, from heartbeats, leases and the programs' last passes.
fn states(
    machines: &[MachineFile],
    leases: &[Lease],
    passes: &[(WorkGraph, Status)],
    min_disk_gib: u64,
) -> States {
    let mut s = States::default();
    for f in machines {
        for r in &f.top.sessions {
            if session_view::is_relay(r) {
                continue;
            }
            if session_view::is_job(r) {
                s.jobs.extend(job(r));
            } else {
                s.lanes.push(lane(r, leases));
            }
        }
        if let Some(c) = &f.capacity {
            s.disks.push(Disk {
                machine: f.machine.clone(),
                free: c.free_disk_gib,
                floor: min_disk_gib,
            });
        }
    }
    let taken: BTreeSet<&str> = leases.iter().map(|l| l.lane.as_str()).collect();
    for (g, p) in passes {
        program(g, p, &taken, &mut s);
    }
    s
}

fn job(r: &Row) -> Option<Job> {
    matches!(session_view::job_kind(r), JobKind::Queued | JobKind::Held).then(|| Job {
        name: r.label.trim_start_matches("job ").to_owned(),
        machine: r.machine.clone(),
        since: r.active,
        why: r.last_said.clone(),
    })
}

fn lane(r: &Row, leases: &[Lease]) -> Lane {
    let lease = leases.iter().find(|l| {
        l.owner == r.machine
            && l.session
                .as_ref()
                .is_some_and(|s| *s == r.session_id || Some(s) == r.tab.as_ref())
    });
    // A graph names its owners by lane, so the lease's name comes first.
    let name = lease
        .map(|l| &l.lane)
        .or(r.tab.as_ref())
        .unwrap_or(&r.label)
        .clone();
    let doing = match r.state {
        View::Busy => Doing::Busy,
        View::Ask => Doing::Asks(
            r.waiting_for
                .clone()
                .unwrap_or_else(|| "a person's answer".into()),
        ),
        View::Limit => Doing::Limit(r.note.clone().unwrap_or_else(|| "a usage limit".into())),
        View::Idle | View::Unknown => match session_view::rest(r) {
            Rest::Waiting(on) => Doing::On(on.trim_start_matches("waits on ").to_owned()),
            Rest::Stalled(why) if r.waits.iter().any(|w| w.dead.is_some()) => Doing::Dead(why),
            Rest::Stalled(_) | Rest::Done => Doing::Ended,
        },
    };
    Lane {
        id: r.session_id.clone(),
        name,
        machine: r.machine.clone(),
        doing,
        since: r.active.max(r.spoke),
        holds: r.holds.is_some() || lease.is_some(),
    }
}

fn program(g: &WorkGraph, p: &Status, taken: &BTreeSet<&str>, s: &mut States) {
    let free: BTreeSet<String> = goldilocks::ready_of(p, None)
        .into_iter()
        .filter(|r| !taken.contains(r.lane.as_str()))
        .map(|r| r.id)
        .collect();
    let open: BTreeMap<&str, &NodeStatus> = p
        .nodes
        .iter()
        .filter(|n| n.outcome != Outcome::Done)
        .map(|n| (n.id.as_str(), n))
        .collect();
    for n in open.values() {
        let after: Vec<&NodeStatus> = g
            .nodes
            .iter()
            .filter(|x| x.id == n.id && n.outcome == Outcome::Waiting)
            .flat_map(|x| {
                x.depends_on
                    .iter()
                    .filter_map(|d| open.get(d.as_str()).copied())
            })
            .collect();
        let id = format!("{}/{}", p.program, n.id);
        // A pass gives a node's age, not its time: from its last artifact,
        // or from when it became ready.
        let since = p.at - n.age.max(0);
        if let Some(pr) = n.pr.as_ref().filter(|pr| unseen(pr)) {
            s.finished.push(Finished {
                name: format!("{id} ({})", pr.pr),
                source: p.program.clone(),
                at: since,
                looked: None,
                by: None,
            });
        }
        s.nodes.push(Node {
            free: free.contains(&id),
            id,
            program: p.program.clone(),
            owner: n
                .owner
                .strip_prefix("lane:")
                .or_else(|| n.owner.strip_prefix("session:"))
                .map(str::to_owned),
            // The latest of them, as unlikely late as the forecast knows.
            deadline: after
                .iter()
                .map(|a| a.forecast.as_ref().map_or(a.finish, |f| f.p90))
                .max(),
            after: after
                .iter()
                .map(|a| format!("{}/{}", p.program, a.id))
                .collect(),
            since: Some(since),
        });
    }
}

/// An open pull request whose checks passed, with no verdict at its head.
fn unseen(pr: &PrFacts) -> bool {
    pr.state == "OPEN"
        && !pr.draft
        && pr.required.is_some()
        && pr.failed.is_empty()
        && pr.pending.is_empty()
        && pr.checks_error.is_empty()
        && !pr.verdicts.iter().any(|v| v.sha == pr.head)
}

fn lines(found: &[Wait], unread: &[String], now: i64) -> Vec<String> {
    let mut out: Vec<String> = found
        .iter()
        .filter(|w| w.overdue.is_some())
        .map(|w| {
            let age = w
                .since
                .map_or_else(|| "start not known".to_owned(), |s| ago(now, s));
            format!(
                "{:<8} {} ({}) waits for {} · {age}",
                w.kind.word(),
                w.who,
                w.source,
                session_view::clip(&session_view::one_line(&w.on), 100)
            )
        })
        .collect();
    let planned = found.iter().filter(|w| w.planned).count();
    out.push(format!(
        "{} past their limit, {} waits in all, {planned} of them planned",
        out.len(),
        found.len()
    ));
    out.extend(unread.iter().map(|u| format!("not read: {u}")));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;

    fn row(state: &str, more: &str) -> Row {
        serde_json::from_str(&format!(
            r#"{{"machine":"host-a","harness":"claude-code","session_id":"s-1","label":"l","state":"{state}","named":false,"cwd":"/","active":{NOW},"spoke":5{more}}}"#
        ))
        .unwrap()
    }

    #[test]
    fn a_session_row_says_what_it_waits_for() {
        let doing = |r: &Row| lane(r, &[]).doing;
        assert_eq!(doing(&row("busy", "")), Doing::Busy);
        assert_eq!(
            doing(&row("ask", r#","waiting_for":"which one""#)),
            Doing::Asks("which one".into())
        );
        assert_eq!(doing(&row("idle", "")), Doing::Ended);
        assert_eq!(doing(&row("idle", r#","holds":"branch x""#)), Doing::Ended);
        assert_eq!(
            doing(&row("idle", r#","waits":[{"on":"job b"}]"#)),
            Doing::On("job b".into())
        );
        assert!(matches!(
            doing(&row(
                "idle",
                r#","waits":[{"on":"job b","dead":"job b ended"}]"#
            )),
            Doing::Dead(_)
        ));
    }

    #[test]
    fn a_lease_makes_an_idle_session_a_lane_that_waits() {
        let l: Lease = serde_json::from_str(
            r#"{"schema_version":1,"lane":"x","owner":"host-a","session":"s-1","generation":1,"taken_at":"","renewed_at":"","expires_at":""}"#,
        )
        .unwrap();
        let r = row("idle", "");
        assert!(!lane(&r, &[]).holds);
        let held = lane(&r, std::slice::from_ref(&l));
        assert_eq!((held.holds, held.name.as_str()), (true, "x"));
        let elsewhere = Lease {
            owner: "host-b".into(),
            ..l
        };
        assert!(!lane(&r, &[elsewhere]).holds);
    }

    #[test]
    fn queued_and_held_jobs_wait_and_others_do_not() {
        let j = |said: &str| job(&row("idle", &format!(r#","last_said":"{said}""#))).is_some();
        assert!(j("queued"));
        assert!(j("held at step 3"));
        assert!(!j("finished · ok"));
        assert!(!j("FAILED exit 1"));
    }

    #[test]
    fn a_green_pull_request_waits_for_a_look_until_its_head_has_a_verdict() {
        let mut pr = PrFacts {
            state: "OPEN".into(),
            head: "abc".into(),
            required: Some(Vec::new()),
            ..PrFacts::default()
        };
        assert!(unseen(&pr));
        pr.pending.push("test".into());
        assert!(!unseen(&pr));
        pr.pending.clear();
        pr.verdicts.push(foremain_workgraph::actual::Verdict {
            by: "r".into(),
            word: foremain_workgraph::actual::Word::Pass,
            sha: "abc".into(),
            at: NOW,
        });
        assert!(!unseen(&pr));
        pr.head = "def".into();
        assert!(unseen(&pr));
    }

    #[test]
    fn a_program_gives_planned_waits_free_work_and_the_owners_of_its_nodes() {
        let graph: WorkGraph = serde_json::from_value(serde_json::json!({
            "schema_version": 1, "program": "site", "nodes": [
                {"id": "a", "owner": "unassigned"},
                {"id": "b", "owner": "lane:l", "depends_on": ["a", "z"]},
                {"id": "z", "owner": "unassigned"},
            ]
        }))
        .unwrap();
        let node = |id: &str, outcome: &str, owner: &str, finish: i64| {
            serde_json::json!({
                "id": id, "title": "", "outcome": outcome, "owner": owner, "age": 700,
                "finish": finish, "slack": 0, "critical": true, "rung": 0,
            })
        };
        let pass: Status = serde_json::from_value(serde_json::json!({
            "schema_version": 1, "program": "site", "title": "", "at": NOW, "finish": NOW,
            "critical": [], "nodes": [
                node("a", "on_track", "unassigned", NOW + 50),
                node("b", "waiting", "lane:l", NOW + 90),
                node("z", "done", "unassigned", NOW),
            ]
        }))
        .unwrap();
        let mut idle = row("idle", "");
        idle.active = NOW - 400;
        let found = |leases: &[Lease]| {
            let mut s = states(&[], leases, &[(graph.clone(), pass.clone())], 20);
            s.lanes.push(lane(&idle, leases));
            waits::waits(&s, NOW)
        };
        let all = found(&[]);
        let of = |k| all.iter().find(|w: &&Wait| w.kind == k).unwrap();
        assert_eq!(of(waits::Kind::Start).overdue, Some(100));
        let b = of(waits::Kind::Step);
        assert_eq!((b.on.as_str(), b.deadline), ("site/a", Some(NOW + 50)));
        // The session `l` owns only b, so the graph planned its rest.
        let t = of(waits::Kind::Turn);
        assert!(t.planned);
        assert_eq!((t.on.as_str(), t.overdue), ("site/a", None));
    }

    #[test]
    fn only_overdue_waits_are_printed_and_the_rest_are_counted() {
        let s = States {
            jobs: [("late", 600), ("new", 10)]
                .map(|(n, t)| Job {
                    name: n.into(),
                    machine: "host-a".into(),
                    since: NOW - t,
                    why: "queued".into(),
                })
                .to_vec(),
            ..States::default()
        };
        let out = lines(&waits::waits(&s, NOW), &["host-b: silent".into()], NOW);
        assert_eq!(
            out,
            [
                "room     late (host-a) waits for room: queued · 10m",
                "1 past their limit, 2 waits in all, 0 of them planned",
                "not read: host-b: silent",
            ]
        );
    }
}
