//! `foremain sessions handoff`: end a session that carries a large context
//! and continue its work in a fresh one that starts from a resume note
//! (design 25.1, docs/context-policy.md).
//!
//! The steps, in order:
//!
//! 1. Wait until the session is idle: nothing is sent while a turn or a
//!    tool call runs.
//! 2. Ask it to write its resume note to
//!    `<state>/handoff/<session id>.md` and stop.
//! 3. When no note appears, ask it to reply with the note between a
//!    `BEGIN HANDOFF NOTE` line and an `END HANDOFF NOTE` line, using no
//!    tools, and write that reply to the same path. A session whose tool
//!    calls fail still hands off this way.
//! 4. With no note either way, stop: nothing is restarted.
//! 5. Restart the pane on the standard window: the same account, folder,
//!    name and permission mode, the model without `[1m]`, a new session id,
//!    and one prompt that points at the note. The ledger entry moves to the
//!    new session id and the old one is closed, so `sessions restore` does
//!    not reopen it.

use std::path::{Path, PathBuf};
use std::time::Duration;

use foremain_core::capacity::Key;

use super::limits::{Panes, send_checked};

/// The line that opens a note given in a reply.
pub const BEGIN: &str = "BEGIN HANDOFF NOTE";
/// The line that closes it.
pub const END: &str = "END HANDOFF NOTE";

/// Where the resume note of session `sid` goes.
pub fn note_path(state: &Path, sid: &str) -> PathBuf {
    state.join("handoff").join(format!("{sid}.md"))
}

const WHAT: &str = "what you are doing, the next step, open items and their owners, and the files, branches and pull requests that matter. The next session starts from that note alone.";

/// The first ask: write the note to `note` and stop.
pub fn ask_write(note: &Path) -> String {
    format!(
        "foremain handoff: write your resume note to {} now, then stop and wait. Put in it {WHAT}",
        note.display()
    )
}

/// The second ask: give the note in the reply, between marker lines.
pub fn ask_reply() -> String {
    format!(
        "foremain handoff: reply now with your resume note and use no tools. Put a line {BEGIN} before it and a line {END} after it. In it: {WHAT}"
    )
}

/// The prompt the fresh session starts with.
pub fn resume_prompt(note: &Path) -> String {
    format!(
        "Resume from the handoff note at {}: read it, then carry on with the next step it names.",
        note.display()
    )
}

/// The note in `reply`: the text between the last `BEGIN HANDOFF NOTE`
/// line and the `END HANDOFF NOTE` line after it, trimmed. `None` when the
/// markers are missing or nothing is between them.
pub fn note_in(reply: &str) -> Option<String> {
    let lines: Vec<&str> = reply.lines().collect();
    let begin = lines.iter().rposition(|l| l.trim() == BEGIN)?;
    let end = begin + 1 + lines[begin + 1..].iter().position(|l| l.trim() == END)?;
    let note = lines[begin + 1..end].join("\n").trim().to_owned();
    (!note.is_empty()).then(|| format!("{note}\n"))
}

/// The text of the last assistant message in a Claude Code transcript
/// tail that holds `BEGIN HANDOFF NOTE`, its text blocks joined.
pub fn reply_with_note(tail: &str) -> Option<String> {
    tail.lines().rev().find_map(|l| {
        let v: serde_json::Value = serde_json::from_str(l).ok()?;
        if v.get("type")?.as_str()? != "assistant" {
            return None;
        }
        let text: Vec<&str> = v
            .pointer("/message/content")?
            .as_array()?
            .iter()
            .filter(|b| b.get("type").and_then(|t| t.as_str()) == Some("text"))
            .filter_map(|b| b.get("text")?.as_str())
            .collect();
        let text = text.join("\n");
        text.contains(BEGIN).then_some(text)
    })
}

/// The model `m` on the standard window: `[1m]` removed.
pub fn standard_model(m: &str) -> String {
    m.replace("[1m]", "").trim().to_owned()
}

/// Flags of the old command line the fresh session keeps, and whether each
/// takes a value.
const KEPT: &[(&str, bool)] = &[
    ("--permission-mode", true),
    ("--dangerously-skip-permissions", false),
    ("--allow-dangerously-skip-permissions", false),
    ("--model", true),
    ("--add-dir", true),
    ("--settings", true),
    ("--mcp-config", true),
    ("--name", true),
    ("-n", true),
];

/// The fresh session's command line, from the old one's `old`: the same
/// program and the flags in [`KEPT`] (the model without `[1m]`, or `model`
/// when given), `--name name` when the old line had none, then
/// `--session-id new_sid` and `prompt`. A resume, a continue, a print and
/// the old prompt are dropped.
pub fn restart_argv(
    old: &[String],
    model: Option<&str>,
    name: Option<&str>,
    new_sid: &str,
    prompt: &str,
) -> Vec<String> {
    let mut out = vec![old.first().cloned().unwrap_or_else(|| "claude".into())];
    let mut named = false;
    let mut modeled = false;
    let mut i = 1;
    while i < old.len() {
        let a = old[i].as_str();
        let (flag, inline) = match a.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f, Some(v.to_owned())),
            _ => (a, None),
        };
        let Some(&(_, takes)) = KEPT.iter().find(|(f, _)| *f == flag) else {
            i += 1;
            continue;
        };
        let value = if !takes {
            None
        } else if inline.is_some() {
            inline
        } else {
            i += 1;
            old.get(i).cloned()
        };
        i += 1;
        let flag = if flag == "-n" { "--name" } else { flag };
        match (flag, value) {
            ("--model", Some(v)) => {
                modeled = true;
                out.push("--model".into());
                out.push(model.map_or_else(|| standard_model(&v), str::to_owned));
            }
            (f, Some(v)) => {
                named |= f == "--name";
                out.push(f.into());
                out.push(v);
            }
            (f, None) => out.push(f.into()),
        }
    }
    if let (Some(m), false) = (model, modeled) {
        out.push("--model".into());
        out.push(m.into());
    }
    if let (Some(n), false) = (name, named) {
        out.push("--name".into());
        out.push(n.into());
    }
    out.push("--session-id".into());
    out.push(new_sid.into());
    out.push(prompt.into());
    out
}

/// What the handoff reaches outside itself; tests use fakes.
#[allow(missing_debug_implementations)]
pub struct Seat<'a> {
    /// The session's pane.
    pub panes: &'a dyn Panes,
    /// The pane id.
    pub pane: String,
    /// The session is in a turn or a tool call.
    pub busy: &'a dyn Fn() -> bool,
    /// The tail of its transcript.
    pub tail: &'a dyn Fn() -> String,
    /// Start the launcher script at this path in the pane, replacing what
    /// runs there.
    pub respawn: &'a dyn Fn(&Path) -> Result<(), String>,
    /// Wait this long.
    pub sleep: &'a dyn Fn(Duration),
}

/// One handoff.
#[derive(Debug, Clone)]
pub struct Plan {
    /// The resume note.
    pub note: PathBuf,
    /// The launcher script for the fresh session, and where to write it.
    /// `None` writes the note and restarts nothing.
    pub launcher: Option<(PathBuf, String)>,
    /// How long to wait for the session to become idle, and for each ask.
    pub timeout: Duration,
    /// Time between looks.
    pub step: Duration,
}

/// Who wrote the note.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// The session wrote the file.
    Session,
    /// The session replied with it and the handoff wrote the file.
    Reply,
}

/// Why a handoff stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stop {
    /// The session stayed busy for the whole timeout. Exit 3.
    Busy,
    /// Neither ask produced a note. Nothing was restarted. Exit 1.
    NoNote,
    /// Something failed. Exit 1.
    Failed(String),
}

/// Wait until `done` holds, looking every `step`, for at most `limit`.
fn wait_for(s: &Seat, limit: Duration, step: Duration, mut done: impl FnMut() -> bool) -> bool {
    let mut waited = Duration::ZERO;
    loop {
        if done() {
            return true;
        }
        if waited >= limit {
            return false;
        }
        (s.sleep)(step);
        waited += step;
    }
}

/// Send `text` and Enter, then wait for the turn it starts to end: busy
/// seen and then idle, or `stop()` true, or the timeout.
fn ask(s: &Seat, p: &Plan, text: &str, stop: &dyn Fn() -> bool) -> Result<(), Stop> {
    send_checked(s.panes, &s.pane, &[Key::Text(text.into()), Key::Enter]).map_err(Stop::Failed)?;
    let mut seen_busy = false;
    wait_for(s, p.timeout, p.step, || {
        let busy = (s.busy)();
        seen_busy |= busy;
        stop() || (seen_busy && !busy)
    });
    Ok(())
}

/// Run one handoff: the note, then the restart.
pub fn run(s: &Seat, p: &Plan) -> Result<Source, Stop> {
    if !wait_for(s, p.timeout, p.step, || !(s.busy)()) {
        return Err(Stop::Busy);
    }
    let dir = p.note.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir).map_err(|e| Stop::Failed(format!("{}: {e}", dir.display())))?;
    // A note from an earlier handoff of the same session is kept aside, so
    // only a note written now counts.
    if p.note.exists() {
        let _ = std::fs::rename(&p.note, p.note.with_extension("md.prev"));
    }
    let written = || p.note.metadata().is_ok_and(|m| m.len() > 0);
    ask(s, p, &ask_write(&p.note), &|| written() && !(s.busy)())?;
    let source = if written() {
        Source::Session
    } else {
        ask(s, p, &ask_reply(), &|| {
            reply_with_note(&(s.tail)()).is_some() && !(s.busy)()
        })?;
        let note = reply_with_note(&(s.tail)())
            .and_then(|r| note_in(&r))
            .ok_or(Stop::NoNote)?;
        crate::hook::state::write_private(&p.note, note.as_bytes())
            .map_err(|e| Stop::Failed(format!("{}: {e}", p.note.display())))?;
        Source::Reply
    };
    if let Some((path, script)) = &p.launcher {
        crate::hook::state::write_private(path, script.as_bytes())
            .map_err(|e| Stop::Failed(format!("{}: {e}", path.display())))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700));
        }
        (s.respawn)(path).map_err(Stop::Failed)?;
    }
    Ok(source)
}

/// A new random session id (a version 4 UUID), from the kernel or
/// `uuidgen`.
pub fn new_session_id() -> Option<String> {
    let id = std::fs::read_to_string("/proc/sys/kernel/random/uuid")
        .ok()
        .or_else(|| {
            std::process::Command::new("uuidgen")
                .output()
                .ok()
                .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        })?
        .trim()
        .to_lowercase();
    (id.len() == 36).then_some(id)
}

/// `foremain sessions handoff`.
pub fn command() -> clap::Command {
    use clap::{Arg, ArgAction, Command};
    Command::new("handoff")
        .about("Ask a live session in a tmux pane for a resume note, then restart the pane fresh on the standard window with only that note (design 25.1)")
        .arg(Arg::new("ref").value_name("REF").required(true).help("A session id or prefix, a tab name, or track:<name>"))
        .arg(Arg::new("timeout").long("timeout").value_name("DURATION").default_value("10m").help("How long to wait for the session to be idle, and for each ask; a session busy for all of it exits 3"))
        .arg(Arg::new("model").long("model").value_name("MODEL").help("The fresh session's model [default: the old one without [1m]]"))
        .arg(Arg::new("no-restart").long("no-restart").action(ArgAction::SetTrue).help("Write the note and restart nothing"))
        .arg(Arg::new("dry-run").long("dry-run").action(ArgAction::SetTrue).help("Print the note path, the asks and the launcher, and send nothing"))
}

fn fail(msg: &str) -> std::process::ExitCode {
    eprintln!("foremain sessions handoff: {msg}");
    std::process::ExitCode::from(1)
}

fn run_out(prog: &str, args: &[&str]) -> Option<String> {
    match foremain_git::run(prog, args, None, Duration::from_secs(10)) {
        foremain_git::Outcome::Success(o) => Some(o.stdout),
        _ => None,
    }
}

/// The command line of process `pid`.
fn argv_of(pid: i64) -> Vec<String> {
    if let Ok(b) = std::fs::read(format!("/proc/{pid}/cmdline")) {
        let v: Vec<String> = b
            .split(|c| *c == 0)
            .filter(|a| !a.is_empty())
            .map(|a| String::from_utf8_lossy(a).into_owned())
            .collect();
        if !v.is_empty() {
            return v;
        }
    }
    run_out("ps", &["-o", "command=", "-p", &pid.to_string()]).map_or_else(Vec::new, |l| {
        l.split_whitespace().map(str::to_owned).collect()
    })
}

/// A live session found for a handoff.
struct Found {
    sid: String,
    pid: i64,
    pane: String,
    cwd: String,
    name: Option<String>,
    transcript: Option<PathBuf>,
}

/// The live Claude Code session `reference` names, and its tmux pane.
/// A name in the harness registry (`claude --name`) or an id prefix of at
/// least 8 characters names a live session when exactly one matches;
/// otherwise the reference resolves as `sessions resolve` does.
fn locate(ctx: &super::ctx::Ctx, reference: &str) -> Result<Found, String> {
    use super::limits::Tmux;
    let mut live_all = super::collect::claude_live(ctx);
    let matched: Vec<&String> = live_all
        .values()
        .filter(|l| {
            l.name.as_deref() == Some(reference)
                || (reference.len() >= 8 && l.session_id.starts_with(reference))
        })
        .map(|l| &l.session_id)
        .collect();
    let (sid, worktree) = if let [one] = matched.as_slice() {
        ((*one).clone(), None)
    } else {
        let all = super::refs::local(ctx);
        let e = super::refs::resolve(&all, reference)?;
        if e.harness != "claude-code" {
            return Err(format!(
                "{}: only Claude Code sessions hand off",
                e.session_id
            ));
        }
        (e.session_id.clone(), Some(e.worktree.clone()))
    };
    let live = live_all
        .remove(&sid)
        .ok_or_else(|| format!("{sid}: not running on this computer"))?;
    let pid = live
        .pid
        .ok_or_else(|| format!("{sid}: no process id in the harness registry"))?;
    let tty = run_out("ps", &["-o", "tty=", "-p", &pid.to_string()])
        .map_or_else(String::new, |t| format!("/dev/{}", t.trim()));
    let pane = Tmux
        .list()
        .into_iter()
        .find(|p| p.tty == tty)
        .map(|p| p.id)
        .ok_or_else(|| format!("{sid}: no tmux pane shows it (tty {tty})"))?;
    let cwd = if live.cwd.is_empty() {
        worktree.unwrap_or_default()
    } else {
        live.cwd.clone()
    };
    let transcript = super::collect::claude_transcripts(ctx).remove(&sid);
    Ok(Found {
        sid,
        pid,
        pane,
        cwd,
        name: live.name,
        transcript,
    })
}

/// Run `foremain sessions handoff`.
pub fn cmd(ctx: &super::ctx::Ctx, m: &clap::ArgMatches) -> std::process::ExitCode {
    use super::limits::Tmux;
    let get = |k: &str| m.get_one::<String>(k).map(String::as_str);
    let f = match locate(ctx, get("ref").unwrap_or("")) {
        Ok(f) => f,
        Err(msg) => return fail(&msg),
    };
    let Found {
        sid,
        pid,
        pane,
        cwd,
        name,
        transcript,
    } = f;
    let Some(timeout) = get("timeout")
        .and_then(foremain_core::inchworm_gate::parse_duration)
        .map(Duration::from_secs)
    else {
        return fail("--timeout: a duration such as 90s, 10m or 2h");
    };
    let Some(new_sid) = new_session_id() else {
        return fail("could not make a session id");
    };
    let note = note_path(&ctx.state, &sid);
    let config_dir = ctx.probe.config_dir(pid);
    let argv = restart_argv(
        &argv_of(pid),
        get("model"),
        name.as_deref(),
        &new_sid,
        &resume_prompt(&note),
    );
    let script = foremain_core::recover::launcher_script(&cwd, &argv, None, config_dir.as_deref());
    let launch = ctx.launch_dir().join(format!("handoff-{new_sid}.sh"));
    let restart = !m.get_flag("no-restart");
    if m.get_flag("dry-run") {
        println!(
            "session   {sid}\npane      {pane}\nnote      {}\n\nfirst ask:\n{}\n\nif no note, second ask:\n{}\n",
            note.display(),
            ask_write(&note),
            ask_reply()
        );
        if restart {
            println!(
                "then {} runs in {pane} as session {new_sid}:\n{script}",
                launch.display()
            );
        }
        return std::process::ExitCode::SUCCESS;
    }
    let t = transcript.as_deref();
    let seat = Seat {
        panes: &Tmux,
        pane: pane.clone(),
        busy: &|| busy_now(ctx, &sid, t),
        tail: &|| {
            t.and_then(|t| super::collect::read_tail(t, 512 * 1024))
                .map_or_else(String::new, |(t, _)| t)
        },
        respawn: &|path: &Path| tmux_respawn(&pane, path),
        sleep: &std::thread::sleep,
    };
    let plan = Plan {
        note: note.clone(),
        launcher: restart.then_some((launch, script)),
        timeout,
        step: Duration::from_secs(5),
    };
    match run(&seat, &plan) {
        Ok(source) => {
            let by = match source {
                Source::Session => "written by the session",
                Source::Reply => "taken from its reply",
            };
            println!("note {} ({by})", note.display());
            if restart {
                if let Err(msg) = move_ledger(ctx, &sid, &new_sid, config_dir.as_deref()) {
                    eprintln!("foremain sessions handoff: ledger: {msg}");
                }
                println!("restarted {pane} as session {new_sid}");
            }
            std::process::ExitCode::SUCCESS
        }
        Err(Stop::Busy) => {
            eprintln!(
                "foremain sessions handoff: {sid}: busy for {}; nothing sent",
                get("timeout").unwrap_or("")
            );
            std::process::ExitCode::from(3)
        }
        Err(Stop::NoNote) => fail(&format!(
            "{sid}: no resume note after both asks; nothing restarted"
        )),
        Err(Stop::Failed(msg)) => fail(&msg),
    }
}

/// The session is in a turn (the harness registry says busy) or in a tool
/// call (its transcript has a call with no result).
fn busy_now(ctx: &super::ctx::Ctx, sid: &str, transcript: Option<&Path>) -> bool {
    super::collect::claude_live(ctx)
        .get(sid)
        .is_some_and(|l| l.status.as_deref() == Some("busy"))
        || transcript
            .and_then(|t| super::budget::read("claude-code", t))
            .is_some_and(|s| super::budget::stats(&s, 0).in_tool)
}

/// Replace what runs in tmux pane `pane` with the launcher at `path`,
/// keeping the window's name.
fn tmux_respawn(pane: &str, path: &Path) -> Result<(), String> {
    let _ = run_out(
        "tmux",
        &["set-option", "-w", "-t", pane, "automatic-rename", "off"],
    );
    let p = path.display().to_string();
    run_out(
        "tmux",
        &["respawn-pane", "-k", "-t", pane, "/bin/bash", "-l", &p],
    )
    .map(|_| ())
    .ok_or_else(|| format!("tmux respawn-pane {pane} failed"))
}

/// Move the ledger entry of `old` to `new`, and close `old` as handed off,
/// so the role, brief and owner carry over and `sessions restore` does not
/// reopen the old session. No entry: nothing to move.
pub fn move_ledger(
    ctx: &super::ctx::Ctx,
    old: &str,
    new: &str,
    config_dir: Option<&str>,
) -> Result<(), String> {
    let Some(mut was) = super::ledger::load(ctx, old) else {
        return Ok(());
    };
    let now = foremain_core::session::rfc3339(ctx.now);
    let mut next = was.clone();
    new.clone_into(&mut next.session_id);
    if let Some(d) = config_dir {
        next.config_dir = Some(d.to_owned());
    }
    next.since.clone_from(&now);
    next.updated.clone_from(&now);
    super::ledger::save(ctx, &next, None)?;
    was.close(&format!("handed off to {new}"), &now);
    super::ledger::save(ctx, &was, None)?;
    Ok(())
}

/// Seconds before the keeper hands off the same session again.
pub const HAND_OFF_AGAIN_SECS: i64 = 3600;

/// The rows the keeper hands off now: Claude Code sessions on `machine`
/// past their ceiling, whose role is recorded or named (never inferred),
/// idle and in no tool call, and not handed off in the last
/// [`HAND_OFF_AGAIN_SECS`]. A worker is never past a ceiling, so never due.
pub fn due<'a>(
    rows: &'a [super::budget::Row],
    machine: &str,
    acted: &std::collections::BTreeMap<String, i64>,
    now: i64,
) -> Vec<&'a super::budget::Row> {
    rows.iter()
        .filter(|r| {
            r.over
                && r.machine == machine
                && r.harness == "claude-code"
                && r.role_from != "inferred"
                && r.state == "idle"
                && !r.in_tool
                && acted
                    .get(&r.session_id)
                    .is_none_or(|t| now - t >= HAND_OFF_AGAIN_SECS)
        })
        .collect()
}

/// The keeper's context pass, every 5 minutes with `context.keeper:
/// handoff`: start `foremain sessions handoff` for each session [`due`],
/// each in its own process so the keeper does not wait on it. Each run's
/// output replaces `<keeper dir>/handoff-<session id>.log`.
pub fn keeper_pass(
    ctx: &super::ctx::Ctx,
    last: &mut Option<std::time::Instant>,
) -> Option<Vec<String>> {
    if last.is_some_and(|t| t.elapsed() < Duration::from_secs(300)) {
        return None;
    }
    *last = Some(std::time::Instant::now());
    let ceilings = super::budget::Ceilings::read(&super::budget::config_dir(ctx));
    if !ceilings.keeper_hands_off {
        return None;
    }
    let memo_path = ctx.keeper_dir().join("handoff.json");
    let mut acted: std::collections::BTreeMap<String, i64> = std::fs::read(&memo_path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    acted.retain(|_, t| ctx.now - *t < HAND_OFF_AGAIN_SECS);
    let rows = super::budget::list(ctx);
    let exe = std::env::current_exe().ok()?;
    let mut lines = Vec::new();
    for r in due(&rows, &ctx.machine, &acted, ctx.now) {
        acted.insert(r.session_id.clone(), ctx.now);
        let log = ctx
            .keeper_dir()
            .join(format!("handoff-{}.log", r.session_id));
        let started = std::fs::create_dir_all(ctx.keeper_dir())
            .and_then(|()| std::fs::File::create(&log))
            .and_then(|out| {
                let err = out.try_clone()?;
                std::process::Command::new(&exe)
                    .args(["sessions", "handoff", &r.session_id])
                    .stdin(std::process::Stdio::null())
                    .stdout(out)
                    .stderr(err)
                    .spawn()
            });
        let context = r.context.unwrap_or(0) / 1000;
        match started {
            Ok(mut child) => {
                std::thread::spawn(move || child.wait());
                lines.push(format!(
                    "handoff started: {} {} ({context}k past {}k, {}); {}",
                    r.label,
                    r.session_id,
                    r.ceiling / 1000,
                    r.role,
                    log.display()
                ));
            }
            Err(e) => lines.push(format!("handoff of {}: {e}", r.session_id)),
        }
    }
    if let Ok(b) = serde_json::to_vec(&acted) {
        let _ = crate::hook::state::write_private(&memo_path, &b);
    }
    Some(lines)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sessions::limits::Pane;
    use std::cell::{Cell, RefCell};

    #[derive(Default)]
    struct FakePane {
        sent: RefCell<Vec<Key>>,
    }
    impl Panes for FakePane {
        fn list(&self) -> Vec<Pane> {
            vec![]
        }
        fn text(&self, _: &str) -> String {
            String::new()
        }
        fn foreground(&self, _: &str) -> Option<String> {
            Some("claude".into())
        }
        fn send(&self, _: &str, k: &Key) -> Result<(), String> {
            self.sent.borrow_mut().push(k.clone());
            Ok(())
        }
    }

    fn texts(p: &FakePane) -> Vec<String> {
        p.sent
            .borrow()
            .iter()
            .filter_map(|k| match k {
                Key::Text(t) => Some(t.clone()),
                _ => None,
            })
            .collect()
    }

    fn assistant(text: &str) -> String {
        serde_json::json!({"type":"assistant","message":{"content":[{"type":"text","text":text}]}})
            .to_string()
    }

    fn plan(dir: &Path, restart: bool) -> Plan {
        Plan {
            note: note_path(dir, "abc"),
            launcher: restart.then(|| (dir.join("launch/abc.sh"), "#!/bin/bash\n".into())),
            timeout: Duration::from_secs(60),
            step: Duration::from_secs(5),
        }
    }

    #[test]
    fn note_in_takes_the_text_between_the_last_markers() {
        let r = "intro\nBEGIN HANDOFF NOTE\nold\nEND HANDOFF NOTE\nBEGIN HANDOFF NOTE\n# Note\n\nnext: x\nEND HANDOFF NOTE\nbye";
        assert_eq!(note_in(r).as_deref(), Some("# Note\n\nnext: x\n"));
        assert_eq!(note_in("BEGIN HANDOFF NOTE\nno end"), None);
        assert_eq!(note_in("BEGIN HANDOFF NOTE\n  \nEND HANDOFF NOTE"), None);
        assert_eq!(note_in("nothing"), None);
    }

    #[test]
    fn reply_with_note_reads_the_last_assistant_text_holding_the_marker() {
        let tail = [
            assistant("BEGIN HANDOFF NOTE\nold\nEND HANDOFF NOTE"),
            r#"{"type":"user","message":{"content":"BEGIN HANDOFF NOTE"}}"#.into(),
            assistant("BEGIN HANDOFF NOTE\nnew\nEND HANDOFF NOTE"),
            assistant("done"),
            "not json".into(),
        ]
        .join("\n");
        let r = reply_with_note(&tail).unwrap();
        assert_eq!(note_in(&r).as_deref(), Some("new\n"));
        assert_eq!(reply_with_note(&assistant("no marker")), None);
    }

    #[test]
    fn restart_keeps_mode_name_and_account_flags_and_leaves_the_large_window() {
        let old: Vec<String> = [
            "/opt/claude/bin/claude",
            "--resume",
            "old-id",
            "--permission-mode",
            "bypassPermissions",
            "--model=claude-opus-5-5[1m]",
            "-n",
            "lead",
            "--continue",
            "the old prompt",
        ]
        .map(String::from)
        .to_vec();
        let a = restart_argv(&old, None, Some("ignored"), "new-id", "Resume.");
        assert_eq!(
            a,
            [
                "/opt/claude/bin/claude",
                "--permission-mode",
                "bypassPermissions",
                "--model",
                "claude-opus-5-5",
                "--name",
                "lead",
                "--session-id",
                "new-id",
                "Resume."
            ]
        );
    }

    #[test]
    fn restart_adds_the_registry_name_and_a_given_model() {
        let old = vec![
            "claude".to_string(),
            "--dangerously-skip-permissions".into(),
        ];
        let a = restart_argv(&old, Some("claude-sonnet-5-5"), Some("relay"), "n", "p");
        assert_eq!(
            a,
            [
                "claude",
                "--dangerously-skip-permissions",
                "--model",
                "claude-sonnet-5-5",
                "--name",
                "relay",
                "--session-id",
                "n",
                "p"
            ]
        );
    }

    #[test]
    fn a_written_note_restarts_without_the_second_ask() {
        let d = tempfile::tempdir().unwrap();
        let p = plan(d.path(), true);
        let pane = FakePane::default();
        let looks = Cell::new(0);
        let note = p.note.clone();
        let busy = || {
            looks.set(looks.get() + 1);
            // Busy for two looks after the ask, writing the note on the second.
            if looks.get() == 3 {
                std::fs::write(&note, "# note\n").unwrap();
            }
            matches!(looks.get(), 2 | 3)
        };
        let respawned = RefCell::new(None);
        let s = Seat {
            panes: &pane,
            pane: "%1".into(),
            busy: &busy,
            tail: &String::new,
            respawn: &|path: &Path| {
                *respawned.borrow_mut() = Some(path.to_owned());
                Ok(())
            },
            sleep: &|_| {},
        };
        assert_eq!(run(&s, &p), Ok(Source::Session));
        assert_eq!(texts(&pane), [ask_write(&p.note)]);
        assert_eq!(
            respawned.borrow().as_deref(),
            Some(d.path().join("launch/abc.sh").as_path())
        );
        assert!(d.path().join("launch/abc.sh").exists());
    }

    #[test]
    fn no_file_falls_back_to_the_reply_and_writes_it() {
        let d = tempfile::tempdir().unwrap();
        let p = plan(d.path(), false);
        std::fs::create_dir_all(p.note.parent().unwrap()).unwrap();
        std::fs::write(&p.note, "stale\n").unwrap();
        let pane = FakePane::default();
        let asks = || texts(&pane).len();
        let busy = || false;
        let tail = || {
            if asks() >= 2 {
                assistant("Here it is.\nBEGIN HANDOFF NOTE\n# Fresh\nEND HANDOFF NOTE")
            } else {
                String::new()
            }
        };
        let s = Seat {
            panes: &pane,
            pane: "%1".into(),
            busy: &busy,
            tail: &tail,
            respawn: &|_: &Path| panic!("no restart without a launcher"),
            sleep: &|_| {},
        };
        assert_eq!(run(&s, &p), Ok(Source::Reply));
        assert_eq!(texts(&pane), [ask_write(&p.note), ask_reply()]);
        assert_eq!(std::fs::read_to_string(&p.note).unwrap(), "# Fresh\n");
        assert_eq!(
            std::fs::read_to_string(p.note.with_extension("md.prev")).unwrap(),
            "stale\n"
        );
    }

    #[test]
    fn no_note_at_all_restarts_nothing() {
        let d = tempfile::tempdir().unwrap();
        let p = plan(d.path(), true);
        let pane = FakePane::default();
        let s = Seat {
            panes: &pane,
            pane: "%1".into(),
            busy: &|| false,
            tail: &|| assistant("I cannot."),
            respawn: &|_: &Path| panic!("restarted without a note"),
            sleep: &|_| {},
        };
        assert_eq!(run(&s, &p), Err(Stop::NoNote));
        assert!(!d.path().join("launch/abc.sh").exists());
    }

    #[test]
    fn a_busy_session_is_left_alone() {
        let d = tempfile::tempdir().unwrap();
        let p = plan(d.path(), true);
        let pane = FakePane::default();
        let s = Seat {
            panes: &pane,
            pane: "%1".into(),
            busy: &|| true,
            tail: &String::new,
            respawn: &|_: &Path| panic!("restarted a busy session"),
            sleep: &|_| {},
        };
        assert_eq!(run(&s, &p), Err(Stop::Busy));
        assert!(pane.sent.borrow().is_empty());
    }

    #[test]
    fn standard_model_drops_the_large_window() {
        assert_eq!(standard_model("claude-opus-5-5[1m]"), "claude-opus-5-5");
        assert_eq!(standard_model("opus"), "opus");
    }

    fn row(
        sid: &str,
        over: bool,
        from: &'static str,
        state: &str,
        in_tool: bool,
    ) -> super::super::budget::Row {
        super::super::budget::Row {
            machine: "m".into(),
            harness: "claude-code".into(),
            session_id: sid.into(),
            label: sid.into(),
            state: state.into(),
            role: "lead".into(),
            role_from: from,
            context: Some(200_000),
            ceiling: 150_000,
            over,
            turns_last_hour: 10,
            routine_last_hour: 9,
            in_tool,
        }
    }

    #[test]
    fn the_keeper_hands_off_only_idle_named_or_recorded_sessions_past_their_ceiling() {
        let mut other_machine = row("elsewhere", true, "name", "idle", false);
        other_machine.machine = "n".into();
        let mut codex = row("codex", true, "name", "idle", false);
        codex.harness = "codex".into();
        let rows = vec![
            row("named", true, "name", "idle", false),
            row("recorded", true, "ledger", "idle", false),
            row("under", false, "name", "idle", false),
            row("inferred", true, "inferred", "idle", false),
            row("busy", true, "name", "busy", false),
            row("in-tool", true, "name", "idle", true),
            row("recent", true, "name", "idle", false),
            row("long-ago", true, "ledger", "idle", false),
            other_machine,
            codex,
        ];
        let acted = [
            ("recent".to_string(), 1_000 - 60),
            ("long-ago".to_string(), 1_000 - HAND_OFF_AGAIN_SECS),
        ]
        .into_iter()
        .collect();
        let got: Vec<&str> = due(&rows, "m", &acted, 1_000)
            .iter()
            .map(|r| r.session_id.as_str())
            .collect();
        assert_eq!(got, ["named", "recorded", "long-ago"]);
    }

    #[test]
    fn the_keeper_hands_off_only_when_the_config_says_so() {
        use super::super::budget::Ceilings;
        assert!(!Ceilings::parse("").keeper_hands_off);
        assert!(!Ceilings::parse("context:\n  keeper: off\n").keeper_hands_off);
        let c = Ceilings::parse("context:\n  ceiling: 120000\n  keeper: handoff\n");
        assert!(c.keeper_hands_off);
        assert_eq!(c.of("lead"), 120_000);
    }
}
