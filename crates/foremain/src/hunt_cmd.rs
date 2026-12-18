//! `foremain hunt` (design 49): the zombie hunter's dry run on this
//! machine. It reads the facts foremAIn already has (session rows and the
//! ledger, tmux windows, the keeper's process record, claims, leases, lock
//! files, stall notices), applies the rules of
//! [`foremain_core::hunt`], and lists every finding with its evidence, its
//! cause and what a clean would do. It changes nothing but its own record
//! of when each lease was first seen without a session.
//!
//! The keeper records the processes each session started
//! ([`keeper_pass`]): every process of this user whose environment carries
//! `FOREMAIN_SESSION`, kept in `${state}/hunt/procs.json` until
//! `hunt.orphan_keep` after its session was last seen.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use clap::{Arg, ArgMatches, Command};
use foremain_core::continuity::{Entry, EntryState};
use foremain_core::fleet::{FleetConfig, Lease, MachineFile};
use foremain_core::hunt::{
    self, Claim, Finding, HuntConfig, Idle, Kind, LeaseFacts, LiveProc, Lock, ProcTable,
    SessionFacts, Times, Window,
};
use foremain_core::session_view::{self, Row, View};

use crate::fleet_cmd::Store;
use crate::repo::{Ctx, Io};
use crate::say;
use crate::sessions::ctx::Ctx as SCtx;

/// The variable foremAIn's launchers set to the session's id; every
/// process the session starts inherits it.
pub const SESSION_VAR: &str = "FOREMAIN_SESSION";
/// How often the keeper records the processes sessions started.
const RECORD_EVERY: Duration = Duration::from_secs(60);
/// Linux reports a process's start in clock ticks of this many per second
/// (`USER_HZ`, fixed by the kernel's ABI).
const USER_HZ: u64 = 100;

/// `foremain hunt`.
pub fn command() -> Command {
    Command::new("hunt")
        .about("Find work that looks alive and is not, with its evidence and cause; a dry run")
        .arg(crate::output::json_flag())
        .arg(
            Arg::new("kind")
                .long("kind")
                .value_name("KIND")
                .value_parser(Kind::ALL.map(Kind::name))
                .help("Only findings of this kind"),
        )
}

/// Run `foremain hunt`.
pub fn run(m: &ArgMatches, ctx: &Ctx, io: &mut Io<'_>) -> u8 {
    match show(m, ctx, io) {
        Ok(()) => 0,
        Err(e) => {
            say!(io.err, "foremain hunt: {e}");
            1
        }
    }
}

fn show(m: &ArgMatches, ctx: &Ctx, io: &mut Io<'_>) -> Result<(), String> {
    let sctx = SCtx::from_repo(ctx)?;
    let (_, times) = config(&sctx)?;
    let Pass {
        mut found,
        not_judged,
        unread,
    } = hunt_once(&sctx, &times)?;
    if let Some(k) = m.get_one::<String>("kind").and_then(|k| Kind::parse(k)) {
        found.retain(|f| f.kind == k);
    }
    if m.get_flag("json") {
        crate::output::write_json(
            io.out,
            &crate::output::stamped(
                foremain_core::schema::Output::Hunt,
                &serde_json::json!({
                    "machine": sctx.machine,
                    "dry_run": true,
                    "findings": found,
                    "not_judged": not_judged,
                    "not_read": unread,
                }),
            ),
        );
        return Ok(());
    }
    for l in lines(&found, &not_judged, &unread) {
        say!(io.out, "{l}");
    }
    Ok(())
}

/// The text of a dry run: one block per finding, then the idle sessions
/// that are not foremAIn's to judge and what was not read.
fn lines(found: &[Finding], not_judged: &[String], unread: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    if found.is_empty() {
        out.push("no zombies found on this machine (dry run)".to_owned());
    } else {
        out.push(format!(
            "{} finding(s), dry run: nothing was changed",
            found.len()
        ));
    }
    for f in found {
        out.push(String::new());
        out.push(format!("{}  {}  ({})", f.kind.name(), f.subject, f.cause()));
        for e in &f.evidence {
            out.push(format!("  - {e}"));
        }
        out.push(format!("  a clean would: {}", f.clean));
        if let Some(r) = &f.reset {
            out.push(format!("  and reset: {r}"));
        }
    }
    if !not_judged.is_empty() {
        out.push(String::new());
        out.push(format!(
            "not judged: {} idle session(s) foremAIn did not start",
            not_judged.len()
        ));
        out.extend(not_judged.iter().map(|n| format!("  - {n}")));
    }
    if !unread.is_empty() {
        out.push(String::new());
        out.push("not read:".to_owned());
        out.extend(unread.iter().map(|u| format!("  - {u}")));
    }
    out
}

/// The `hunt` section, checked, and its durations.
fn config(sctx: &SCtx) -> Result<(HuntConfig, Times), String> {
    let user = sctx.user_config().or_default();
    let cfg = user
        .parse_section::<HuntConfig>("hunt")?
        .unwrap_or_default();
    let hunger_idle = user
        .parse_section::<foremain_workgraph::hunger::Limits>("hunger")?
        .map(|l| l.idle_after);
    let times = cfg.times(hunger_idle.as_deref())?;
    Ok((cfg, times))
}

/// Everything read for one pass.
struct Facts {
    machine: String,
    now: i64,
    rows: Vec<Row>,
    /// This machine's ledger entries, by session id.
    ledger: BTreeMap<String, Entry>,
    /// Every ledger entry known here, any machine, by session id.
    all_ledger: BTreeMap<String, Entry>,
    /// Leases this machine holds.
    leases: Vec<Lease>,
    /// Other machines' heartbeats, fresh within two heartbeat periods.
    fresh: Vec<MachineFile>,
    heartbeat: i64,
    /// The open nodes of the `dag.graphs` programs: owner and
    /// `<program>/<id>`.
    nodes: Vec<(String, String)>,
}

impl Facts {
    /// The session has a row here with a live process, or one that is not
    /// idle.
    fn live(&self, sid: &str) -> bool {
        self.rows.iter().any(|r| {
            r.session_id == sid
                && (r.state != View::Idle || r.pid.is_some_and(crate::tools::procs_pid_alive))
        })
    }

    /// When the session was last seen: its row's activity, else its ledger
    /// entry's last change.
    fn last_seen(&self, sid: &str) -> i64 {
        let row = self
            .rows
            .iter()
            .filter(|r| r.session_id == sid)
            .map(|r| r.active.max(r.spoke))
            .max()
            .unwrap_or(0);
        let entry = self
            .all_ledger
            .get(sid)
            .and_then(|e| foremain_core::session::parse_rfc3339(&e.updated))
            .unwrap_or(0);
        row.max(entry)
    }

    /// The leases that name this session, by id or tab name.
    fn leases_of(&self, r: &Row) -> Vec<&Lease> {
        self.leases
            .iter()
            .filter(|l| {
                l.session
                    .as_deref()
                    .is_some_and(|s| s == r.session_id || r.tab.as_deref() == Some(s))
                    || r.tab.as_deref() == Some(l.lane.as_str())
            })
            .collect()
    }
}

fn read_facts(sctx: &SCtx, unread: &mut Vec<String>) -> Result<Facts, String> {
    let cache = crate::sessions::accounts::read(sctx);
    let rows: Vec<Row> = crate::sessions::top::local_rows(sctx, cache.as_ref())
        .into_iter()
        .filter(|r| !session_view::is_job(r) && !session_view::is_relay(r))
        .collect();
    let all_ledger: BTreeMap<String, Entry> = crate::sessions::ledger::load_all(sctx)
        .into_iter()
        .map(|e| (e.session_id.clone(), e))
        .collect();
    let ledger = all_ledger
        .iter()
        .filter(|(_, e)| e.machine == sctx.machine)
        .map(|(k, e)| (k.clone(), e.clone()))
        .collect();
    let user = sctx.user_config().or_default();
    let fleet = user
        .parse_section::<FleetConfig>("fleet")?
        .unwrap_or_default();
    let heartbeat = fleet.durations()?.heartbeat;
    let (leases, fresh) = match Store::from_config(&fleet, sctx.env.vars(), &sctx.machine) {
        Ok(Some(store)) => (
            store
                .leases()
                .into_iter()
                .filter(|l| l.owner == sctx.machine)
                .collect(),
            store
                .machines()
                .into_iter()
                .filter(|m| m.machine != sctx.machine && sctx.now - m.at <= 2 * heartbeat)
                .collect(),
        ),
        Ok(None) => (Vec::new(), Vec::new()),
        Err(e) => {
            unread.push(format!("the fleet store: {e}"));
            (Vec::new(), Vec::new())
        }
    };
    let (passes, unread_programs) = crate::hunger_cmd::last_passes(sctx);
    unread.extend(
        unread_programs
            .into_iter()
            .map(|u| format!("open nodes of {u}")),
    );
    let mut nodes = Vec::new();
    for (_, s) in passes.iter().flatten() {
        for n in &s.nodes {
            if n.outcome != foremain_workgraph::reconcile::Outcome::Done {
                nodes.push((n.owner.clone(), format!("{}/{}", s.program, n.id)));
            }
        }
    }
    Ok(Facts {
        nodes,
        machine: sctx.machine.clone(),
        now: sctx.now,
        rows,
        ledger,
        all_ledger,
        leases,
        fresh,
        heartbeat,
    })
}

/// One dry run's result.
#[derive(Debug)]
pub struct Pass {
    /// Every finding, most urgent kind first.
    pub found: Vec<Finding>,
    /// The sessions idle for `idle_after` that foremAIn did not start
    /// (49.1): a person ends those.
    pub not_judged: Vec<String>,
    /// What could not be read.
    pub unread: Vec<String>,
}

/// One dry run on this machine.
pub fn hunt_once(sctx: &SCtx, t: &Times) -> Result<Pass, String> {
    let mut unread = Vec::new();
    let f = read_facts(sctx, &mut unread)?;
    let mut found = Vec::new();
    found.extend(idle_findings(&f, t));
    found.extend(window_findings(&f, t, &mut unread));
    found.extend(orphan_findings(sctx, &f, t, &mut unread));
    found.extend(claim_findings(&f, t));
    found.extend(lease_findings(sctx, &f, t, &mut unread));
    found.extend(lock_findings(sctx, &f));
    found.extend(owner_row_findings(sctx, &f, t));
    found.sort_by(|a, b| a.kind.cmp(&b.kind).then_with(|| a.subject.cmp(&b.subject)));
    Ok(Pass {
        found,
        not_judged: not_judged(&f, t),
        unread,
    })
}

// ------------------------------------------------------------ sessions

/// Why foremAIn started this session, when it did (49.1): its ledger entry
/// names a brief or an owner, or a lease names it. A session the hook
/// recorded and nothing more is a person's own, and so is one `sessions
/// open` reopened, though its launcher set `FOREMAIN_SESSION`: that
/// variable ties processes to a session and says nothing of who started
/// it.
fn started_by(f: &Facts, r: &Row) -> Option<String> {
    let e = f.ledger.get(&r.session_id);
    if let Some(b) = e.and_then(|e| e.brief.as_deref()) {
        return Some(format!("its ledger entry names brief {b}"));
    }
    if let Some(o) = e.and_then(|e| e.owner.as_deref()) {
        return Some(format!("its ledger entry names owner {o}"));
    }
    f.leases_of(r)
        .first()
        .map(|l| format!("lease of lane {} names it", l.lane))
}

/// The open nodes a session owns: `session:` with its id, label or tab
/// name, or `lane:` with a lane whose lease names it.
fn open_nodes(f: &Facts, r: &Row) -> Vec<String> {
    let mut owners = vec![
        format!("session:{}", r.session_id),
        format!("session:{}", r.label),
    ];
    owners.extend(r.tab.as_ref().map(|t| format!("session:{t}")));
    owners.extend(f.leases_of(r).iter().map(|l| format!("lane:{}", l.lane)));
    f.nodes
        .iter()
        .filter(|(o, _)| owners.contains(o))
        .map(|(_, id)| format!("open node {id}"))
        .collect()
}

/// Uncommitted changes and unpushed commits in a folder.
fn folder_work(dir: &str) -> Vec<String> {
    let d = Path::new(dir);
    if dir.is_empty() || !d.is_dir() {
        return Vec::new();
    }
    let mut out = Vec::new();
    if let Some(s) = crate::sessions::ledger::git_out(d, &["status", "--porcelain"]) {
        out.push(format!(
            "{} uncommitted change(s) in {dir}",
            s.lines().count()
        ));
    }
    if let Some(n) =
        crate::sessions::ledger::git_out(d, &["rev-list", "--count", "@{upstream}..HEAD"])
            .and_then(|n| n.parse::<u64>().ok())
            .filter(|n| *n > 0)
    {
        out.push(format!("{n} unpushed commit(s) in {dir}"));
    }
    out
}

/// Idle at its prompt for `idle_after`: the only sessions judged.
fn idle_long(f: &Facts, r: &Row, t: &Times) -> bool {
    let last = r.active.max(r.spoke);
    r.state == View::Idle && last > 0 && f.now - last >= t.idle_after
}

fn not_judged(f: &Facts, t: &Times) -> Vec<String> {
    f.rows
        .iter()
        .filter(|r| idle_long(f, r, t) && started_by(f, r).is_none())
        .map(|r| {
            let idle = session_view::ago(f.now, r.active.max(r.spoke));
            let name = r.tab.as_deref().unwrap_or(&r.label);
            format!("{}  idle {idle}  {name}", r.session_id)
        })
        .collect()
}

fn idle_findings(f: &Facts, t: &Times) -> Vec<Finding> {
    let mut out = Vec::new();
    for r in &f.rows {
        // Cheap tests first: only an idle session past idle_after can be a
        // finding, so git and the environment are read for those alone.
        if !idle_long(f, r, t) {
            continue;
        }
        let Some(by) = started_by(f, r) else {
            continue;
        };
        let e = f.ledger.get(&r.session_id);
        let mut work: Vec<String> = f
            .leases_of(r)
            .iter()
            .map(|l| format!("lease of lane {}", l.lane))
            .collect();
        work.extend(open_nodes(f, r));
        work.extend(folder_work(&r.cwd));
        let source = e
            .and_then(|e| e.brief.clone().or_else(|| e.name.clone()))
            .or_else(|| r.tab.clone())
            .or_else(|| f.leases_of(r).first().map(|l| l.lane.clone()))
            .unwrap_or_else(|| e.map_or("worker", |e| e.role.name()).to_owned());
        let facts = SessionFacts {
            started_by: Some(by),
            work,
            owner: e.and_then(|e| e.owner.clone()),
            source,
        };
        if let Idle::Found(x) = hunt::idle(r, &facts, t, f.now) {
            out.push(x);
        }
    }
    out
}

// ------------------------------------------------------------ windows

/// One tmux window: its target and its panes' commands and folder.
struct TmuxWindow {
    session: String,
    window: String,
    commands: Vec<String>,
    path: String,
}

/// Every tmux window on this machine; empty when tmux is not running.
fn tmux_windows() -> Result<Vec<TmuxWindow>, String> {
    let out = match foremain_git::run(
        "tmux",
        [
            "list-panes",
            "-a",
            "-F",
            "#{session_name}\t#{window_name}\t#{pane_current_command}\t#{pane_current_path}",
        ],
        None,
        Duration::from_secs(10),
    ) {
        foremain_git::Outcome::Success(o) => o.stdout,
        foremain_git::Outcome::NotFound => return Ok(Vec::new()),
        foremain_git::Outcome::Failed(o) if o.stderr.contains("no server running") => {
            return Ok(Vec::new());
        }
        other => return Err(crate::tools::common::describe("tmux", &other)),
    };
    let mut by: BTreeMap<(String, String), TmuxWindow> = BTreeMap::new();
    for l in out.lines() {
        let parts: Vec<&str> = l.splitn(4, '\t').collect();
        let &[session, window, command, path] = parts.as_slice() else {
            continue;
        };
        by.entry((session.to_owned(), window.to_owned()))
            .or_insert_with(|| TmuxWindow {
                session: session.to_owned(),
                window: window.to_owned(),
                commands: Vec::new(),
                path: path.to_owned(),
            })
            .commands
            .push(command.to_owned());
    }
    Ok(by.into_values().collect())
}

fn window_findings(f: &Facts, t: &Times, unread: &mut Vec<String>) -> Vec<Finding> {
    let windows = match tmux_windows() {
        Ok(w) => w,
        Err(e) => {
            unread.push(format!("tmux windows: {e}"));
            return Vec::new();
        }
    };
    let mut out = Vec::new();
    for w in windows {
        let target = format!("tmux:{}:{}", w.session, w.window);
        // The newest foremAIn-started entry recorded in this window.
        let entry = f
            .ledger
            .values()
            .filter(|e| e.terminal.as_deref() == Some(target.as_str()))
            .filter(|e| e.brief.is_some() || e.owner.is_some())
            .max_by(|a, b| a.updated.cmp(&b.updated));
        let lane = f.leases.iter().find(|l| l.lane == w.window);
        let (opened_by, live, last_seen, source) = match (entry, lane) {
            (Some(e), _) => (
                format!("ledger entry {}", e.session_id),
                f.live(&e.session_id),
                f.last_seen(&e.session_id),
                e.brief
                    .clone()
                    .or_else(|| e.name.clone())
                    .unwrap_or_else(|| w.window.clone()),
            ),
            (None, Some(l)) => {
                let sids: Vec<&Row> = f
                    .rows
                    .iter()
                    .filter(|r| r.tab.as_deref() == Some(l.lane.as_str()))
                    .collect();
                (
                    format!("lane {}", l.lane),
                    sids.iter().any(|r| f.live(&r.session_id)),
                    sids.iter()
                        .map(|r| r.active.max(r.spoke))
                        .max()
                        .unwrap_or(0),
                    l.lane.clone(),
                )
            }
            (None, None) => continue,
        };
        let shell = w.commands.iter().all(|c| hunt::is_shell(c));
        let win = Window {
            target,
            command: if shell {
                w.commands.first().cloned().unwrap_or_default()
            } else {
                w.commands.join(",")
            },
            path: w.path.clone(),
            opened_by: Some(opened_by),
            session_live: live,
            last_seen,
            work: if shell && !live {
                folder_work(&w.path)
            } else {
                Vec::new()
            },
            source,
        };
        out.extend(hunt::empty_window(&win, &f.machine, t, f.now));
    }
    out
}

// ------------------------------------------------------------ processes

fn procs_path(state: &Path) -> PathBuf {
    state.join("hunt").join("procs.json")
}

fn read_table(path: &Path) -> ProcTable {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

/// A variable in a process's environment (Linux), when it is readable and
/// set.
fn env_var(pid: i64, name: &str) -> Option<String> {
    let raw = std::fs::read(format!("/proc/{pid}/environ")).ok()?;
    let key = format!("{name}=");
    raw.split(|b| *b == 0)
        .find_map(|kv| kv.strip_prefix(key.as_bytes()))
        .map(|v| String::from_utf8_lossy(v).into_owned())
        .filter(|v| !v.is_empty())
}

/// A process's start, in clock ticks since boot (`/proc/<pid>/stat` field
/// 22), when it lives and is not a zombie.
fn start_ticks(pid: i64) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let (_, rest) = stat.rsplit_once(") ")?;
    let mut fields = rest.split_whitespace();
    if fields.next()? == "Z" {
        return None;
    }
    // `rest` starts at field 3 (state); field 22 is the 20th from here.
    fields.nth(18)?.parse().ok()
}

/// A process's start in Unix seconds, when known.
fn start_unix(pid: i64) -> Option<u64> {
    let boot = crate::sessions::ctx::booted_ms()?;
    let ticks = start_ticks(pid)?;
    u64::try_from(boot / 1000).ok().map(|b| b + ticks / USER_HZ)
}

/// This user's processes whose environment carries `FOREMAIN_SESSION`.
fn tied_processes() -> Vec<LiveProc> {
    let Ok(rd) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for e in rd.flatten() {
        let name = e.file_name();
        let Some(pid) = name.to_str().and_then(|s| s.parse::<i64>().ok()) else {
            continue;
        };
        // Another user's environment is unreadable; that read fails here.
        let Some(session) = env_var(pid, SESSION_VAR) else {
            continue;
        };
        let Some(start) = start_ticks(pid) else {
            continue;
        };
        let command = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
        let command = command
            .split(|c| *c == 0)
            .filter(|a| !a.is_empty())
            .map(|a| String::from_utf8_lossy(a).into_owned())
            .collect::<Vec<_>>()
            .join(" ");
        out.push(LiveProc {
            pid,
            start,
            command,
            session,
        });
    }
    out
}

fn orphan_findings(sctx: &SCtx, f: &Facts, t: &Times, unread: &mut Vec<String>) -> Vec<Finding> {
    if !cfg!(target_os = "linux") {
        unread.push("processes: the process record is read on Linux only".into());
        return Vec::new();
    }
    let table = read_table(&procs_path(&sctx.state));
    table
        .procs
        .values()
        .filter_map(|r| {
            let cgroup = std::fs::read_to_string(format!("/proc/{}/cgroup", r.pid)).ok();
            let why = hunt::exempt(&r.command, cgroup.as_deref(), false);
            hunt::orphan(
                r,
                f.live(&r.session),
                start_ticks(r.pid),
                why.as_deref(),
                &f.machine,
                t,
                f.now,
            )
        })
        .collect()
}

/// The keeper's process record (49.3), every minute on Linux: fold this
/// user's processes that carry `FOREMAIN_SESSION` into
/// `${state}/hunt/procs.json`. Returns a line for the keeper's log when it
/// failed.
pub fn keeper_pass(sctx: &SCtx, last: &mut Option<Instant>) -> Option<String> {
    if !cfg!(target_os = "linux") || last.is_some_and(|t| t.elapsed() < RECORD_EVERY) {
        return None;
    }
    *last = Some(Instant::now());
    let r = (|| -> Result<(), String> {
        let (_, times) = config(sctx)?;
        let seen = tied_processes();
        let cache = crate::sessions::accounts::read(sctx);
        let rows = crate::sessions::top::local_rows(sctx, cache.as_ref());
        let live: BTreeSet<String> = rows
            .iter()
            .filter(|r| r.state != View::Idle || r.pid.is_some_and(crate::tools::procs_pid_alive))
            .map(|r| r.session_id.clone())
            .collect();
        let path = procs_path(&sctx.state);
        let mut table = read_table(&path);
        let before = table.clone();
        table.fold(
            &seen,
            &|s| live.contains(s),
            &start_ticks,
            sctx.now,
            times.orphan_keep,
        );
        if table == before {
            return Ok(());
        }
        if let Some(dir) = path.parent() {
            foremain_sys::fsx::ensure_private_dir(dir).map_err(|e| e.to_string())?;
        }
        let text = serde_json::to_vec_pretty(&table).map_err(|e| e.to_string())?;
        crate::hook::state::write_private(&path, &text)
            .map_err(|e| format!("{}: {e}", path.display()))
    })();
    r.err().map(|e| format!("hunt: process record: {e}"))
}

// ------------------------------------------------------------ claims

/// The plain-git claims of a repository, as last fetched: no fetch is made.
fn repo_claims(repo: &str) -> Vec<foremain_core::issue_claim::ClaimFile> {
    let d = Path::new(repo);
    let r = format!(
        "refs/remotes/origin/{}",
        foremain_core::issue_claim::CLAIMS_BRANCH
    );
    let Some(names) = crate::sessions::ledger::git_out(d, &["ls-tree", "--name-only", &r]) else {
        return Vec::new();
    };
    names
        .lines()
        .filter(|n| Path::new(n).extension().is_some_and(|x| x == "yaml"))
        .filter_map(|n| crate::sessions::ledger::git_out(d, &["show", &format!("{r}:{n}")]))
        .filter_map(|t| foremain_core::issue_claim::ClaimFile::parse(&t).ok())
        .collect()
}

fn claim_findings(f: &Facts, t: &Times) -> Vec<Finding> {
    let repos: BTreeSet<&str> = f
        .ledger
        .values()
        .filter_map(|e| e.repo.as_deref())
        .collect();
    let mut out = Vec::new();
    for repo in repos {
        for c in repo_claims(repo) {
            let sid = c.holder.session_id.clone();
            if sid.is_empty() {
                continue;
            }
            let machine = f.all_ledger.get(&sid).map(|e| e.machine.clone());
            let (fresh, live) = match machine.as_deref() {
                Some(m) if m == f.machine => (true, f.live(&sid)),
                Some(m) => match f.fresh.iter().find(|h| h.machine == m) {
                    Some(h) => (true, h.top.sessions.iter().any(|r| r.session_id == sid)),
                    None => (false, false),
                },
                None => (false, false),
            };
            let claim = Claim {
                key: c.issue.clone(),
                place: format!("{repo} {}", foremain_core::issue_claim::CLAIMS_BRANCH),
                session: sid.clone(),
                machine,
                machine_fresh: fresh,
                session_live: live,
                last_seen: f.last_seen(&sid),
                track: c.track.clone(),
            };
            out.extend(hunt::stale_claim(&claim, t, f.now));
        }
    }
    out
}

// ------------------------------------------------------------ leases

fn missing_path(state: &Path) -> PathBuf {
    state.join("hunt").join("lease-missing.json")
}

fn lease_findings(sctx: &SCtx, f: &Facts, t: &Times, unread: &mut Vec<String>) -> Vec<Finding> {
    if f.leases.is_empty() {
        return Vec::new();
    }
    // When each lane was first seen without a session, so "two heartbeats
    // in a row" is two heartbeat periods since then.
    let path = missing_path(&sctx.state);
    let before: BTreeMap<String, i64> = std::fs::read_to_string(&path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    let mut now_missing = BTreeMap::new();
    let mut out = Vec::new();
    for l in &f.leases {
        let has = f.rows.iter().any(|r| {
            (l.session
                .as_deref()
                .is_some_and(|s| s == r.session_id || r.tab.as_deref() == Some(s))
                || r.tab.as_deref() == Some(l.lane.as_str()))
                && f.live(&r.session_id)
        });
        if has {
            continue;
        }
        let first = *before.get(&l.lane).unwrap_or(&f.now);
        now_missing.insert(l.lane.clone(), first);
        let beats = u32::try_from((f.now - first) / f.heartbeat.max(1)).unwrap_or(u32::MAX) + 1;
        let taken = foremain_core::session::parse_rfc3339(&l.taken_at).unwrap_or(f.now);
        let script = sctx.launch_dir().join(format!("lane-{}.sh", l.lane));
        let starting = crate::hook::state::age_secs(&script, f.now)
            .is_some_and(|a| i64::try_from(a).unwrap_or(i64::MAX) <= t.start_window);
        let facts = LeaseFacts {
            lane: l.lane.clone(),
            owner: l.owner.clone(),
            unexpired: !l.expired(f.now),
            owner_live: true,
            missing_beats: beats,
            taken,
            pending: false,
            starting,
            work: !l.prs.is_empty() || !l.branches.is_empty(),
        };
        out.extend(hunt::lease_without_session(&facts, t, f.now));
    }
    if now_missing != before {
        let w = (|| -> Result<(), String> {
            if let Some(dir) = path.parent() {
                foremain_sys::fsx::ensure_private_dir(dir).map_err(|e| e.to_string())?;
            }
            let text = serde_json::to_vec(&now_missing).map_err(|e| e.to_string())?;
            crate::hook::state::write_private(&path, &text).map_err(|e| e.to_string())
        })();
        if let Err(e) = w {
            unread.push(format!("{}: {e}", path.display()));
        }
    }
    out
}

// ------------------------------------------------------------ locks

fn lock_findings(sctx: &SCtx, f: &Facts) -> Vec<Finding> {
    let mut dirs: BTreeSet<PathBuf> = f
        .ledger
        .values()
        .filter(|e| e.state != EntryState::Closed)
        .flat_map(|e| [Some(e.cwd.clone()), e.repo.clone()])
        .flatten()
        .map(|d| Path::new(&d).join(foremain_core::loops::DIR))
        .collect();
    dirs.retain(|d| d.is_dir());
    let mut locks = Vec::new();
    for d in dirs {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().is_none_or(|x| x != "lock") {
                continue;
            }
            let Some((pid, at)) = std::fs::read_to_string(&p)
                .ok()
                .and_then(|t| foremain_core::loops::parse_lock(&t))
            else {
                continue;
            };
            locks.push((p, i64::from(pid), Some(at)));
        }
    }
    let overwatch = sctx.keeper_dir().join("overwatch.pid");
    if let Some(pid) = std::fs::read_to_string(&overwatch)
        .ok()
        .and_then(|t| t.trim().parse::<i64>().ok())
    {
        locks.push((overwatch, pid, None));
    }
    locks
        .into_iter()
        .filter_map(|(p, pid, start)| {
            let l = Lock {
                path: p.display().to_string(),
                pid,
                start,
                pid_start: start_unix(pid),
                pid_alive: crate::tools::procs_pid_alive(pid) && start_ticks(pid).is_some(),
            };
            hunt::dead_lock(&l, &f.machine)
        })
        .collect()
}

// ------------------------------------------------------------ owner rows

fn owner_row_findings(sctx: &SCtx, f: &Facts, t: &Times) -> Vec<Finding> {
    let path = sctx.keeper_dir().join("stalled-notified.json");
    let Some(sent) = std::fs::read_to_string(&path)
        .ok()
        .and_then(|t| serde_json::from_str::<BTreeMap<String, serde_json::Value>>(&t).ok())
    else {
        return Vec::new();
    };
    let file = path.display().to_string();
    sent.keys()
        .filter_map(|key| {
            let sid = key.strip_prefix("session:")?;
            // Judged only for a session this machine's ledger knows.
            let e = f.ledger.get(sid)?;
            let gone = if e.state == EntryState::Closed {
                Some("its ledger entry is closed".to_owned())
            } else if !f.live(sid) && f.now - f.last_seen(sid) >= t.gone_after {
                Some(format!(
                    "no live session on {} for {}",
                    f.machine,
                    session_view::ago(f.now, f.last_seen(sid))
                ))
            } else {
                None
            };
            hunt::gone_notice(key, gone.as_deref(), &file, &f.machine)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_text_names_each_finding_its_evidence_and_the_clean() {
        let f = Finding {
            kind: Kind::DeadLock,
            subject: "/r/.foremain/loops/b.lock".into(),
            machine: "m1".into(),
            evidence: vec!["pid 4 is not running".into()],
            source: "b".into(),
            clean: "remove /r/.foremain/loops/b.lock".into(),
            reset: None,
        };
        let l = lines(
            &[f],
            &["s-9  idle 3h  mine".into()],
            &["tmux windows: tmux failed".into()],
        );
        assert!(l.contains(&"not judged: 1 idle session(s) foremAIn did not start".to_owned()));
        assert_eq!(l[0], "1 finding(s), dry run: nothing was changed");
        assert!(l.contains(&"dead-lock  /r/.foremain/loops/b.lock  (dead-lock · b)".to_owned()));
        assert!(l.contains(&"  a clean would: remove /r/.foremain/loops/b.lock".to_owned()));
        assert!(l.contains(&"  - tmux windows: tmux failed".to_owned()));
        assert_eq!(
            lines(&[], &[], &[])[0],
            "no zombies found on this machine (dry run)"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn this_process_has_a_start_time_and_its_environment_reads() {
        let me = i64::from(std::process::id());
        assert!(start_ticks(me).is_some());
        assert!(start_unix(me).is_some());
        assert!(env_var(me, "PATH").is_some());
        assert!(env_var(me, "NEVER_SET_IN_A_TEST").is_none());
    }
}
