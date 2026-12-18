//! `foremain sessions ledger` (design 36.1): the declared list of sessions
//! that should be running, which `sessions restore` reads after a restart.
//!
//! One JSON file per session under
//! `${XDG_STATE_HOME}/foremain/continuity/ledger/`, written by the hook
//! dispatcher's `continuity.record` step and by launchers, and copied to
//! `sessions.bus` (topic `continuity`) so every computer knows the others'
//! sets. Decisions are in `foremain_core::continuity`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use clap::{Arg, ArgAction, ArgMatches, Command};
use foremain_core::continuity::{self, Entry, EntryState, Ledger, Role, Update};
use foremain_core::session_view::clip;

use super::collect;
use super::ctx::Ctx;
use crate::hook::state;

const GIT_TIMEOUT: Duration = Duration::from_secs(10);

fn flag(name: &'static str, help: &'static str) -> Arg {
    Arg::new(name)
        .long(name)
        .action(ArgAction::SetTrue)
        .help(help)
}

fn opt(name: &'static str, value: &'static str, help: &'static str) -> Arg {
    Arg::new(name).long(name).value_name(value).help(help)
}

fn bus_arg() -> Arg {
    opt(
        "bus",
        "NAME",
        "Bus to copy the entry to [default: sessions.bus in the foremain config, then FOREMAIN_BUS]",
    )
}

/// The `sessions ledger` command.
pub fn command() -> Command {
    Command::new("ledger")
        .about("The session ledger: which sessions should be running, where, under which account, from which brief (design 36.1)")
        .subcommand_required(true)
        .subcommand(
            Command::new("record")
                .about("Write or update this session's ledger entry (hooks and launchers call it; every field is optional)")
                .arg(opt("session", "ID", "Session id [default: CLAUDE_CODE_SESSION_ID, FOREMAIN_SESSION_ID]"))
                .arg(opt("harness", "HARNESS", "claude-code or codex [default: claude-code, or the entry's]"))
                .arg(opt("cwd", "DIR", "The folder it runs in [default: the current folder]"))
                .arg(opt("role", "ROLE", "coordinator, lead, reviewer or worker"))
                .arg(opt("owner", "WHO", "The session it reports to, or the person who owns it"))
                .arg(opt("brief", "FILE", "The brief it was started from"))
                .arg(opt("name", "NAME", "Its name or tab title"))
                .arg(opt("loop", "CADENCE", "Its /loop: an interval (20m) or 'dynamic', with the prompt; '' clears"))
                .arg(Arg::new("watcher").long("watcher").value_name("CMD").action(ArgAction::Append).help("A background watcher it armed (repeat); replaces the list"))
                .arg(flag("no-watchers", "Clear the watcher list"))
                .arg(opt("doing", "TEXT", "What it is doing, one line"))
                .arg(opt("next", "TEXT", "Its next step, one line"))
                .arg(opt("config-dir", "DIR", "Its harness config directory [default: CLAUDE_CONFIG_DIR]"))
                .arg(opt("terminal", "WHERE", "tmux:<session>:<window> or iterm:<tab> [default: read from TMUX_PANE]"))
                .arg(bus_arg())
                .arg(flag("quiet", "Print nothing on success")),
        )
        .subcommand(
            Command::new("close")
                .about("Take a session out of the ledger's wanted set (a close-out does this); restore leaves it")
                .arg(Arg::new("session").value_name("ID").help("Session id [default: this session]"))
                .arg(opt("reason", "TEXT", "Why").default_value("closed out"))
                .arg(bus_arg()),
        )
        .subcommand(
            Command::new("list")
                .about("The ledger: this computer's entries, and with --all every computer's from the bus")
                .arg(flag("all", "Every computer's entries, from this ledger and the bus"))
                .arg(flag("closed", "Also show closed entries"))
                .arg(bus_arg())
                .arg(flag("json", "Print the entries as JSON")),
        )
        .subcommand(
            Command::new("run")
                .about("Keep a long run's record in this session's ledger entry (a timed bench run, a cloud job): what it is, the phase it reached, how to resume or restart it")
                .subcommand_required(true)
                .arg(opt("session", "ID", "Session id [default: this session]").global(true))
                .arg(bus_arg().global(true))
                .subcommand(
                    Command::new("start")
                        .about("Record a run that has started")
                        .arg(Arg::new("id").long("id").value_name("ID").required(true).help("The run's id (a job name, a run id)"))
                        .arg(opt("what", "TEXT", "What it is, one line"))
                        .arg(opt("phase", "TEXT", "The phase it starts in"))
                        .arg(opt("resume", "CMD", "The command that picks it up where it stopped"))
                        .arg(opt("restart", "CMD", "The command that starts it again"))
                        .arg(opt("record", "PATH", "Where its output and records go")),
                )
                .subcommand(
                    Command::new("phase")
                        .about("Record the phase a run reached")
                        .arg(Arg::new("id").long("id").value_name("ID").required(true))
                        .arg(Arg::new("phase").required(true).value_name("PHASE"))
                        .arg(opt("resume", "CMD", "The command that picks it up from here")),
                )
                .subcommand(
                    Command::new("end")
                        .about("Record that a run ended")
                        .arg(Arg::new("id").long("id").value_name("ID").required(true))
                        .arg(flag("failed", "It failed"))
                        .arg(opt("phase", "TEXT", "The phase it ended in")),
                ),
        )
        .subcommand(
            Command::new("seed")
                .about("Record every session running on this computer now (Claude Code's live registry), with its account, folder and tmux window")
                .arg(opt("tmux", "SESSION", "Adopt the sessions whose window is in this tmux session, and record no other").conflicts_with("all"))
                .arg(flag("all", "Adopt every running session, a person's own ones too"))
                .arg(opt("owner", "WHO", "Who the adopted sessions report to, for an entry that names no owner; 'foremain hunt' judges a session only when its entry names an owner or a brief").requires("adopt"))
                .group(clap::ArgGroup::new("adopt").args(["tmux", "all"]))
                .arg(flag("dry-run", "Print what would be recorded"))
                .arg(bus_arg()),
        )
}

/// Run `continuity <verb>`.
pub fn run(ctx: &Ctx, m: &ArgMatches) -> ExitCode {
    let r = match m.subcommand() {
        Some(("record", a)) => record_cmd(ctx, a),
        Some(("close", a)) => close_cmd(ctx, a),
        Some(("list", a)) => list_cmd(ctx, a),
        Some(("seed", a)) => seed_cmd(ctx, a),
        Some(("run", a)) => run_cmd(ctx, a),
        _ => Err("a verb is required: record, close, list, seed or run".into()),
    };
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("foremain sessions ledger: {e}");
            ExitCode::from(1)
        }
    }
}

// ---------------------------------------------------------------- storage

/// The ledger folder.
pub fn ledger_dir(ctx: &Ctx) -> PathBuf {
    ctx.state.join("continuity/ledger")
}

fn entry_path(ctx: &Ctx, sid: &str) -> PathBuf {
    let safe = continuity::wip_ref(sid);
    let leaf = safe.trim_start_matches(continuity::WIP_REF_PREFIX);
    ledger_dir(ctx).join(format!("{leaf}.json"))
}

fn log(ctx: &Ctx, msg: &str) {
    let line = format!(
        "{} sessions.ledger {msg}",
        foremain_core::session::rfc3339(ctx.now)
    );
    let _ = state::append_log(&ctx.state.join("foremain.log"), &line);
}

/// This computer's entry for `sid`.
pub fn load(ctx: &Ctx, sid: &str) -> Option<Entry> {
    let t = fs::read_to_string(entry_path(ctx, sid)).ok()?;
    serde_json::from_str(&t).ok()
}

/// Every entry in this computer's ledger folder.
pub fn load_all(ctx: &Ctx) -> Vec<Entry> {
    let mut out = Vec::new();
    if let Ok(rd) = fs::read_dir(ledger_dir(ctx)) {
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().is_some_and(|x| x == "json")
                && let Ok(t) = fs::read_to_string(&p)
                && let Ok(e) = serde_json::from_str::<Entry>(&t)
            {
                out.push(e);
            }
        }
    }
    out.sort_by(|a, b| a.session_id.cmp(&b.session_id));
    out
}

/// Write `e` and copy it to the bus when one is named. The bus copy is best
/// effort: a failure is returned as a note, never as an error, because the
/// local entry is what restore on this computer reads.
pub fn save(ctx: &Ctx, e: &Entry, bus: Option<&str>) -> Result<Option<String>, String> {
    let mut text = serde_json::to_vec_pretty(e).map_err(|x| x.to_string())?;
    text.push(b'\n');
    let p = entry_path(ctx, &e.session_id);
    state::write_private(&p, &text).map_err(|x| format!("write {}: {x}", p.display()))?;
    Ok(bus.and_then(|b| post(ctx, b, e).err()))
}

fn bus_name(ctx: &Ctx, a: &ArgMatches) -> Option<String> {
    a.get_one::<String>("bus")
        .cloned()
        .or_else(|| ctx.config.bus.clone())
        .or_else(|| ctx.env.first(&["FOREMAIN_BUS"]).map(str::to_owned))
        .filter(|b| !b.is_empty())
}

fn post(ctx: &Ctx, bus: &str, e: &Entry) -> Result<(), String> {
    let opened =
        foremain_bus::ops::open(&ctx.env, &ctx.home, Some(bus)).map_err(|x| x.to_string())?;
    let o = foremain_bus::ops::PostOpts {
        level: "info".into(),
        topic: continuity::TOPIC.into(),
        msg: serde_json::to_string(e).map_err(|x| x.to_string())?,
        force: true,
        ..Default::default()
    };
    foremain_bus::ops::post(&opened.bus, &opened.identity, &o).map_err(|x| x.to_string())?;
    Ok(())
}

/// Every computer's entries: this ledger folder, then the bus's copies
/// (the newest copy of each entry wins).
pub fn ledger_with_bus(ctx: &Ctx, bus: Option<&str>) -> Ledger {
    let mut l = Ledger::default();
    for e in load_all(ctx) {
        l.fold(e);
    }
    if let Some(bus) = bus
        && let Ok(opened) = foremain_bus::ops::open(&ctx.env, &ctx.home, Some(bus))
    {
        let size = opened.bus.size(foremain_core::bus::INTERNAL).unwrap_or(0);
        if let Ok((recs, _)) = opened.bus.read(
            foremain_core::bus::INTERNAL,
            size.saturating_sub(8 * 1024 * 1024),
        ) {
            for r in recs {
                if r.event.topic != continuity::TOPIC {
                    continue;
                }
                if let Ok(e) = serde_json::from_str::<Entry>(&r.event.msg) {
                    l.fold(e);
                }
            }
        }
    }
    l
}

// ---------------------------------------------------------------- facts

/// The git facts of a folder: main checkout, origin URL, branch, linked
/// worktree.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct GitFacts {
    /// Main checkout.
    pub repo: Option<String>,
    /// origin URL.
    pub remote: Option<String>,
    /// Branch, `HEAD` when detached.
    pub branch: Option<String>,
    /// A linked worktree.
    pub worktree: bool,
}

pub(crate) fn git_out(dir: &Path, args: &[&str]) -> Option<String> {
    match foremain_git::git(args, Some(dir), GIT_TIMEOUT) {
        foremain_git::Outcome::Success(o) => {
            Some(o.stdout.trim().to_owned()).filter(|s| !s.is_empty())
        }
        _ => None,
    }
}

/// Read a folder's git facts.
pub fn git_facts(dir: &Path) -> GitFacts {
    let Some(top) = git_out(dir, &["rev-parse", "--show-toplevel"]) else {
        return GitFacts::default();
    };
    let common = git_out(
        dir,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    );
    let main = common
        .as_deref()
        .map(|c| c.trim_end_matches("/.git").to_owned());
    GitFacts {
        worktree: main.as_deref().is_some_and(|m| m != top),
        repo: main,
        remote: git_out(dir, &["remote", "get-url", "origin"]),
        branch: git_out(dir, &["rev-parse", "--abbrev-ref", "HEAD"]),
    }
}

/// `tmux:<session>:<window>` for a tmux pane id (`%12`), asked of the
/// server at `socket`, else of the one this process belongs to.
fn tmux_place(socket: Option<&str>, pane: &str) -> Option<String> {
    let mut args = socket.map_or_else(Vec::new, |s| vec!["-S", s]);
    args.extend(["display-message", "-p", "-t", pane, "#S:#W"]);
    match foremain_git::run("tmux", args, None, GIT_TIMEOUT) {
        foremain_git::Outcome::Success(o) => {
            let s = o.stdout.trim();
            (!s.is_empty()).then(|| format!("tmux:{s}"))
        }
        _ => None,
    }
}

fn terminal_here(ctx: &Ctx) -> Option<String> {
    if let Some(p) = ctx.env.first(&["TMUX_PANE"]) {
        return tmux_place(None, p);
    }
    ctx.env
        .first(&["ITERM_SESSION_ID"])
        .map(|s| format!("iterm:{s}"))
}

fn account_of(config_dir: &str) -> Option<String> {
    let leaf = Path::new(config_dir).file_name()?.to_str()?;
    Some(leaf.strip_prefix(".claude-acct-").map_or_else(
        || {
            if leaf == ".claude" {
                "default".to_owned()
            } else {
                leaf.to_owned()
            }
        },
        str::to_owned,
    ))
}

/// The facts-filled update for a session in `cwd`: git, account, terminal.
fn observed(cwd: &Path, config_dir: Option<String>, terminal: Option<String>) -> Update {
    let g = git_facts(cwd);
    Update {
        cwd: Some(cwd.display().to_string()),
        account: config_dir.as_deref().and_then(account_of),
        config_dir,
        repo: g.repo,
        remote: g.remote,
        branch: g.branch,
        worktree: Some(g.worktree),
        terminal,
        ..Update::default()
    }
}

/// Apply `u` to `sid`'s entry, creating it when absent; write it when
/// anything changed. Returns the entry and whether it changed.
pub fn upsert(
    ctx: &Ctx,
    sid: &str,
    harness: Option<&str>,
    u: &Update,
    bus: Option<&str>,
) -> Result<(Entry, bool, Option<String>), String> {
    if !foremain_core::recover::valid_session_id(sid) {
        return Err(format!("'{sid}' is not a session id"));
    }
    let now = foremain_core::session::rfc3339(ctx.now);
    let (mut e, new) = match load(ctx, sid) {
        Some(e) => (e, false),
        None => (
            Entry::new(
                sid,
                harness.unwrap_or("claude-code"),
                &ctx.machine,
                u.cwd.as_deref().unwrap_or(""),
                &now,
            ),
            true,
        ),
    };
    let mut u = u.clone();
    if let Some(h) = harness {
        u.harness = Some(h.to_owned());
    }
    let changed = e.apply(&u, &now) || new;
    let note = if changed { save(ctx, &e, bus)? } else { None };
    Ok((e, changed, note))
}

fn this_session(ctx: &Ctx) -> Option<String> {
    ctx.env
        .first(&["CLAUDE_CODE_SESSION_ID", "FOREMAIN_SESSION_ID"])
        .map(str::to_owned)
}

// ---------------------------------------------------------------- verbs

fn s(a: &ArgMatches, k: &str) -> Option<String> {
    a.get_one::<String>(k).cloned()
}

fn record_cmd(ctx: &Ctx, a: &ArgMatches) -> Result<(), String> {
    let sid = s(a, "session")
        .or_else(|| this_session(ctx))
        .ok_or("no session id: pass --session or run inside a session")?;
    // A new entry, or a named folder, is observed (git, account, window);
    // otherwise only the fields given change, so a launcher or a second
    // shell recording a next step does not move the session to its own
    // folder, account or window.
    let existing = load(ctx, &sid);
    let given_cwd = s(a, "cwd");
    let mut u = if existing.is_none() || given_cwd.is_some() {
        let cwd = given_cwd.map_or_else(
            || std::env::current_dir().map_err(|e| e.to_string()),
            |c| Ok(PathBuf::from(c)),
        )?;
        let config_dir =
            s(a, "config-dir").or_else(|| ctx.env.first(&["CLAUDE_CONFIG_DIR"]).map(str::to_owned));
        let terminal = s(a, "terminal").or_else(|| terminal_here(ctx));
        observed(&cwd, config_dir, terminal)
    } else {
        Update {
            account: s(a, "config-dir").as_deref().and_then(account_of),
            config_dir: s(a, "config-dir"),
            terminal: s(a, "terminal"),
            ..Update::default()
        }
    };
    if let Some(r) = s(a, "role") {
        u.role = Some(Role::parse(&r).ok_or(format!(
            "role '{r}' is not one of coordinator, lead, reviewer, worker"
        ))?);
    }
    u.owner = s(a, "owner");
    u.brief = s(a, "brief");
    u.name = s(a, "name");
    u.loop_cadence = s(a, "loop");
    u.doing = s(a, "doing");
    u.next_step = s(a, "next");
    if a.get_flag("no-watchers") {
        u.watchers = Some(Vec::new());
    } else if let Some(w) = a.get_many::<String>("watcher") {
        u.watchers = Some(w.cloned().collect());
    }
    let bus = bus_name(ctx, a);
    let (e, changed, note) = upsert(ctx, &sid, s(a, "harness").as_deref(), &u, bus.as_deref())?;
    if !a.get_flag("quiet") {
        println!(
            "{} {}  {}  {}  {}",
            if changed { "recorded" } else { "unchanged" },
            clip(&e.session_id, 8),
            e.role.name(),
            e.cwd,
            e.next_step.as_deref().unwrap_or("-")
        );
    }
    if let Some(n) = note {
        eprintln!("note: the bus copy was not posted: {n}");
    }
    Ok(())
}

fn close_cmd(ctx: &Ctx, a: &ArgMatches) -> Result<(), String> {
    let sid = s(a, "session")
        .or_else(|| this_session(ctx))
        .ok_or("no session id: name one or run inside a session")?;
    let reason = s(a, "reason").unwrap_or_else(|| "closed out".into());
    let bus = bus_name(ctx, a);
    let Some(mut e) = load(ctx, &sid) else {
        println!("not in the ledger: {sid}");
        return Ok(());
    };
    e.close(&reason, &foremain_core::session::rfc3339(ctx.now));
    if let Some(n) = save(ctx, &e, bus.as_deref())? {
        eprintln!("note: the bus copy was not posted: {n}");
    }
    println!("closed {}  {reason}", clip(&sid, 8));
    Ok(())
}

fn list_cmd(ctx: &Ctx, a: &ArgMatches) -> Result<(), String> {
    let bus = bus_name(ctx, a);
    let l = if a.get_flag("all") {
        ledger_with_bus(ctx, bus.as_deref())
    } else {
        let mut l = Ledger::default();
        for e in load_all(ctx) {
            l.fold(e);
        }
        l
    };
    let closed = a.get_flag("closed");
    let mut rows: Vec<&Entry> = l
        .entries
        .values()
        .filter(|e| closed || e.state == EntryState::Active)
        .collect();
    rows.sort_by(|x, y| {
        x.machine
            .cmp(&y.machine)
            .then(x.role.cmp(&y.role))
            .then(y.updated.cmp(&x.updated))
    });
    if a.get_flag("json") {
        println!(
            "{}",
            serde_json::to_string_pretty(&rows).map_err(|e| e.to_string())?
        );
        return Ok(());
    }
    let mut per: BTreeMap<&str, usize> = BTreeMap::new();
    for e in &rows {
        *per.entry(e.machine.as_str()).or_default() += 1;
        println!(
            "{:<12} {}  {:<11} {:<22} {:<10} {}  next: {}",
            clip(&e.machine, 12),
            clip(&e.session_id, 8),
            e.role.name(),
            clip(
                e.name.as_deref().or(e.terminal.as_deref()).unwrap_or("-"),
                22
            ),
            e.account.as_deref().unwrap_or("-"),
            e.cwd,
            clip(e.next_step.as_deref().unwrap_or("-"), 80)
        );
    }
    let summary: Vec<String> = per.iter().map(|(m, n)| format!("{m} {n}")).collect();
    println!(
        "{} entr{}{}",
        rows.len(),
        if rows.len() == 1 { "y" } else { "ies" },
        if summary.is_empty() {
            String::new()
        } else {
            format!(" ({})", summary.join(", "))
        }
    );
    Ok(())
}

fn run_cmd(ctx: &Ctx, a: &ArgMatches) -> Result<(), String> {
    let sid = s(a, "session")
        .or_else(|| this_session(ctx))
        .ok_or("no session id: pass --session or run inside a session")?;
    let bus = bus_name(ctx, a);
    let (verb, v) = a.subcommand().ok_or("run: start, phase or end")?;
    let id = s(v, "id").unwrap_or_default();
    let run = match verb {
        "start" => continuity::Run {
            id: id.clone(),
            what: s(v, "what").unwrap_or_default(),
            phase: s(v, "phase").unwrap_or_else(|| "started".into()),
            resume: s(v, "resume"),
            restart: s(v, "restart"),
            record: s(v, "record"),
            state: "running".into(),
            ..continuity::Run::default()
        },
        "phase" => continuity::Run {
            id: id.clone(),
            phase: s(v, "phase").unwrap_or_default(),
            resume: s(v, "resume"),
            state: "running".into(),
            ..continuity::Run::default()
        },
        "end" => continuity::Run {
            id: id.clone(),
            phase: s(v, "phase").unwrap_or_default(),
            state: if v.get_flag("failed") {
                "failed"
            } else {
                "done"
            }
            .into(),
            ..continuity::Run::default()
        },
        other => return Err(format!("run {other}: not a verb")),
    };
    let mut e = if let Some(e) = load(ctx, &sid) {
        e
    } else {
        let cwd = std::env::current_dir().map_err(|x| x.to_string())?;
        let config_dir = ctx.env.first(&["CLAUDE_CONFIG_DIR"]).map(str::to_owned);
        let u = observed(&cwd, config_dir, terminal_here(ctx));
        upsert(ctx, &sid, None, &u, None)?.0
    };
    if verb != "start" && !e.runs.iter().any(|r| r.id == id) {
        return Err(format!(
            "no run '{id}' in {}'s entry: record it with run start first",
            clip(&sid, 8)
        ));
    }
    e.record_run(run, &foremain_core::session::rfc3339(ctx.now));
    if let Some(n) = save(ctx, &e, bus.as_deref())? {
        eprintln!("note: the bus copy was not posted: {n}");
    }
    let r = e.runs.iter().find(|r| r.id == id).ok_or("run vanished")?;
    println!("run {}  {}  {}  {}", r.id, r.state, r.phase, clip(&sid, 8));
    Ok(())
}

/// What a hook input asks of the ledger.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HookAct {
    /// Record or refresh the entry.
    Record {
        /// Session id.
        session_id: String,
        /// Its folder.
        cwd: String,
    },
    /// A person ended the session: close the entry.
    Close {
        /// Session id.
        session_id: String,
        /// The harness's end reason.
        reason: String,
    },
    /// Nothing to do.
    None,
}

/// Decide from a Claude Code or Codex hook input. `SessionStart` and
/// `UserPromptSubmit` record; `SessionEnd` closes only when a person ended
/// the session (a restart ends it with no hook, or with `other`).
pub fn hook_act(input: &str) -> HookAct {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(input) else {
        return HookAct::None;
    };
    let g = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_owned();
    let sid = g("session_id");
    if sid.is_empty() {
        return HookAct::None;
    }
    match g("hook_event_name").as_str() {
        "SessionEnd" => {
            let reason = g("reason");
            if continuity::PERSON_ENDED.contains(&reason.as_str()) {
                HookAct::Close {
                    session_id: sid,
                    reason: format!("session ended ({reason})"),
                }
            } else {
                HookAct::None
            }
        }
        "SessionStart" | "UserPromptSubmit" | "" => HookAct::Record {
            session_id: sid,
            cwd: g("cwd"),
        },
        _ => HookAct::None,
    }
}

/// How often a prompt refreshes an unchanged entry's facts: the git facts
/// and the terminal are read at most this often per session.
const REFRESH_SECS: i64 = 600;

/// The ledger step of `foremain hook` (`continuity.record`, design 36.1).
pub fn from_hook_event(
    kind: foremain_core::event::EventKind,
    session_id: Option<&str>,
    cwd: Option<&str>,
    input: &str,
    harness: &str,
) -> Result<(), String> {
    use foremain_core::event::EventKind;
    let Some(sid) = session_id.filter(|s| !s.is_empty()) else {
        return Ok(());
    };
    let act = match kind {
        EventKind::SessionStart | EventKind::PromptSubmit => HookAct::Record {
            session_id: sid.to_owned(),
            cwd: cwd.unwrap_or("").to_owned(),
        },
        EventKind::SessionEnd => match hook_act(input) {
            c @ HookAct::Close { .. } => c,
            _ => HookAct::None,
        },
        _ => HookAct::None,
    };
    if act == HookAct::None {
        return Ok(());
    }
    let ctx = Ctx::for_hook()?;
    let bus = ctx
        .config
        .bus
        .clone()
        .or_else(|| ctx.env.first(&["FOREMAIN_BUS"]).map(str::to_owned));
    apply_hook(&ctx, &act, Some(harness), bus.as_deref())
}

/// Record or close the entry a hook input asks for.
pub fn apply_hook(
    ctx: &Ctx,
    act: &HookAct,
    harness: Option<&str>,
    bus: Option<&str>,
) -> Result<(), String> {
    match act {
        HookAct::Record { session_id, cwd } => {
            if let Some(e) = load(ctx, session_id) {
                let age = ctx.now - foremain_core::session::parse_rfc3339(&e.updated).unwrap_or(0);
                if e.state == EntryState::Active && &e.cwd == cwd && age < REFRESH_SECS {
                    return Ok(());
                }
            }
            let dir = if cwd.is_empty() {
                std::env::current_dir().map_err(|e| e.to_string())?
            } else {
                PathBuf::from(cwd)
            };
            let config_dir = ctx.env.first(&["CLAUDE_CONFIG_DIR"]).map(str::to_owned);
            let u = observed(&dir, config_dir, terminal_here(ctx));
            let (_, _, note) = upsert(ctx, session_id, harness, &u, bus)?;
            if let Some(n) = note {
                log(ctx, &format!("bus copy of {session_id}: {n}"));
            }
        }
        HookAct::Close { session_id, reason } => {
            if let Some(mut e) = load(ctx, session_id) {
                e.close(reason, &foremain_core::session::rfc3339(ctx.now));
                save(ctx, &e, bus)?;
            }
        }
        HookAct::None => {}
    }
    Ok(())
}

/// The role a window or session name suggests.
pub fn role_from_name(name: &str) -> Role {
    let n = name.to_ascii_lowercase();
    if n.contains("coord") {
        Role::Coordinator
    } else if n.contains("lead") {
        Role::Lead
    } else if n.contains("review") {
        Role::Reviewer
    } else {
        Role::Worker
    }
}

/// The brief a launch prompt names: the first word that is a path to a
/// Markdown file. A file named after a session id is the resume note a
/// handoff wrote, not a brief, and is passed over.
pub fn brief_in(prompt: &str) -> Option<String> {
    prompt
        .split_whitespace()
        .map(|w| {
            w.trim_matches(|c: char| {
                matches!(c, ',' | '.' | ';' | ':' | '(' | ')' | '\'' | '"' | '`')
            })
        })
        .find(|w| {
            (w.starts_with('/') || w.starts_with("~/"))
                && Path::new(w)
                    .extension()
                    .is_some_and(|x| x.eq_ignore_ascii_case("md"))
                && !is_resume_note(w)
        })
        .map(str::to_owned)
}

/// The file's name starts with a session id (a UUID).
fn is_resume_note(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or("").as_bytes();
    name.len() > 36
        && name[..36].iter().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => *b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

/// The arguments in a `/proc/<pid>/cmdline`: each ends in a NUL, the last
/// one too.
#[cfg(any(target_os = "linux", test))]
fn args_in(raw: &[u8]) -> Vec<String> {
    raw.strip_suffix(b"\0")
        .unwrap_or(raw)
        .split(|b| *b == 0)
        .map(|a| String::from_utf8_lossy(a).into_owned())
        .collect()
}

#[cfg(target_os = "linux")]
fn proc_env(pid: i64, key: &str) -> Option<String> {
    let raw = fs::read(format!("/proc/{pid}/environ")).ok()?;
    raw.split(|b| *b == 0).find_map(|kv| {
        let kv = String::from_utf8_lossy(kv);
        kv.strip_prefix(&format!("{key}=")).map(str::to_owned)
    })
}

#[cfg(not(target_os = "linux"))]
fn proc_env(_pid: i64, _key: &str) -> Option<String> {
    None
}

#[cfg(target_os = "linux")]
fn proc_args(pid: i64) -> Vec<String> {
    fs::read(format!("/proc/{pid}/cmdline")).map_or_default(|raw| args_in(&raw))
}

#[cfg(not(target_os = "linux"))]
fn proc_args(_pid: i64) -> Vec<String> {
    Vec::new()
}

/// Record the running sessions. Only adopted ones (`--tmux`, `--all`) get
/// a brief or an owner from here, because that is what makes
/// `foremain hunt` judge a session (49.1), and a person's own sessions are
/// never judged.
fn seed_cmd(ctx: &Ctx, a: &ArgMatches) -> Result<(), String> {
    let bus = bus_name(ctx, a);
    let dry = a.get_flag("dry-run");
    let owner = s(a, "owner");
    let only = s(a, "tmux").map(|t| format!("tmux:{t}:"));
    let adopt = only.is_some() || a.get_flag("all");
    let live = collect::claude_live(ctx);
    let (mut n, mut seen) = (0, 0);
    for (sid, le) in &live {
        let pid = le.pid.unwrap_or(0);
        let config_dir = proc_env(pid, "CLAUDE_CONFIG_DIR");
        let terminal = crate::hunger_act::session_pane(pid)
            .and_then(|p| tmux_place(Some(&p.socket), &p.id))
            .or_else(|| proc_env(pid, "ITERM_SESSION_ID").map(|s| format!("iterm:{s}")));
        if let Some(only) = &only
            && !terminal.as_deref().is_some_and(|t| t.starts_with(only))
        {
            continue;
        }
        seen += 1;
        let cwd = PathBuf::from(&le.cwd);
        let mut u = observed(&cwd, config_dir, terminal.clone());
        let window = terminal
            .as_deref()
            .and_then(|t| t.rsplit(':').next())
            .map(str::to_owned);
        u.name = le.name.clone().or_else(|| window.clone());
        let args = proc_args(pid);
        let prompt = args.last().cloned().unwrap_or_default();
        let existing = load(ctx, sid);
        if adopt && existing.as_ref().is_none_or(|e| e.brief.is_none()) {
            u.brief = brief_in(&prompt);
        }
        if existing.as_ref().is_none_or(|e| e.owner.is_none()) {
            u.owner.clone_from(&owner);
        }
        if existing.is_none() {
            u.role = Some(role_from_name(
                window.as_deref().or(le.name.as_deref()).unwrap_or(""),
            ));
        }
        if dry {
            println!(
                "would record {}  {:<10} {:<24} {}  brief {}  owner {}",
                clip(sid, 8),
                u.account.as_deref().unwrap_or("-"),
                clip(terminal.as_deref().unwrap_or("-"), 24),
                le.cwd,
                u.brief.as_deref().unwrap_or("-"),
                u.owner
                    .as_deref()
                    .or_else(|| existing.as_ref().and_then(|e| e.owner.as_deref()))
                    .unwrap_or("-")
            );
        } else {
            let (_, changed, note) = upsert(ctx, sid, Some("claude-code"), &u, bus.as_deref())?;
            if changed {
                n += 1;
            }
            if let Some(x) = note {
                eprintln!("note: the bus copy of {} was not posted: {x}", clip(sid, 8));
            }
        }
    }
    if !dry {
        println!(
            "seeded {n} of {seen} running session(s) into {}",
            ledger_dir(ctx).display()
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hook_act_records_on_start_and_prompt_and_closes_only_on_a_person_ending() {
        let start = r#"{"hook_event_name":"SessionStart","session_id":"abc","cwd":"/w"}"#;
        assert_eq!(
            hook_act(start),
            HookAct::Record {
                session_id: "abc".into(),
                cwd: "/w".into()
            }
        );
        let exit =
            r#"{"hook_event_name":"SessionEnd","session_id":"abc","reason":"prompt_input_exit"}"#;
        assert!(matches!(hook_act(exit), HookAct::Close { .. }));
        let other = r#"{"hook_event_name":"SessionEnd","session_id":"abc","reason":"other"}"#;
        assert_eq!(hook_act(other), HookAct::None);
        assert_eq!(hook_act("not json"), HookAct::None);
        assert_eq!(hook_act(r#"{"hook_event_name":"Stop"}"#), HookAct::None);
    }

    #[test]
    fn brief_and_role_from_launch_facts() {
        assert_eq!(
            brief_in("Read ~/inbox/lanes/lane-a.md, then the order").as_deref(),
            Some("~/inbox/lanes/lane-a.md")
        );
        assert_eq!(brief_in("no brief here"), None);
        // A successor's prompt names its predecessor's resume note.
        assert_eq!(
            brief_in(
                "Read /h/.claude/handoffs/6563d88d-d79d-40d7-a145-b56e6454316f-2026-12-18.md first"
            ),
            None
        );
        assert_eq!(
            brief_in(
                "Read /h/6563d88d-d79d-40d7-a145-b56e6454316f.md, then ~/inbox/lanes/lane-a.md"
            )
            .as_deref(),
            Some("~/inbox/lanes/lane-a.md")
        );
        assert_eq!(
            args_in(b"claude\0--name\0a\0Read /b/x.md\0")
                .last()
                .map(String::as_str),
            Some("Read /b/x.md")
        );
        assert_eq!(role_from_name("view-coord"), Role::Coordinator);
        assert_eq!(role_from_name("b-lead-old"), Role::Lead);
        assert_eq!(role_from_name("lane-rows"), Role::Worker);
    }

    #[test]
    fn account_from_config_dir() {
        assert_eq!(account_of("/h/.claude-acct-work").as_deref(), Some("work"));
        assert_eq!(account_of("/h/.claude").as_deref(), Some("default"));
    }
}
