//! `foremain waits` (design 54): everything that waits at this moment, for
//! whom and how long, those past their limit first. Read from what foremAIn
//! already holds: the heartbeats of the live machines with their sessions,
//! job queues and free disk (45), the lanes' leases (45.4) and the last pass
//! of each `dag.graphs` program (43), and from the folders and lists the
//! `waits` section names ([`crate::waits_files`]). Without `--keep` it reads and prints;
//! with it, and in the keeper's pass, it also writes the record of the waits
//! ([`record_path`]), so a wait keeps its start from one run to the next, and
//! with `waits.tell` tells the one who can act.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use clap::{Arg, ArgMatches, Command};
use foremain_core::fleet::{Lease, MachineFile};
use foremain_core::session_view::{self, JobKind, Rest, Row, View, ago};
use foremain_core::time::utc_seconds;
use foremain_workgraph::WorkGraph;
use foremain_workgraph::actual::PrFacts;
use foremain_workgraph::goldilocks;
use foremain_workgraph::reconcile::{NodeStatus, Outcome, Status};
use foremain_workgraph::waits::config::{Config, is_address};
use foremain_workgraph::waits::record::{Change, Doubt, Record, VERSION};
use foremain_workgraph::waits::tell::{self, Deliver, Moment, News, To};
use foremain_workgraph::waits::{self, Disk, Doing, Finished, Job, Kind, Lane, Node, States, Wait};

use crate::fleet_cmd::Leases;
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
                .help("Also write the record of the waits and, with waits.tell, tell who can act"),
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
    /// What could not be told.
    untold: Vec<String>,
}

/// The `waits` section, checked.
pub(crate) fn config(sctx: &SCtx) -> Result<Config, String> {
    let c = sctx
        .user_config()
        .or_default()
        .parse_section::<Config>("waits")?
        .unwrap_or_default();
    c.check()?;
    Ok(c)
}

/// How old the last pass that told everything may be while the older
/// notices (25.5) are left to it: three passes of the keeper, seconds.
const TOLD_FRESH_SECS: u64 = 600;

/// The record when waits are told now: configured, and a pass told
/// everything a short while ago. A section or a record that cannot be read
/// tells nobody.
pub(crate) fn told(sctx: &SCtx) -> Option<Record> {
    config(sctx).ok().filter(|c| c.tell)?;
    let r = load(&record_path(sctx)).ok()?;
    (sctx.now.abs_diff(r.told_all) < TOLD_FRESH_SECS).then_some(r)
}

/// Tells by posting on the bus, topic `waits`.
struct Bus<'a> {
    ctx: &'a SCtx,
    name: &'a str,
    config: &'a Config,
}

fn save(path: &Path, record: &Record) -> Result<(), String> {
    let text = serde_json::to_vec(record).map_err(|e| e.to_string())?;
    crate::hook::state::write_private(path, &text).map_err(|e| format!("{}: {e}", path.display()))
}

impl Deliver for Bus<'_> {
    fn save(&mut self, record: &Record) -> Result<(), String> {
        save(&record_path(self.ctx), record)
    }

    fn tell(&mut self, to: &To, news: &[News]) -> Result<(), String> {
        let to = address(self.config, to)?;
        crate::status_cmd::post(self.ctx, self.name, "waits", Some(&to), message(news))
    }
}

/// Where on the bus `to` is; the lead stands in for one without an address.
fn address(c: &Config, to: &To) -> Result<String, String> {
    let own = match to {
        To::Session(id) => Some(format!("session:{id}")),
        To::Keeper(m) => c.keepers.get(m).cloned(),
        To::Named(n) => Some(n.clone()).filter(|n| is_address(n)),
        To::Lead => None,
    };
    own.or_else(|| c.lead.clone())
        .ok_or_else(|| "waits.lead is not set".to_owned())
}

/// The most waits one message lists.
const LISTED: usize = 20;

fn message(news: &[News]) -> String {
    let mut out: Vec<String> = news.iter().take(LISTED).map(line).collect();
    if news.len() > LISTED {
        let more = news.len() - LISTED;
        out.push(format!("{more} more: foremain waits"));
    }
    if news.iter().any(|n| n.moment != Moment::Ended) {
        out.push("Look first: what is waited for may be done.".into());
    }
    out.join("\n")
}

fn line(n: &News) -> String {
    let lasted = ago(n.secs, 0);
    let who = format!("{} {} ({})", n.kind.word(), n.who, n.source);
    let on = session_view::one_line(&n.on);
    let on = session_view::clip(&on, 100);
    match n.moment {
        Moment::Limit => format!("past its limit: {who} waits for {on} · {lasted}"),
        Moment::Doubled => format!("twice its limit: {who} still waits for {on} · {lasted}"),
        Moment::Ended if n.kind == Kind::Account => {
            format!("the usage limit is over, go on: {who} · {lasted}")
        }
        Moment::Ended => format!("ended: {who} · {lasted}"),
    }
}

/// [`keeper_pass`] every [`KEEPER_EVERY_SECS`](crate::status_cmd::KEEPER_EVERY_SECS),
/// with what went wrong in the keeper's log.
pub fn keeper_tick(sctx: &SCtx, last: &mut Option<Instant>) {
    let every = Duration::from_secs(crate::status_cmd::KEEPER_EVERY_SECS);
    if last.is_some_and(|t| t.elapsed() < every) {
        return;
    }
    *last = Some(Instant::now());
    if let Some(l) = keeper_pass(sctx) {
        eprintln!("keeper: {l}");
    }
}

/// The keeper's pass, with `waits.keeper`: keep the record and tell who can
/// act. Returns a line for the keeper's log when something went wrong.
fn keeper_pass(sctx: &SCtx) -> Option<String> {
    let said = match config(sctx) {
        Ok(c) if !c.keeper => return None,
        Ok(_) => pass(sctx, true).map(|p| p.untold),
        Err(e) => Err(e),
    };
    match said {
        Ok(untold) if untold.is_empty() => None,
        Ok(untold) => Some(format!("waits: not told: {}", untold.join("; "))),
        Err(e) => Some(format!("waits: {e}")),
    }
}

/// Read what waits now. With `keep`, the record is written, one writer at a
/// time; without it nothing is.
fn pass(sctx: &SCtx, keep: bool) -> Result<Pass, String> {
    let config = config(sctx)?;
    let path = record_path(sctx);
    let _one = keep.then(|| lock(&path)).transpose()?;
    let mut record = load(&path)?;
    let mut seen = crate::hunger_cmd::seen(sctx)?;
    let mut states = states(
        &seen.machines,
        &seen.leases,
        &seen.passes,
        seen.min_disk_gib,
    );
    states.waiting = record.waiting();
    match room_line(sctx) {
        Ok(jobs) => states.jobs.extend(jobs),
        Err(e) => seen.unread.push(format!("the line for room: {e}")),
    }
    let (files, unread) = crate::waits_files::read(&sctx.home, &config, sctx.now, &mut states);
    seen.unread.extend(unread);
    let mut found = waits::waits(&states, sctx.now);
    let read: BTreeSet<String> = seen
        .machines
        .iter()
        .map(|m| m.machine.clone())
        .chain(seen.passes.iter().map(|(_, p)| p.program.clone()))
        .chain(files)
        .collect();
    let doubt = doubt(&seen.machines, &seen.leases, &seen.passes);
    seen.unread.extend(
        doubt
            .iter()
            .filter(|(k, _)| *k == Kind::Floor)
            .map(|(_, m)| format!("{m}: its free disk")),
    );
    let change = record.pass(&mut found, &read, &doubt, sctx.now);
    let mut untold = Vec::new();
    if keep {
        if config.tell {
            let bus = sctx
                .config
                .bus
                .as_deref()
                .ok_or("waits.tell needs sessions.bus")?;
            let idle = states
                .lanes
                .iter()
                .filter(|l| !matches!(l.doing, Doing::Busy | Doing::Limit(_)))
                .map(|l| l.id.clone())
                .collect();
            let mut by = Bus {
                ctx: sctx,
                name: bus,
                config: &config,
            };
            untold = tell::tell(&mut record, &found, &idle, &mut by);
        } else {
            record.ending.clear();
        }
        save(&path, &record)?;
    }
    Ok(Pass {
        found,
        unread: seen.unread,
        record,
        change,
        untold,
    })
}

/// Those who wait in this machine's line for room (52.10), as jobs that
/// wait for room. The time room is expected stands in `why` until a wait has
/// a field of its own for it.
fn room_line(sctx: &SCtx) -> Result<Vec<Job>, String> {
    use crate::tools::room::line;
    let entries = line::read(&line::room_in(&sctx.state))?;
    let boot = crate::tools::procs::boot_id()?;
    Ok(entries
        .into_iter()
        .filter(|e| line::alive(&e.process, &boot))
        .map(|e| Job {
            why: room_why(&e),
            name: e.id,
            machine: sctx.machine.clone(),
            since: e.since,
        })
        .collect())
}

/// What one who waits in the line for room waits for, in words.
fn room_why(e: &foremain_core::resource::Entry) -> String {
    let need: Vec<String> = (e.need.0.iter())
        .map(|(k, n)| match k {
            foremain_core::resource::Kind::Disk | foremain_core::resource::Kind::Memory => {
                let tenths = n.saturating_mul(10) / (1u64 << 30);
                format!("{}.{} GiB of {}", tenths / 10, tenths % 10, k.word())
            }
            _ => format!("{n} of {}", k.word()),
        })
        .collect();
    let expected = e.expected.map_or_else(
        || "expected: not known".to_owned(),
        |t| format!("expected: {}", utc_seconds(t)),
    );
    let why = if e.why.is_empty() { "waits" } else { &e.why };
    format!("{} asks {}; {why}; {expected}", e.who, need.join(", "))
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
    for u in &p.untold {
        say!(io.err, "foremain waits: not told: {u}");
    }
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

/// What the machines and programs that were read leave open: the free disk
/// a machine did not say, and, with a lease nobody could read, which session
/// holds a lane and which node has one.
fn doubt(machines: &[MachineFile], leases: &Leases, passes: &[(WorkGraph, Status)]) -> Doubt {
    let mut out: Doubt = machines
        .iter()
        .filter(|f| f.capacity.as_ref().is_none_or(|c| c.disk_unread))
        .map(|f| (Kind::Floor, f.machine.clone()))
        .collect();
    if !leases.unread.is_empty() {
        out.extend(machines.iter().map(|f| (Kind::Turn, f.machine.clone())));
        out.extend(passes.iter().map(|(_, p)| (Kind::Start, p.program.clone())));
    }
    out
}

/// The waits' inputs, from heartbeats, leases and the programs' last passes.
fn states(
    machines: &[MachineFile],
    leases: &Leases,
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
                s.lanes.push(lane(r, &leases.leases));
            }
        }
        if let Some(c) = f.capacity.as_ref().filter(|c| !c.disk_unread) {
            s.disks.push(Disk {
                machine: f.machine.clone(),
                free: c.free_disk_gib,
                floor: min_disk_gib,
            });
        }
    }
    // A lane whose lease cannot be read is still taken by somebody.
    let all_read = leases.unread.iter().all(|(lane, _)| lane.is_some());
    let taken: BTreeSet<&str> = leases
        .leases
        .iter()
        .map(|l| l.lane.as_str())
        .chain(leases.unread.iter().filter_map(|(l, _)| l.as_deref()))
        .collect();
    for (g, p) in passes {
        program(g, p, all_read.then_some(&taken), &mut s);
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
            Rest::Stalled(why) => match r.waits.iter().find(|w| w.dead.is_some()) {
                Some(w) => Doing::Dead {
                    why,
                    what: w.on.clone(),
                },
                None => Doing::Ended,
            },
            Rest::Done => Doing::Ended,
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

/// Add a program's nodes; `taken` are the lanes with a lease, `None` when
/// they are not known, and then no node counts as free.
fn program(g: &WorkGraph, p: &Status, taken: Option<&BTreeSet<&str>>, s: &mut States) {
    let free: BTreeSet<String> = goldilocks::ready_of(p, None)
        .into_iter()
        .filter(|r| taken.is_some_and(|t| !t.contains(r.lane.as_str())))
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
                at: Some(since),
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
    fn each_is_told_at_its_own_address_and_the_lead_stands_in() {
        let c: Config = serde_json::from_str(
            r#"{"tell":true,"lead":"track:lead","keepers":{"host-a":"session:k"}}"#,
        )
        .unwrap();
        let at = |to: To| address(&c, &to).unwrap();
        assert_eq!(at(To::Lead), "track:lead");
        assert_eq!(at(To::Keeper("host-a".into())), "session:k");
        assert_eq!(at(To::Keeper("host-b".into())), "track:lead");
        assert_eq!(at(To::Session("s-1".into())), "session:s-1");
        assert_eq!(at(To::Named("a reader".into())), "track:lead");
        assert!(address(&Config::default(), &To::Lead).is_err());
    }

    #[test]
    fn a_message_lists_what_waits_and_counts_the_rest() {
        let n = News {
            key: "k".into(),
            cause: None,
            moment: Moment::Limit,
            kind: Kind::Turn,
            who: "a".into(),
            source: "host-a".into(),
            on: "its next piece".into(),
            secs: 240,
        };
        let m = message(&vec![n.clone(); LISTED + 2]);
        assert!(
            m.starts_with("past its limit: turn a (host-a) waits for its next piece · 4m\n"),
            "{m}"
        );
        assert!(m.contains("\n2 more: foremain waits\nLook first"), "{m}");
        let over = News {
            moment: Moment::Ended,
            ..n
        };
        assert_eq!(message(&[over]), "ended: turn a (host-a) · 4m");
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
            Doing::Dead { what, .. } if what == "job b"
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
        let passes = [(graph, pass)];
        let found = |leases: &Leases| {
            let mut s = states(&[], leases, &passes, 20);
            s.lanes.push(lane(&idle, &leases.leases));
            waits::waits(&s, NOW)
        };
        let all = found(&Leases::default());
        let of = |k| all.iter().find(|w: &&Wait| w.kind == k).unwrap();
        assert_eq!(of(Kind::Start).overdue, Some(100));
        let b = of(Kind::Step);
        assert_eq!((b.on.as_str(), b.deadline), ("site/a", Some(NOW + 50)));
        // The session `l` owns only b, so the graph planned its rest.
        let t = of(Kind::Turn);
        assert!(t.planned);
        assert_eq!((t.on.as_str(), t.overdue), ("site/a", None));

        // A lease nobody can read may be the one of node a's lane.
        for lane in [Some("site.a".to_owned()), None] {
            let leases = Leases {
                leases: Vec::new(),
                unread: vec![(lane, "damaged".into())],
            };
            assert!(found(&leases).iter().all(|w| w.kind != Kind::Start));
            let doubt = doubt(&[], &leases, &passes);
            assert!(doubt.contains(&(Kind::Start, "site".into())));
        }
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
