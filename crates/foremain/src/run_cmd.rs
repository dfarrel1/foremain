//! `foremain run <harness> -- <args>` (design 4.4): start any agent with
//! session registration, a pending cold start shown before launch, and the
//! repo's `check:` after it exits.
//!
//! The wrapper registers the session in the registry (design 4.1), so a
//! harness without hooks still appears in `foremain top`; sets
//! `FOREMAIN_HARNESS` and `FOREMAIN_SESSION_ID` (and today's
//! `AGENT_PROVIDER` and `AGENT_SESSION_ID`, read by the bus) in the agent's
//! environment; and exits with the agent's exit code. A red check prints one
//! line and does not change the exit code. It sees no mid-session events.

use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use clap::{Arg, ArgMatches, Command};
use foremain_core::event::EventKind;

use crate::hook::{facts, state};

/// The program `run` starts for `harness`: a built adapter's, or a planned
/// harness's (design 17).
fn program_for(harness: &str) -> Option<&'static str> {
    foremain_adapters::Harness::parse(harness)
        .map(foremain_adapters::Harness::program)
        .or_else(|| {
            foremain_adapters::PLANNED
                .iter()
                .find(|(h, _)| *h == harness)
                .map(|(_, p)| *p)
        })
}

/// Every harness name `run` knows, built adapters first.
fn known_harnesses() -> Vec<&'static str> {
    foremain_adapters::Harness::ALL
        .map(foremain_adapters::Harness::name)
        .into_iter()
        .chain(foremain_adapters::PLANNED.iter().map(|(h, _)| *h))
        .collect()
}

/// The `run` command.
pub fn command() -> Command {
    Command::new("run")
        .about("Start any agent with session registration, cold start and a post-exit check")
        .arg(
            Arg::new("harness")
                .required(true)
                .value_name("HARNESS")
                .help("claude-code, codex, gemini, antigravity, cursor, opencode, pi, hermes or aider"),
        )
        .arg(
            Arg::new("program")
                .long("program")
                .value_name("PATH")
                .help("Run this program instead of the harness's usual one"),
        )
        .arg(
            Arg::new("args")
                .num_args(0..)
                .last(true)
                .allow_hyphen_values(true)
                .value_name("ARGS")
                .help("Arguments for the agent, after --"),
        )
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0))
}

fn state_dir() -> Option<PathBuf> {
    state::state_dir().ok()
}

/// The session id: `FOREMAIN_SESSION_ID` when set; for Hermes, the
/// profile's id, which its hooks and MCP server use too (one Hermes profile
/// shares one gateway environment, so the profile is the session); else a
/// new one.
fn session_id(harness: &str) -> String {
    let hermes = || {
        (harness == foremain_adapters::hermes::HARNESS)
            .then(|| {
                foremain_adapters::hermes::profile_dir(
                    std::env::var("HERMES_HOME").ok().as_deref(),
                    std::env::var("HOME").ok().as_deref(),
                )
            })
            .flatten()
            .map(|d| foremain_adapters::hermes::profile_session_id(&d))
    };
    std::env::var("FOREMAIN_SESSION_ID")
        .ok()
        .filter(|s| foremain_core::session::file_name("x", s).is_some())
        .or_else(hermes)
        .unwrap_or_else(|| {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.subsec_nanos());
            format!("run-{}-{}-{nanos:08x}", std::process::id(), now())
        })
}

fn red(s: &str) -> String {
    if std::io::stderr().is_terminal() {
        format!("\x1b[31m{s}\x1b[0m")
    } else {
        s.to_owned()
    }
}

/// Run the repo's check after the agent exits; `None` when there is none.
fn post_check(dir: &Path, check: &str, timeout: Duration) -> Option<Result<(), String>> {
    if check.trim().is_empty() {
        return None;
    }
    match foremain_git::run_attached("/bin/sh", ["-c", check], Some(dir), timeout) {
        foremain_git::Outcome::Success(_) => Some(Ok(())),
        foremain_git::Outcome::Failed(o) => Some(Err(format!(
            "exit {}",
            o.code
                .map_or_else(|| "by signal".to_owned(), |c| c.to_string())
        ))),
        foremain_git::Outcome::TimedOut(d) => {
            Some(Err(format!("timed out after {}s", d.as_secs())))
        }
        other => Some(Err(format!("{other:?}"))),
    }
}

/// Who the session belongs to, as the hook records it at session start.
fn identity(cwd: &Path) -> foremain_core::team::Attribution {
    let vars: Vec<(String, String)> = std::env::vars().collect();
    let env =
        foremain_bus::env::Env::from_pairs(vars.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    let owner = foremain_bus::identity::owner(&env, cwd);
    let party =
        foremain_bus::location::load_config(&env).map_or_else(|_| String::new(), |c| c.party);
    foremain_core::team::Attribution::new(&owner, &party)
}

/// Keep this process alive through SIGINT and SIGQUIT. A caught signal's
/// handler is reset to the default at `exec`, so the agent still gets them.
fn survive_terminal_signals() {
    #[cfg(unix)]
    {
        use std::sync::Arc;
        use std::sync::atomic::AtomicBool;
        for sig in [signal_hook::consts::SIGINT, signal_hook::consts::SIGQUIT] {
            if let Err(e) = signal_hook::flag::register(sig, Arc::new(AtomicBool::new(false))) {
                eprintln!("foremain run: could not set a handler for signal {sig}: {e}");
            }
        }
    }
}

/// The agent's exit code, or 128 plus the signal that ended it.
fn exit_code(s: std::process::ExitStatus) -> u8 {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(sig) = s.signal() {
            return u8::try_from(128 + sig).unwrap_or(255);
        }
    }
    s.code().map_or(1, |c| u8::try_from(c).unwrap_or(1))
}

/// Run `foremain run`.
pub fn run(m: &ArgMatches) -> ExitCode {
    let harness = m.get_one::<String>("harness").map_or("", String::as_str);
    let program = match (m.get_one::<String>("program"), program_for(harness)) {
        (Some(p), _) => p.clone(),
        (None, Some(p)) => p.to_owned(),
        (None, None) => {
            eprintln!(
                "foremain run: unknown harness '{harness}'\nwhy: known harnesses are {}\nfix: foremain run <harness> -- <args>, or name the program with --program <path>",
                known_harnesses().join(", ")
            );
            return ExitCode::from(2);
        }
    };
    if foremain_core::session::file_name(harness, "x").is_none() {
        eprintln!(
            "foremain run: harness name '{harness}' has characters other than letters, digits, '.', '_' and '-'\nfix: use a plain name"
        );
        return ExitCode::from(2);
    }
    let args: Vec<String> = m
        .get_many::<String>("args")
        .map_or_else(Vec::new, |v| v.cloned().collect());
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let tree = facts::tree_of(&cwd);
    let keys = tree
        .as_ref()
        .and_then(|t| facts::find_marker(&[&t.toplevel, &t.main]).map(|(_, _, k)| k));
    let id = session_id(harness);
    let beat = |kind: EventKind| {
        let Some(dir) = state_dir() else { return };
        let track = tree
            .as_ref()
            .and_then(|t| facts::branch(&t.toplevel))
            .and_then(|b| foremain_core::handlers::track_of_branch(&b).map(str::to_owned));
        let _ = state::heartbeat(
            &dir,
            harness,
            &id,
            kind,
            now(),
            tree.as_ref().map(|t| t.main.display().to_string()),
            tree.as_ref().map(|t| t.toplevel.display().to_string()),
            track,
            (kind == EventKind::SessionStart).then(|| identity(&cwd)),
        );
    };
    beat(EventKind::SessionStart);
    eprintln!("foremain run: session {harness}-{id}");
    if let Some(p) = crate::tools::coldstart::pending_for(&cwd) {
        eprintln!(
            "foremain run: a cold-start marker is waiting: {}\n  it runs at this session's start where the harness has a session-start hook; otherwise: foremain coldstart check",
            p.display()
        );
    }
    // Ctrl-C and Ctrl-\ go to the whole foreground process group. The agent
    // decides what they mean (most interrupt a turn); foremAIn outlives them
    // so it can close the session and run the check after the agent exits.
    survive_terminal_signals();
    let status = std::process::Command::new(&program)
        .args(&args)
        .env("FOREMAIN_HARNESS", harness)
        .env("FOREMAIN_SESSION_ID", &id)
        .env("AGENT_PROVIDER", harness)
        .env("AGENT_SESSION_ID", &id)
        .status();
    beat(EventKind::SessionEnd);
    let code = match status {
        Ok(s) => exit_code(s),
        Err(e) => {
            eprintln!(
                "foremain run: could not start {program}: {e}\nwhy: {harness} runs as `{program}` on PATH\nfix: install it, or name the program with --program <path>"
            );
            return ExitCode::from(127);
        }
    };
    if let (Some(t), Some(k)) = (&tree, &keys)
        && std::env::var("FOREMAIN_RUN_CHECK").map_or(true, |v| !v.eq_ignore_ascii_case("off"))
    {
        let secs = foremain_core::track_rules::parse_duration(&k.check_timeout)
            .filter(|s| *s > 0)
            .unwrap_or(600);
        let timeout = Duration::from_secs(u64::try_from(secs).unwrap_or(600));
        match post_check(&t.toplevel, &k.check, timeout) {
            Some(Ok(())) => eprintln!("foremain run: check passed: {}", k.check),
            Some(Err(e)) => eprintln!(
                "{}",
                red(&format!(
                    "foremain run: CHECK FAILED ({e}): {}\n  the work does not pass the repo's check; run it to see why",
                    k.check
                ))
            ),
            None => {}
        }
    }
    ExitCode::from(code)
}
