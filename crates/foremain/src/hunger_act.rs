//! Hunger acting (design 46.7): the keeper carries out goldilocks' `start`
//! cards on the machine that runs the pass, and every machine's keeper
//! carries out `stop` for its own lane sessions. `hand off`, `hold` and
//! `add machine` stay proposals for a person.

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use foremain_core::fleet::{Lease, TakeRequest};
use foremain_core::placement::Kind as PlaceKind;
use foremain_core::session_view::Row;
use foremain_workgraph::goldilocks::{self, Card, Kind, Ready, Report};
use foremain_workgraph::reconcile::{Outcome, Status};
use serde::{Deserialize, Serialize};

use crate::fleet_cmd::Store;
use crate::sessions::ctx::Ctx as SCtx;

/// Where a git read of a lane's folder gives up.
const GIT_TIMEOUT: Duration = Duration::from_secs(20);
/// Where the record of actions is cut back.
const LOG_CAP: u64 = 8 << 20;

/// One action: a line of `${state}/hunger/acted.jsonl`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Acted {
    /// When (Unix seconds).
    pub at: i64,
    /// The card carried out.
    pub card: Card,
    /// What happened: `placed on <machine>`, `closed`, or why not.
    pub outcome: String,
}

/// The account name a card's account key stands for: `default@<machine>`
/// is that machine's `default`.
fn account_name<'a>(machine: &str, key: &'a str) -> &'a str {
    match key.strip_suffix(machine).and_then(|k| k.strip_suffix('@')) {
        Some("default") => "default",
        _ => key,
    }
}

/// Carry out each `start` card of `report` whose program grants `start`:
/// write the lane's brief, then its lease and placement line in one sync,
/// for the card's machine and account (design 46.7, 48.5). The target's
/// keeper starts the lane. Each start posts on the `capacity` topic.
pub fn starts(
    sctx: &SCtx,
    store: &Store,
    report: &Report,
    ready: &[Ready],
    ttl: i64,
) -> Vec<Acted> {
    let mut out = Vec::new();
    for c in report.cards.iter().filter(|c| c.kind == Kind::Start) {
        let Some(r) = ready.iter().find(|r| r.id == c.subject && r.granted) else {
            continue;
        };
        let (Some(machine), Some(key)) = (c.machine.as_deref(), c.account.as_deref()) else {
            continue;
        };
        let outcome = match start_one(store, r, machine, account_name(machine, key), ttl, sctx.now)
        {
            Ok(()) => {
                crate::place::post(
                    sctx,
                    &format!(
                        "lane {} starts on {machine} on account {key}: hunger, for ready work {}",
                        r.lane, r.id
                    ),
                );
                format!("placed on {machine}")
            }
            Err(e) => format!("not placed: {}", e.lines().next().unwrap_or_default()),
        };
        out.push(Acted {
            at: sctx.now,
            card: c.clone(),
            outcome,
        });
    }
    out
}

fn start_one(
    store: &Store,
    r: &Ready,
    machine: &str,
    account: &str,
    ttl: i64,
    now: i64,
) -> Result<(), String> {
    // The brief is in place before any machine can read the lease.
    store.ensure()?;
    let dir = store.lane_dir(&r.lane);
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let brief = dir.join("brief.md");
    std::fs::write(&brief, &r.brief).map_err(|e| format!("{}: {e}", brief.display()))?;
    let mark = dir.join(NODE_MARK);
    std::fs::write(&mark, format!("{}\n", r.id)).map_err(|e| format!("{}: {e}", mark.display()))?;
    let req = TakeRequest {
        repo: r.repo.clone(),
        branches: r.branch.iter().cloned().collect(),
        ..TakeRequest::default()
    };
    crate::place::commit(
        store,
        &r.lane,
        PlaceKind::New,
        machine,
        Some(account),
        None,
        &crate::place::Launch::default(),
        &req,
        now,
        ttl,
    )
    .map(|_| ())
}

/// A lane this machine holds whose every session is idle past
/// `idle_after`, waits on nothing alive and holds no open work, with the
/// sessions to close.
#[derive(Debug)]
struct Due<'a> {
    lane: &'a str,
    rows: Vec<&'a Row>,
    why: String,
}

/// The lanes held here whose sessions may be closed, before their folders
/// are read again. A session a person started without a lane carries no
/// lease here and is never among them.
fn due<'a>(held: &'a [Lease], rows: &'a [Row], idle_after: i64, now: i64) -> Vec<Due<'a>> {
    held.iter()
        .filter_map(|l| {
            let carrying: Vec<&Row> = rows
                .iter()
                .filter(|r| crate::fleet_cmd::lane_has_session(l, std::slice::from_ref(*r)))
                .collect();
            let mut why = None;
            for r in &carrying {
                match goldilocks::idle_kind(r, idle_after, now) {
                    Some((Kind::Stop, w)) => why = Some(w),
                    _ => return None,
                }
            }
            Some(Due {
                lane: &l.lane,
                rows: carrying,
                why: why?,
            })
        })
        .collect()
}

/// Whether `dir` holds open work: an uncommitted change, or a commit on no
/// remote. An error when git cannot read it: such a folder is not judged.
fn open_work(dir: &Path) -> Result<Option<String>, String> {
    let status = crate::tools::common::git_t(dir, &["status", "--porcelain"], GIT_TIMEOUT)?;
    if !status.trim().is_empty() {
        return Ok(Some("uncommitted changes".into()));
    }
    let n = crate::tools::common::git_t(
        dir,
        &["rev-list", "--count", "HEAD", "--not", "--remotes"],
        GIT_TIMEOUT,
    )?;
    match n.trim() {
        "0" => Ok(None),
        n => Ok(Some(format!("{n} commit(s) on no remote"))),
    }
}

/// A session to end, as read before the lease was released.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Seen {
    session: String,
    pid: i64,
    ticks: u64,
}

/// The sessions of `d`, each with its process and that process's start;
/// `Err` names one that has none, which is not closed.
fn seen(d: &Due<'_>) -> Result<Vec<Seen>, String> {
    d.rows
        .iter()
        .map(|r| {
            let pid = r
                .pid
                .ok_or_else(|| format!("session {} has no process id", r.label))?;
            let ticks = crate::tools::procs::start_ticks(pid)
                .ok_or_else(|| format!("session {}'s process {pid} cannot be read", r.label))?;
            Ok(Seen {
                session: r.session_id.clone(),
                pid,
                ticks,
            })
        })
        .collect()
}

/// Whether lane `lease` is still due with the same sessions and processes
/// in rows read again: `Err` says what changed.
fn still_due(
    lease: &Lease,
    rows: &[Row],
    before: &[Seen],
    idle_after: i64,
    now: i64,
    ticks_of: &dyn Fn(i64) -> Option<u64>,
) -> Result<(), String> {
    let held = std::slice::from_ref(lease);
    let Some(d) = due(held, rows, idle_after, now).into_iter().next() else {
        return Err("a session is no longer idle with nothing open".into());
    };
    let mut now_seen: Vec<(String, Option<i64>)> = d
        .rows
        .iter()
        .map(|r| (r.session_id.clone(), r.pid))
        .collect();
    let mut was: Vec<(String, Option<i64>)> = before
        .iter()
        .map(|s| (s.session.clone(), Some(s.pid)))
        .collect();
    now_seen.sort();
    was.sort();
    if now_seen != was {
        return Err("its sessions changed".into());
    }
    if before.iter().any(|s| ticks_of(s.pid) != Some(s.ticks)) {
        return Err("a session's process changed".into());
    }
    Ok(())
}

/// Carry out `stop` for this machine's own lane sessions (design 46.7):
/// each session of a lane held here, idle past `idle_after`, waiting on
/// nothing alive and holding no open work, its work node included (the
/// caller marks rows with [`hold_open_nodes`]), whose folder read just now
/// is clean. The lease is released first, so no keeper restarts the lane;
/// then the folders and `reread` rows are read again, and the sessions
/// are ended only when they are the same processes and still due.
/// Otherwise, or when a process does not end, the lease is taken back. A
/// focus lane (46.8) is never closed.
pub fn stops(
    sctx: &SCtx,
    store: &Store,
    rows: &[Row],
    focus: &[String],
    idle_after: i64,
    reread: &dyn Fn() -> Vec<Row>,
) -> Vec<Acted> {
    let held: Vec<Lease> = store
        .leases()
        .into_iter()
        .filter(|l| l.owner == store.machine && !focus.contains(&l.lane))
        .collect();
    let mut out = Vec::new();
    for d in due(&held, rows, idle_after, sctx.now) {
        if !folders_clean(&d.rows) {
            continue;
        }
        let card = Card {
            kind: Kind::Stop,
            subject: d.lane.to_owned(),
            machine: Some(store.machine.clone()),
            account: None,
            why: d.why.clone(),
        };
        let outcome = match seen(&d) {
            Ok(before) => stop_one(store, &d, &before, idle_after, sctx.now, reread),
            Err(e) => format!("not closed: {e}"),
        };
        if outcome == "closed" {
            crate::place::post(
                sctx,
                &format!(
                    "lane {} closed on {}: hunger, {}",
                    d.lane, store.machine, card.why
                ),
            );
        }
        out.push(Acted {
            at: sctx.now,
            card,
            outcome,
        });
    }
    out
}

/// Whether every row's folder holds no open work; a folder git cannot
/// read is not judged, so it counts as not clean.
fn folders_clean(rows: &[&Row]) -> bool {
    rows.iter()
        .all(|r| matches!(open_work(Path::new(&r.cwd)), Ok(None)))
}

/// Release `d`'s lease, check again, end its sessions: `closed`, or `not
/// closed: <why>`.
fn stop_one(
    store: &Store,
    d: &Due<'_>,
    before: &[Seen],
    idle_after: i64,
    now: i64,
    reread: &dyn Fn() -> Vec<Row>,
) -> String {
    let released = match crate::lane_cmd::release_here(store, d.lane) {
        Ok(r) => r,
        Err(e) => {
            return format!(
                "not closed: the lease was not released ({})",
                e.lines().next().unwrap_or_default()
            );
        }
    };
    let again = if folders_clean(&d.rows) {
        still_due(
            &released.lease,
            &reread(),
            before,
            idle_after,
            now,
            &crate::tools::procs::start_ticks,
        )
    } else {
        Err("its folder has open work".into())
    };
    let why = match again {
        Ok(()) => match before
            .iter()
            .try_for_each(|s| end(s.pid, s.ticks, END_WAIT))
        {
            Ok(()) => return "closed".to_owned(),
            Err(e) => e,
        },
        Err(e) => e,
    };
    match crate::lane_cmd::take_back(store, &released) {
        Ok(()) => format!("not closed: {why}"),
        Err(e) => format!(
            "not closed: {why}; the lease was not taken back ({})",
            e.lines().next().unwrap_or_default()
        ),
    }
}

/// How long an ended session's process has to go.
const END_WAIT: Duration = Duration::from_secs(10);

/// A tmux pane: its server's socket, its id, and the pid it runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Pane {
    pub(crate) socket: String,
    pub(crate) id: String,
    pid: i64,
}

/// The tmux pane session process `pid` runs in (see [`pane_of`]).
pub(crate) fn session_pane(pid: i64) -> Option<Pane> {
    use crate::tools::procs::{env_var, parent_pid};
    pane_of(
        pid,
        env_var(pid, "TMUX").as_deref(),
        env_var(pid, "TMUX_PANE").as_deref(),
        &tmux_pane_pid,
        &parent_pid,
    )
}

/// The pane session process `pid` runs in, from its `TMUX` and
/// `TMUX_PANE`: asked of that pane's own server, and only when the pane's
/// process is `pid` or one of its ancestors. Both variables are
/// inherited, so a process started from a pane but not in it names its
/// starter's pane, and pane ids repeat across servers.
fn pane_of(
    pid: i64,
    tmux: Option<&str>,
    pane: Option<&str>,
    pane_pid_of: &dyn Fn(&str, &str) -> Option<i64>,
    parent_of: &dyn Fn(i64) -> Option<i64>,
) -> Option<Pane> {
    let id = pane.filter(|p| {
        p.len() > 1 && p.starts_with('%') && p[1..].bytes().all(|c| c.is_ascii_digit())
    })?;
    // `TMUX` is `<socket>,<server pid>,<session>`.
    let mut parts = tmux?.rsplitn(3, ',');
    let (_, _, socket) = (parts.next()?, parts.next()?, parts.next()?);
    if socket.is_empty() {
        return None;
    }
    let pane_pid = pane_pid_of(socket, id)?;
    let mut p = pid;
    for _ in 0..64 {
        if p == pane_pid {
            return Some(Pane {
                socket: socket.to_owned(),
                id: id.to_owned(),
                pid: pane_pid,
            });
        }
        match parent_of(p) {
            Some(q) if q > 1 && q != p => p = q,
            _ => return None,
        }
    }
    None
}

/// The pid a pane runs, asked of the tmux server at `socket`.
fn tmux_pane_pid(socket: &str, pane: &str) -> Option<i64> {
    let o = Command::new("tmux")
        .args([
            "-S",
            socket,
            "display-message",
            "-p",
            "-t",
            pane,
            "#{pane_pid}",
        ])
        .output()
        .ok()?;
    if !o.status.success() {
        return None;
    }
    String::from_utf8_lossy(&o.stdout).trim().parse().ok()
}

/// End a session: its process, which must be gone within `wait`,
/// then its tmux pane when the pane is the session's (see [`pane_of`]).
fn end(pid: i64, ticks: u64, wait: Duration) -> Result<(), String> {
    use crate::tools::procs::start_ticks;
    let pane = session_pane(pid);
    let alive = || start_ticks(pid) == Some(ticks);
    if !alive() {
        return Err(format!("process {pid} had already changed"));
    }
    let killed = Command::new("kill")
        .arg("-TERM")
        .arg(pid.to_string())
        .status()
        .is_ok_and(|s| s.success());
    if !killed && alive() {
        return Err(format!("process {pid} could not be signalled"));
    }
    let start = std::time::Instant::now();
    while alive() {
        if start.elapsed() >= wait {
            return Err(format!(
                "process {pid} did not end within {} s",
                wait.as_secs()
            ));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    // A pane that ran the process itself has closed with it; a shell's
    // pane stays and is closed, unless it now runs something else.
    if let Some(p) = pane
        && tmux_pane_pid(&p.socket, &p.id) == Some(p.pid)
    {
        let _ = Command::new("tmux")
            .args(["-S", &p.socket, "kill-pane", "-t", &p.id])
            .status();
    }
    Ok(())
}

/// The file in a lane's folder of the fleet store naming the work node a
/// hunger start began it on, `<program>/<node>`, while that node is open.
const NODE_MARK: &str = "node";

/// The open work node `lane` was started on, from its mark.
pub fn open_node(store: &Store, lane: &str) -> Option<String> {
    let t = std::fs::read_to_string(store.lane_dir(lane).join(NODE_MARK)).ok()?;
    Some(t.trim().to_owned()).filter(|t| !t.is_empty())
}

/// Bring the node marks of leased lanes in line with the programs' last
/// passes. A lane owns a node named for it (`<program>.<node>`), one whose
/// owner is `lane:<lane>`, and one whose owner is `session:` with the id,
/// label or tab of a session carrying the lane in `sessions`, each
/// machine's rows. A lane that owns an open node is marked with it; a mark
/// is removed when every node the lane owns is done, or when its node is
/// gone from a pass read here. A program whose pass was not read leaves
/// its marks. The next sync pushes the change.
pub fn mark_nodes(
    store: &Store,
    passes: &[Status],
    sessions: &[(&str, &[Row])],
) -> Result<(), String> {
    for l in store.leases() {
        let mut owners = vec![format!("lane:{}", l.lane)];
        for (_, rows) in sessions.iter().filter(|(m, _)| *m == l.owner) {
            for r in rows
                .iter()
                .filter(|r| crate::fleet_cmd::lane_has_session(&l, std::slice::from_ref(*r)))
            {
                owners.push(format!("session:{}", r.session_id));
                owners.push(format!("session:{}", r.label));
                owners.extend(r.tab.as_ref().map(|t| format!("session:{t}")));
            }
        }
        let owned: Vec<(String, bool)> = passes
            .iter()
            .flat_map(|s| {
                s.nodes
                    .iter()
                    .filter(|n| {
                        owners.contains(&n.owner)
                            || Ready::named(&format!("{}/{}", s.program, n.id)).lane == l.lane
                    })
                    .map(|n| {
                        (
                            format!("{}/{}", s.program, n.id),
                            n.outcome != Outcome::Done,
                        )
                    })
            })
            .collect();
        let path = store.lane_dir(&l.lane).join(NODE_MARK);
        let mark = open_node(store, &l.lane);
        if let Some((id, _)) = owned
            .iter()
            .find(|(id, open)| *open && mark.as_deref() == Some(id.as_str()))
            .or_else(|| owned.iter().find(|(_, open)| *open))
        {
            if mark.as_deref() != Some(id.as_str()) {
                std::fs::write(&path, format!("{id}\n"))
                    .map_err(|e| format!("{}: {e}", path.display()))?;
            }
        } else if !owned.is_empty() {
            remove_mark(&path)?;
        } else {
            let read_here = mark
                .as_deref()
                .and_then(|m| m.split_once('/'))
                .is_some_and(|(prog, _)| passes.iter().any(|s| s.program == prog));
            if read_here {
                remove_mark(&path)?;
            }
        }
    }
    Ok(())
}

fn remove_mark(path: &Path) -> Result<(), String> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(format!("{}: {e}", path.display()))
        }
        _ => Ok(()),
    }
}

/// Give each row of `machine` that carries a lane with an open work node
/// that node as the work it holds, so it is handed off and never closed
/// (design 46.7, 49.2). A row that already holds something keeps it.
pub fn hold_open_nodes(store: &Store, machine: &str, rows: &mut [Row]) {
    let marked: Vec<(Lease, String)> = store
        .leases()
        .into_iter()
        .filter(|l| l.owner == machine)
        .filter_map(|l| open_node(store, &l.lane).map(|n| (l, n)))
        .collect();
    for r in rows.iter_mut().filter(|r| r.holds.is_none()) {
        if let Some((_, n)) = marked
            .iter()
            .find(|(l, _)| crate::fleet_cmd::lane_has_session(l, std::slice::from_ref(r)))
        {
            r.holds = Some(format!("open node {n}"));
        }
    }
}

/// Append each action to `${state}/hunger/acted.jsonl` and say it in the
/// keeper's log. An action that failed is tried again on every pass, so it
/// is written only when its card last ended another way.
pub fn record(state: &Path, acted: &[Acted]) -> Result<(), String> {
    if acted.is_empty() {
        return Ok(());
    }
    let log = state.join("hunger").join("acted.jsonl");
    let before: Vec<Acted> = std::fs::read_to_string(&log)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    for a in acted {
        let last = before
            .iter()
            .rev()
            .find(|b| b.card.kind == a.card.kind && b.card.subject == a.card.subject);
        if a.outcome.starts_with("not ") && last.is_some_and(|b| b.outcome == a.outcome) {
            continue;
        }
        eprintln!(
            "keeper: hunger {} {}: {}",
            a.card.kind.word(),
            a.card.subject,
            a.outcome
        );
        let line = serde_json::to_string(a).map_err(|e| e.to_string())?;
        foremain_sys::fsx::append_line(&log, &line, LOG_CAP)
            .map_err(|e| format!("{}: {e}", log.display()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use foremain_core::session_view::View;

    const NOW: i64 = 1_000_000;

    fn row(label: &str, state: View, idle_for: i64, holds: Option<&str>) -> Row {
        let mut r: Row = serde_json::from_value(serde_json::json!({
            "machine": "host-a", "harness": "claude-code", "session_id": label,
            "label": label, "state": "idle", "named": true, "cwd": "/nowhere",
            "active": NOW - idle_for, "spoke": NOW - idle_for,
        }))
        .unwrap();
        r.state = state;
        r.tab = Some(label.to_owned());
        r.holds = holds.map(str::to_owned);
        r
    }

    fn store_in(dir: &Path) -> Store {
        let remote = dir.join("fleet.git");
        crate::tools::common::git_t(
            dir,
            &["init", "-q", "--bare", remote.to_str().unwrap()],
            GIT_TIMEOUT,
        )
        .unwrap();
        Store {
            dir: dir.join("clone"),
            repo: remote.to_string_lossy().into_owned(),
            branch: "foremain/fleet".into(),
            machine: "host-a".into(),
        }
    }

    fn sctx_in(dir: &Path) -> SCtx {
        SCtx {
            home: dir.to_path_buf(),
            state: dir.join("state"),
            env: foremain_bus::Env::from_pairs(std::iter::empty::<(&str, &str)>()),
            now: NOW,
            machine: "host-a".into(),
            config: crate::sessions::ctx::SessionsConfig::default(),
            probe: Box::new(crate::sessions::ctx::System),
            user_config: std::sync::OnceLock::new(),
        }
    }

    /// A status of program `p` with `(node, outcome, owner)`.
    fn status(program: &str, nodes: &[(&str, &str, &str)]) -> Status {
        let nodes: Vec<_> = nodes
            .iter()
            .map(|(id, outcome, owner)| {
                serde_json::json!({"id": id, "title": id, "outcome": outcome, "owner": owner,
                    "age": 0, "finish": 0, "slack": 0, "critical": false, "rung": 0})
            })
            .collect();
        serde_json::from_value(serde_json::json!({
            "schema_version": 1, "program": program, "title": program, "at": NOW,
            "finish": 0, "critical": [], "nodes": nodes,
        }))
        .unwrap()
    }

    /// A repository whose one commit is on a remote: no open work.
    fn clean_repo(dir: &Path) {
        std::fs::create_dir_all(dir).unwrap();
        let g = |args: &[&str]| crate::tools::common::git_t(dir, args, GIT_TIMEOUT).unwrap();
        g(&["init", "-q"]);
        g(&["config", "user.email", "t@example.com"]);
        g(&["config", "user.name", "t"]);
        g(&["commit", "-q", "--allow-empty", "--no-gpg-sign", "-m", "x"]);
        g(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
    }

    fn lease(lane: &str) -> Lease {
        foremain_core::fleet::take(None, "host-a", lane, &TakeRequest::default(), NOW, 600)
            .unwrap()
            .0
    }

    #[test]
    fn only_a_lane_whose_every_session_is_idle_and_holds_nothing_is_due() {
        let held = [
            lease("p.idle"),
            lease("p.busy"),
            lease("p.holds"),
            lease("p.young"),
        ];
        let rows = [
            row("p.idle", View::Idle, 3 * 3600, None),
            row("p.busy", View::Idle, 3 * 3600, None),
            row("p.busy", View::Busy, 0, None),
            row("p.holds", View::Idle, 3 * 3600, Some("an open branch")),
            row("p.young", View::Idle, 600, None),
            // A session a person started without a lane is never closed.
            row("by-hand", View::Idle, 9 * 3600, None),
        ];
        let d = due(&held, &rows, 7200, NOW);
        assert_eq!(
            d.iter().map(|d| d.lane).collect::<Vec<_>>(),
            ["p.idle"],
            "{d:?}"
        );
        assert!(d[0].why.contains("holds no open work"), "{}", d[0].why);
    }

    #[test]
    fn a_folder_with_work_or_one_git_cannot_read_is_not_closed() {
        let t = tempfile::tempdir().unwrap();
        // Not a repository: git cannot read it, so it is not judged.
        assert!(open_work(t.path()).is_err());
        let g = |args: &[&str]| crate::tools::common::git_t(t.path(), args, GIT_TIMEOUT).unwrap();
        g(&["init", "-q"]);
        g(&["config", "user.email", "t@example.com"]);
        g(&["config", "user.name", "t"]);
        std::fs::write(t.path().join("f"), "x").unwrap();
        assert_eq!(
            open_work(t.path()).unwrap().as_deref(),
            Some("uncommitted changes")
        );
        g(&["add", "f"]);
        g(&["commit", "-q", "--no-gpg-sign", "-m", "x"]);
        assert_eq!(
            open_work(t.path()).unwrap().as_deref(),
            Some("1 commit(s) on no remote")
        );
    }

    #[test]
    fn a_card_account_names_the_machines_default() {
        assert_eq!(account_name("host-a", "default@host-a"), "default");
        assert_eq!(account_name("host-a", "work"), "work");
        assert_eq!(account_name("host-a", "default@host-b"), "default@host-b");
    }

    #[test]
    fn a_pane_is_the_sessions_only_on_its_own_server_and_above_its_process() {
        // Process 30 runs under 20, which runs under 10.
        let parent = |p: i64| match p {
            30 => Some(20),
            20 => Some(10),
            10 => Some(1),
            _ => None,
        };
        let pane_pid =
            |sock: &str, pane: &str| (sock == "/tmp/tmux-1/own" && pane == "%3").then_some(20);
        let own = Some("/tmp/tmux-1/own,99,0");
        assert_eq!(
            pane_of(30, own, Some("%3"), &pane_pid, &parent),
            Some(Pane {
                socket: "/tmp/tmux-1/own".into(),
                id: "%3".into(),
                pid: 20
            })
        );
        // The same pane id on another server is not this session's pane.
        let other = Some("/tmp/tmux-1/other,98,0");
        assert_eq!(pane_of(30, other, Some("%3"), &pane_pid, &parent), None);
        // Started from the pane but not in it: the pane runs no ancestor.
        let elsewhere = |p: i64| (p == 40).then_some(10);
        assert_eq!(pane_of(40, own, Some("%3"), &pane_pid, &elsewhere), None);
        assert_eq!(pane_of(30, None, Some("%3"), &pane_pid, &parent), None);
        assert_eq!(pane_of(30, own, Some("%3;x"), &pane_pid, &parent), None);
    }

    #[test]
    fn a_session_whose_process_or_state_changed_is_not_due_again() {
        let l = lease("p.idle");
        let idle = |pid| {
            let mut r = row("p.idle", View::Idle, 3 * 3600, None);
            r.pid = Some(pid);
            r
        };
        let before = [Seen {
            session: "p.idle".into(),
            pid: 7,
            ticks: 70,
        }];
        let ticks = |p: i64| (p == 7).then_some(70);
        assert_eq!(
            still_due(&l, &[idle(7)], &before, 7200, NOW, &ticks),
            Ok(())
        );
        let mut busy = idle(7);
        busy.state = View::Busy;
        assert!(still_due(&l, &[busy], &before, 7200, NOW, &ticks).is_err());
        assert!(still_due(&l, &[idle(8)], &before, 7200, NOW, &ticks).is_err());
        // The same pid, started again.
        let again = |p: i64| (p == 7).then_some(71);
        assert!(still_due(&l, &[idle(7)], &before, 7200, NOW, &again).is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_session_busy_on_the_second_read_keeps_its_process_and_lease_and_an_idle_one_ends() {
        use crate::tools::procs::start_ticks;
        let t = tempfile::tempdir().unwrap();
        let store = store_in(t.path());
        let sctx = sctx_in(t.path());
        store.ensure().unwrap();
        store.write_lease(&lease("p.idle")).unwrap();
        store.sync().unwrap();
        let work = t.path().join("work");
        clean_repo(&work);
        // Never the pane this test runs in.
        let mut child = Command::new("sleep")
            .arg("60")
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .spawn()
            .unwrap();
        let pid = i64::from(child.id());
        let mut idle = row("p.idle", View::Idle, 3 * 3600, None);
        idle.pid = Some(pid);
        idle.cwd = work.display().to_string();
        let mut busy = idle.clone();
        busy.state = View::Busy;

        let acted = stops(
            &sctx,
            &store,
            std::slice::from_ref(&idle),
            &[],
            7200,
            &|| vec![busy.clone()],
        );
        assert_eq!(acted.len(), 1);
        assert!(
            acted[0]
                .outcome
                .starts_with("not closed: a session is no longer idle"),
            "{}",
            acted[0].outcome
        );
        store.sync().unwrap();
        assert_eq!(store.read_lease("p.idle").unwrap().unwrap().owner, "host-a");
        assert!(start_ticks(pid).is_some());

        let acted = stops(
            &sctx,
            &store,
            std::slice::from_ref(&idle),
            &[],
            7200,
            &|| vec![idle.clone()],
        );
        assert_eq!(acted[0].outcome, "closed");
        assert!(store.read_lease("p.idle").unwrap().is_none());
        // Ended: a zombie until reaped counts as gone.
        assert!(start_ticks(pid).is_none());
        let _ = child.wait();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_process_that_does_not_end_is_named_not_closed() {
        let mut child = Command::new("sh")
            .args(["-c", "trap '' TERM; while :; do sleep 1; done"])
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .spawn()
            .unwrap();
        let pid = i64::from(child.id());
        // Let the shell set its trap.
        std::thread::sleep(Duration::from_millis(300));
        let ticks = crate::tools::procs::start_ticks(pid).unwrap();
        let e = end(pid, ticks, Duration::from_secs(1)).unwrap_err();
        assert!(e.contains("did not end within 1 s"), "{e}");
        assert!(crate::tools::procs::pid_alive(pid));
        let _ = child.kill();
        let _ = child.wait();
    }

    #[test]
    fn a_release_whose_sync_fails_keeps_the_lease() {
        let t = tempfile::tempdir().unwrap();
        let store = store_in(t.path());
        store.ensure().unwrap();
        store.write_lease(&lease("p.x")).unwrap();
        store.sync().unwrap();
        // The remote now refuses every push.
        let hook = t.path().join("fleet.git/hooks/pre-receive");
        std::fs::write(&hook, "#!/bin/sh\nexit 1\n").unwrap();
        std::fs::set_permissions(&hook, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        assert!(crate::lane_cmd::release_here(&store, "p.x").is_err());
        assert_eq!(store.read_lease("p.x").unwrap().unwrap().owner, "host-a");
    }

    #[test]
    fn an_open_node_hands_its_lane_off_and_a_done_one_lets_it_close() {
        let t = tempfile::tempdir().unwrap();
        let store = store_in(t.path());
        store.ensure().unwrap();
        for l in ["p.go", "p.other"] {
            store.write_lease(&lease(l)).unwrap();
        }
        let open = status(
            "p",
            &[
                ("go", "silent", "unassigned"),
                ("own", "on_track", "lane:p.other"),
            ],
        );
        mark_nodes(&store, std::slice::from_ref(&open), &[]).unwrap();
        assert_eq!(open_node(&store, "p.go").as_deref(), Some("p/go"));
        assert_eq!(open_node(&store, "p.other").as_deref(), Some("p/own"));

        let fresh = || vec![row("p.go", View::Idle, 3 * 3600, None)];
        let mut rows = fresh();
        hold_open_nodes(&store, "host-a", &mut rows);
        assert_eq!(rows[0].holds.as_deref(), Some("open node p/go"));
        let held = [lease("p.go")];
        assert!(due(&held, &rows, 7200, NOW).is_empty());
        // Another machine's lanes are not this machine's rows.
        let mut theirs = fresh();
        hold_open_nodes(&store, "host-b", &mut theirs);
        assert_eq!(theirs[0].holds, None);

        // A program not read here leaves its marks.
        mark_nodes(&store, &[status("q", &[])], &[]).unwrap();
        assert_eq!(open_node(&store, "p.other").as_deref(), Some("p/own"));
        // Done, or gone from a pass read here: the marks go.
        mark_nodes(&store, &[status("p", &[("go", "done", "unassigned")])], &[]).unwrap();
        assert_eq!(open_node(&store, "p.go"), None);
        assert_eq!(open_node(&store, "p.other"), None);
        let mut rows = fresh();
        hold_open_nodes(&store, "host-a", &mut rows);
        assert_eq!(
            due(&held, &rows, 7200, NOW)
                .iter()
                .map(|d| d.lane)
                .collect::<Vec<_>>(),
            ["p.go"]
        );
    }

    #[test]
    fn a_node_a_lanes_session_owns_marks_the_lane() {
        let t = tempfile::tempdir().unwrap();
        let store = store_in(t.path());
        store.ensure().unwrap();
        store.write_lease(&lease("p.s")).unwrap();
        let mut r = row("p.s", View::Idle, 3 * 3600, None);
        r.session_id = "abc".into();
        r.tab = Some("tab-s".into());
        let rows = [r];
        for owner in ["session:abc", "session:p.s", "session:tab-s"] {
            let open = status("p", &[("work", "silent", owner)]);
            mark_nodes(&store, std::slice::from_ref(&open), &[("host-a", &rows)]).unwrap();
            assert_eq!(
                open_node(&store, "p.s").as_deref(),
                Some("p/work"),
                "{owner}"
            );
            let done = status("p", &[("work", "done", owner)]);
            mark_nodes(&store, std::slice::from_ref(&done), &[("host-a", &rows)]).unwrap();
            assert_eq!(open_node(&store, "p.s"), None, "{owner}");
        }
        // The same session on a machine that does not hold the lane.
        let open = status("p", &[("work", "silent", "session:abc")]);
        mark_nodes(&store, std::slice::from_ref(&open), &[("host-b", &rows)]).unwrap();
        assert_eq!(open_node(&store, "p.s"), None);
    }

    #[test]
    fn a_granted_start_writes_the_brief_then_places_the_lane_once() {
        let t = tempfile::tempdir().unwrap();
        let store = store_in(t.path());
        let sctx = sctx_in(t.path());
        let ready = |id: &str, granted: bool| Ready {
            repo: Some("https://example.com/o/p.git".into()),
            branch: Some("work/x".into()),
            granted,
            brief: format!("# {id}\n"),
            ..Ready::named(id)
        };
        let ready = [ready("p/go", true), ready("p/people", false)];
        let card = |id: &str| Card {
            kind: Kind::Start,
            subject: id.into(),
            machine: Some("host-b".into()),
            account: Some("work".into()),
            why: String::new(),
        };
        let report = Report {
            at: NOW,
            level: foremain_workgraph::hunger::Level::Medium,
            machines: Vec::new(),
            accounts: Vec::new(),
            ready: Some(2),
            cards: vec![card("p/go"), card("p/people")],
            waits: Vec::new(),
        };
        let acted = starts(&sctx, &store, &report, &ready, 600);
        assert_eq!(acted.len(), 1, "{acted:?}");
        assert_eq!(acted[0].outcome, "placed on host-b");
        let l = store.read_lease("p.go").unwrap().unwrap();
        assert_eq!(
            (l.owner.as_str(), l.repo.as_str()),
            ("host-b", "https://example.com/o/p.git")
        );
        assert_eq!(
            std::fs::read_to_string(store.lane_dir("p.go").join("brief.md")).unwrap(),
            "# p/go\n"
        );
        assert_eq!(open_node(&store, "p.go").as_deref(), Some("p/go"));
        let reg = crate::place::register(&crate::place::register_dir(Some(&store), Path::new("")))
            .unwrap();
        assert_eq!(
            reg.iter()
                .map(|p| (p.lane.as_str(), p.target.as_str(), p.account.as_deref()))
                .collect::<Vec<_>>(),
            [("p.go", "host-b", Some("work"))]
        );
        assert!(store.read_lease("p.people").unwrap().is_none());
        // A failure repeated on every pass is one line.
        let failed = Acted {
            outcome: "not placed: the store did not answer".into(),
            ..acted[0].clone()
        };
        for a in [&failed, &failed, &acted[0]] {
            record(&sctx.state, std::slice::from_ref(a)).unwrap();
        }
        let log = std::fs::read_to_string(sctx.state.join("hunger/acted.jsonl")).unwrap();
        assert_eq!(log.lines().count(), 2, "{log}");
        assert!(log.contains("\"outcome\":\"placed on host-b\""));
    }
}
