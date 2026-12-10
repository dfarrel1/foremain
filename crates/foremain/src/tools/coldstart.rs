//! `foremain coldstart leave|check|show|clear`: this computer's start-up list
//! for one repository, kept only in foremAIn's state directory.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use clap::{Arg, ArgAction, ArgMatches, Command};
use foremain_core::coldstart as core;
use serde_json::json;

use super::common::{Repo, ensure_private_dir, now_secs, refuse_to, state_dir, write_private};

/// Largest marker accepted on standard input.
const MAX_MARKER_BYTES: u64 = 64 * 1024;

fn repo_arg() -> Arg {
    Arg::new("repo")
        .long("repo")
        .value_name("DIR")
        .help("The repository [default: the one containing the current directory]")
}

/// The verbs.
pub fn command(verb: &str) -> Command {
    match verb {
        "leave" => Command::new("leave").about("Write the marker from standard input (needs a '## Then' section)").arg(repo_arg()),
        "check" => Command::new("check")
            .about("Fire the marker once: start its ## Run lines in the background and print its ## Then text")
            .arg(repo_arg())
            .arg(crate::output::json_flag().help("Print the result as JSON"))
            .arg(Arg::new("hook").long("hook").value_name("HARNESS").value_parser(["claude-code"]).help("Print the result in a harness's session-start hook format")),
        "show" => Command::new("show")
            .about("Print the marker, or say there is none")
            .arg(repo_arg())
            .arg(Arg::new("path").long("path").action(ArgAction::SetTrue).help("Print only where the marker lives")),
        _ => Command::new("clear").about("Move the marker aside so it does not fire (kept with the consumed markers)").arg(repo_arg()),
    }
}

struct Paths {
    repo: PathBuf,
    marker: PathBuf,
    consumed: PathBuf,
}

/// The main worktree of the repository at `dir`, or `dir` itself outside git.
fn main_checkout(dir: &Path) -> PathBuf {
    Repo::locate(dir).map_or_else(
        |_| fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf()),
        |r| r.main,
    )
}

fn paths(m: &ArgMatches) -> Result<Paths, String> {
    let dir = m.get_one::<String>("repo").map_or_else(
        || std::env::current_dir().unwrap_or_default(),
        PathBuf::from,
    );
    paths_for(&dir)
}

fn paths_for(dir: &Path) -> Result<Paths, String> {
    let dir = dir.to_path_buf();
    let repo = Repo::locate(&dir)
        .map_or_else(|_| fs::canonicalize(&dir).unwrap_or(dir.clone()), |r| r.top);
    let key = core::marker_key(&main_checkout(&dir).display().to_string());
    let base = state_dir()?.join("coldstart");
    Ok(Paths {
        repo,
        marker: base.join(format!("{key}.md")),
        consumed: base.join(format!("{key}.consumed")),
    })
}

fn opted_out(vars: &foremain_sys::ctx::Vars) -> bool {
    ["FOREMAIN_COLDSTART"]
        .iter()
        .any(|v| vars.get(v) == Some("off"))
}

fn leave(p: &Paths, io: &mut crate::repo::Io<'_>) -> u8 {
    let mut text = String::new();
    if std::io::stdin()
        .take(MAX_MARKER_BYTES + 1)
        .read_to_string(&mut text)
        .is_err()
    {
        return refuse_to(
            io.err,
            "coldstart leave",
            "standard input is not UTF-8 text",
            "a marker is Markdown",
            "foremain coldstart leave < marker.md",
        );
    }
    if text.len() as u64 > MAX_MARKER_BYTES {
        return refuse_to(
            io.err,
            "coldstart leave",
            "the marker is over 64 KiB",
            "a marker is a short start-up list, not a log",
            "keep state in a handoff baton commit and point at it from ## Then",
        );
    }
    if let Err(e) = core::validate(&text) {
        return refuse_to(
            io.err,
            "coldstart leave",
            "marker refused",
            &e,
            "add a '## Then' section with the first steps, then re-run",
        );
    }
    match write_private(&p.marker, text.as_bytes()) {
        Ok(()) => {
            crate::say!(io.out, "cold-start marker left: {}", p.marker.display());
            0
        }
        Err(e) => refuse_to(
            io.err,
            "coldstart leave",
            &format!("could not write {}", p.marker.display()),
            &e.to_string(),
            "check that the state directory is writable (foremain doctor)",
        ),
    }
}

fn legacy_tracked(repo: &Path) -> bool {
    foremain_git::git(
        ["ls-files", "--error-unmatch", "--", core::LEGACY_IN_REPO],
        Some(repo),
        super::common::GIT_TIMEOUT,
    )
    .is_success()
}

fn spawn_run(run: &str, cwd: &Path, log: &Path) -> Result<(), String> {
    let out = fs::File::create(log).map_err(|e| e.to_string())?;
    let err = out.try_clone().map_err(|e| e.to_string())?;
    let shell = if Path::new("/bin/bash").exists() {
        "/bin/bash"
    } else {
        "/bin/sh"
    };
    let mut c = std::process::Command::new(shell);
    c.arg("-c")
        .arg(run)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(out)
        .stderr(err);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Its own process group, so a hook runner that ends the session's
        // group does not end the services the marker starts.
        c.process_group(0);
    }
    c.spawn().map(|_| ()).map_err(|e| e.to_string())
}

/// What firing the marker produced.
#[derive(Debug, Default)]
pub struct Fired {
    /// One line for the person.
    pub notice: Option<String>,
    /// The marker's instructions for the agent's context.
    pub context: Option<String>,
    /// The consumed marker and its run log.
    marker: Option<PathBuf>,
    log: Option<PathBuf>,
}

/// The waiting cold-start marker of the repo containing `dir`, when there is
/// one (for `foremain run`, which shows it before launch and runs nothing).
pub fn pending_for(dir: &Path) -> Option<PathBuf> {
    paths_for(dir)
        .ok()
        .map(|p| p.marker)
        .filter(|m| m.is_file())
}

/// Fire the marker of the repo containing `dir` once, for the session-start
/// hook (design 9, `coldstart.check`). Nothing happens when there is no
/// marker or the person opted out.
pub fn fire_for(dir: &Path, vars: &foremain_sys::ctx::Vars) -> Fired {
    paths_for(dir).map_or_else(|_| Fired::default(), |p| fire(&p, vars))
}

fn fire(p: &Paths, vars: &foremain_sys::ctx::Vars) -> Fired {
    if opted_out(vars) {
        return Fired::default();
    }
    if !p.marker.is_file() {
        if p.repo.join(core::LEGACY_IN_REPO).is_file() {
            let n = core::legacy_notice(&p.repo.display().to_string(), legacy_tracked(&p.repo));
            return Fired {
                notice: Some(n),
                ..Fired::default()
            };
        }
        return Fired::default();
    }
    if ensure_private_dir(&p.consumed).is_err() {
        return Fired::default();
    }
    let stamp = foremain_core::git_text::utc_stamp(now_secs());
    let used = p.consumed.join(format!("{stamp}.md"));
    // Flushed before anything runs: a second session that lost the race does
    // nothing.
    if fs::rename(&p.marker, &used).is_err() {
        return Fired::default();
    }
    let text = fs::read_to_string(&used).unwrap_or_default();
    let run = core::run_lines(&text);
    let log = (!run.trim().is_empty()).then(|| p.consumed.join(format!("{stamp}.log")));
    let mut run_error = None;
    if let Some(l) = &log
        && let Err(e) = spawn_run(&run, &p.repo, l)
    {
        run_error = Some(e);
    }
    let mut ctx = core::context(
        &p.repo.display().to_string(),
        &used.display().to_string(),
        log.as_ref().map(|l| l.display().to_string()).as_deref(),
        &core::section(&text, "Then"),
    );
    if let Some(e) = &run_error {
        ctx.push_str(&format!(
            "\nThe ## Run lines could not be started ({e}); start them by hand."
        ));
    }
    Fired {
        notice: Some(format!("cold start: resuming from {}", used.display())),
        context: Some(ctx),
        marker: Some(used),
        log,
    }
}

fn check(
    p: &Paths,
    m: &ArgMatches,
    vars: &foremain_sys::ctx::Vars,
    io: &mut crate::repo::Io<'_>,
) -> u8 {
    let hook = m.get_one::<String>("hook").is_some();
    let json_out = m.get_flag("json");
    let f = fire(p, vars);
    match (&f.context, &f.notice) {
        (None, None) => {}
        (None, Some(n)) => {
            if hook {
                crate::say!(io.out, "{}", json!({ "systemMessage": n }));
            } else if json_out {
                crate::say!(io.out, "{}", json!({ "fired": false, "notice": n }));
            } else {
                crate::say!(io.out, "{n}");
            }
        }
        (Some(ctx), notice) => {
            if hook {
                let doc = json!({
                    "systemMessage": notice,
                    "hookSpecificOutput": { "hookEventName": "SessionStart", "additionalContext": ctx },
                });
                crate::say!(io.out, "{doc}");
            } else if json_out {
                crate::say!(
                    io.out,
                    "{}",
                    json!({ "fired": true, "marker": f.marker, "log": f.log, "context": ctx })
                );
            } else {
                crate::say!(io.out, "{ctx}");
            }
        }
    }
    0
}

fn show(p: &Paths, m: &ArgMatches, io: &mut crate::repo::Io<'_>) -> u8 {
    if m.get_flag("path") {
        crate::say!(io.out, "{}", p.marker.display());
        return 0;
    }
    match fs::read_to_string(&p.marker) {
        Ok(t) => {
            let _ = write!(io.out, "{t}");
        }
        Err(_) => crate::say!(
            io.out,
            "no cold-start marker for {} (it would be at {})",
            p.repo.display(),
            p.marker.display()
        ),
    }
    0
}

fn clear(p: &Paths, io: &mut crate::repo::Io<'_>) -> u8 {
    if !p.marker.is_file() {
        crate::say!(
            io.out,
            "no cold-start marker for {}; nothing to clear",
            p.repo.display()
        );
        return 0;
    }
    let dest = p.consumed.join(format!(
        "{}.cleared.md",
        foremain_core::git_text::utc_stamp(now_secs())
    ));
    match ensure_private_dir(&p.consumed).and_then(|()| fs::rename(&p.marker, &dest)) {
        Ok(()) => {
            crate::say!(
                io.out,
                "cold-start marker cleared; kept at {}",
                dest.display()
            );
            0
        }
        Err(e) => refuse_to(
            io.err,
            "coldstart clear",
            "could not move the marker aside",
            &e.to_string(),
            "check that the state directory is writable (foremain doctor)",
        ),
    }
}

/// Run one verb.
pub fn run(verb: &str, m: &ArgMatches, ctx: &crate::repo::Ctx, io: &mut crate::repo::Io<'_>) -> u8 {
    let p = match paths(m) {
        Ok(p) => p,
        Err(e) => {
            return refuse_to(
                io.err,
                &format!("coldstart {verb}"),
                "no state directory",
                &e,
                "set HOME or XDG_STATE_HOME to an absolute path",
            );
        }
    };
    match verb {
        "leave" => leave(&p, io),
        "check" => check(&p, m, &ctx.vars, io),
        "show" => show(&p, m, io),
        _ => clear(&p, io),
    }
}
