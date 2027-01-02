//! `foremain track start|status|stop` (design 8.1, 10, 15.7): one worktree
//! per track, on branch `track/<name>`, with the record picked up inside it
//! and a baseline check recorded before any change.
//!
//! `start` launches the harness in the worktree only when it runs in a
//! terminal and `--no-launch` is not given; otherwise it prints the worktree
//! so the caller (a person, or an agent already running) can move there. A
//! process cannot change its parent shell's directory, so `stop` marks the
//! track paused and prints the main checkout to return to.

use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::time::Duration;

use clap::{Arg, ArgAction, ArgMatches, Command};
use foremain_core::track_rules;
use foremain_git::Outcome;
use serde_json::json;

use crate::repo::{Ctx, GIT_QUERY, Io, Repo, git_out};
use crate::say;
use crate::track_cmd;

const TOOL: &str = "foremain track";

/// `track start`.
pub fn start_command() -> Command {
    Command::new("start")
        .about("Create the track's worktree on track/<name>, pick the record up there, record a baseline check, and launch the harness")
        .arg(Arg::new("name").required(true).value_name("NAME").help("Track name"))
        .arg(
            Arg::new("harness")
                .long("harness")
                .value_name("HARNESS")
                .default_value("claude-code")
                .value_parser(foremain_adapters::startable())
                .help("The harness to launch in the worktree"),
        )
        .arg(Arg::new("no-launch").long("no-launch").action(ArgAction::SetTrue).help("Prepare the worktree and print it; do not launch"))
        .arg(Arg::new("no-check").long("no-check").action(ArgAction::SetTrue).help("Skip the baseline check"))
        .arg(Arg::new("issue").long("issue").value_name("ISSUE").help("The issue this track works on; refused when someone else holds it (foremain issue check), recorded on the track"))
        .arg(crate::output::json_flag())
}

/// `track status`.
pub fn status_command() -> Command {
    Command::new("status")
        .about("Which track worktree this directory is in, its branch and dirty state, and every track worktree")
        .arg(crate::output::json_flag())
}

/// `track stop`.
pub fn stop_command() -> Command {
    Command::new("stop")
        .about("Mark the current track paused and print the main checkout to return to (the track is not released)")
}

fn ctx_in(ctx: &Ctx, dir: &Path) -> Ctx {
    let mut c = ctx.clone();
    c.cwd = dir.to_path_buf();
    c
}

fn main_root(repo: &Repo) -> PathBuf {
    repo.main_root.clone().unwrap_or_else(|| repo.root.clone())
}

fn git_ok(dir: &Path, args: &[&str], timeout: Duration) -> Result<String, String> {
    match foremain_git::git(args, Some(dir), timeout) {
        Outcome::Success(o) => Ok(o.stdout),
        Outcome::Failed(o) => Err(o.stderr.trim().to_owned()),
        Outcome::NotFound => Err("git not found on PATH".into()),
        Outcome::TimedOut(d) => Err(format!("timed out after {}s", d.as_secs())),
        Outcome::Error(e) => Err(e.to_string()),
    }
}

/// A linked worktree and its branch, from `git worktree list --porcelain`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Wt {
    pub(crate) path: PathBuf,
    pub(crate) branch: Option<String>,
}

pub(crate) fn worktrees(dir: &Path) -> Vec<Wt> {
    let Some(out) = git_out(dir, &["worktree", "list", "--porcelain"]) else {
        return Vec::new();
    };
    let mut v = Vec::new();
    let mut cur: Option<Wt> = None;
    for line in out.lines() {
        if let Some(p) = line.strip_prefix("worktree ") {
            if let Some(w) = cur.take() {
                v.push(w);
            }
            cur = Some(Wt {
                path: PathBuf::from(p),
                branch: None,
            });
        } else if let (Some(b), Some(w)) = (line.strip_prefix("branch refs/heads/"), cur.as_mut()) {
            w.branch = Some(b.to_owned());
        }
    }
    v.extend(cur);
    v
}

/// Copy the files `.worktreeinclude` lists (literal paths, one per line)
/// from the main checkout into the new worktree.
fn copy_includes(main: &Path, wt: &Path, io: &mut Io<'_>) {
    let Ok(text) = std::fs::read_to_string(main.join(".worktreeinclude")) else {
        return;
    };
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.contains(['*', '?', '['])
            || line.starts_with('/')
            || line.split('/').any(|c| c == "..")
        {
            say!(
                io.err,
                "warning: .worktreeinclude: skipped {line:?} (only relative literal paths are copied)"
            );
            continue;
        }
        let (from, to) = (main.join(line), wt.join(line));
        if !from.is_file() || to.exists() {
            continue;
        }
        if let Some(d) = to.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        match std::fs::copy(&from, &to) {
            Ok(_) => say!(io.err, "copied {line} (.worktreeinclude)"),
            Err(e) => say!(io.err, "warning: could not copy {line}: {e}"),
        }
    }
}

/// Run the repo's `check:` in `dir` under its timeout: `pass`, `fail` or
/// `timeout`.
fn baseline(check: &str, timeout: &str, dir: &Path) -> &'static str {
    let secs = track_rules::parse_duration(timeout).unwrap_or(600).max(1);
    let t = Duration::from_secs(u64::try_from(secs).unwrap_or(600));
    match foremain_git::run("sh", ["-c", check], Some(dir), t) {
        Outcome::Success(_) => "pass",
        Outcome::TimedOut(_) => "timeout",
        _ => "fail",
    }
}

/// Create the track's worktree, or find it already there on its branch;
/// returns true when it was already there.
fn ensure_worktree(
    ctx: &Ctx,
    repo: &Repo,
    main: &Path,
    wt: &Path,
    branch: &str,
    io: &mut Io<'_>,
) -> Result<bool, String> {
    // A worktree whose directory is gone (git lists it as prunable) cannot be
    // canonicalized; it must not match a target that does not exist yet.
    let target = std::fs::canonicalize(wt).ok();
    let existing = worktrees(main)
        .into_iter()
        .find(|w| target.is_some() && std::fs::canonicalize(&w.path).ok() == target);
    let resumed = match existing {
        Some(w) if w.branch.as_deref() == Some(branch) => true,
        Some(w) => {
            return Err(format!(
                "{} is a worktree on {}, not {branch}\n  fix: pick another track name, or remove that worktree with git worktree remove",
                wt.display(),
                w.branch.as_deref().unwrap_or("a detached HEAD")
            ));
        }
        None if wt.exists() => {
            return Err(format!(
                "{} exists and is not a worktree\n  fix: move it aside, or pick another track name",
                wt.display()
            ));
        }
        None => false,
    };
    if !resumed {
        // Refused only when the worktree would be lost and its repository
        // would not: a repository under /tmp already loses everything.
        let tmpdir = ctx.var("TMPDIR");
        let os = foremain_core::continuity::Os::this();
        let cleared = |p: &Path| {
            foremain_core::continuity::reboot_cleared(
                &p.display().to_string(),
                os,
                tmpdir.as_deref(),
            )
        };
        if let (Some(why), None) = (cleared(wt), cleared(main)) {
            return Err(foremain_core::continuity::worktree_refusal(
                &wt.display().to_string(),
                &why,
            ));
        }
        let trunk = repo.config.trunk.clone();
        let has_branch = git_out(
            main,
            &[
                "rev-parse",
                "--verify",
                "-q",
                &format!("refs/heads/{branch}"),
            ],
        )
        .is_some();
        let wt_s = wt.display().to_string();
        if has_branch {
            git_ok(main, &["worktree", "add", &wt_s, branch], GIT_QUERY)?;
        } else {
            let has_origin = git_out(main, &["remote", "get-url", "origin"]).is_some();
            let fetched =
                has_origin && git_ok(main, &["fetch", "-q", "origin", &trunk], GIT_QUERY).is_ok();
            let base = if fetched {
                format!("origin/{trunk}")
            } else {
                trunk.clone()
            };
            if !has_origin {
                say!(
                    io.err,
                    "note: no remote \"origin\"; starting from the local {trunk}"
                );
            } else if !fetched {
                say!(
                    io.err,
                    "note: could not fetch origin/{trunk}; starting from the local {trunk}"
                );
            }
            git_ok(
                main,
                &["worktree", "add", "-b", branch, &wt_s, &base],
                GIT_QUERY,
            )?;
        }
        copy_includes(main, wt, io);
    }
    Ok(resumed)
}

/// Run `foremain track start`.
pub fn start(m: &ArgMatches, ctx: &Ctx, io: &mut Io<'_>) -> u8 {
    match start_inner(m, ctx, io) {
        Ok(c) => c,
        Err(e) => {
            say!(io.err, "{TOOL} start: {e}");
            1
        }
    }
}

fn start_inner(m: &ArgMatches, ctx: &Ctx, io: &mut Io<'_>) -> Result<u8, String> {
    let name = m.get_one::<String>("name").cloned().unwrap_or_default();
    track_cmd::check_name(&name)?;
    let harness = m
        .get_one::<String>("harness")
        .cloned()
        .unwrap_or_else(|| "claude-code".into());
    let repo = Repo::discover(ctx).map_err(|e| e.to_string())?;
    if repo.config.source == foremain_core::marker::Source::None {
        say!(
            io.err,
            "note: this repository is not adopted (no .foremain.yaml): the track uses the default settings and .foremain/ is not in .gitignore\n  fix: run foremain adopt in the main checkout, then commit .foremain.yaml and .gitignore"
        );
    }
    let main = main_root(&repo);
    let wt = main
        .join(repo.config.worktrees_dir.trim_end_matches('/'))
        .join(&name);
    let branch = format!("track/{name}");
    if git_ok(&main, &["check-ref-format", "--branch", &branch], GIT_QUERY).is_err() {
        return Err(format!(
            "{branch:?} is not a valid git branch name\n  fix: use a kebab-case name such as fix-login-timeout"
        ));
    }
    let issue = m
        .get_one::<String>("issue")
        .map(|i| foremain_core::issue_claim::IssueRef::parse(i))
        .transpose()?;
    if let Some(i) = &issue {
        match crate::issue_cmd::gate(ctx, i, "start a track for", io) {
            crate::issue_cmd::Gate::Go => {}
            crate::issue_cmd::Gate::Held(text) => return Err(text),
            crate::issue_cmd::Gate::Unknown(why) => say!(
                io.err,
                "note: could not ask who holds issue {i}; starting anyway\n  why: {why}"
            ),
        }
    }
    let resumed = ensure_worktree(ctx, &repo, &main, &wt, &branch, io)?;
    // The worktree is a start of work: it takes its promise of room (52.1).
    // One that cannot be written is said, and the track starts.
    let leased = ctx
        .vars
        .paths()
        .state()
        .map_err(|e| e.to_string())
        .and_then(|state| crate::tools::room::for_track(&state, &name, &wt, &branch, &ctx.vars));
    if let Err(e) = leased {
        say!(
            io.err,
            "note: the track's worktree has no lease of room: {e}"
        );
    }
    let wt_ctx = ctx_in(ctx, &wt);
    let wt_repo = Repo::discover(&wt_ctx).map_err(|e| e.to_string())?;
    let picked = track_cmd::pickup_if_absent(&name, &wt_ctx, &wt_repo, io)?;
    if let Some(i) = &issue {
        track_cmd::record_issue(&wt_repo, &name, &i.key(), io)?;
    }
    let mut base = None;
    if picked && !m.get_flag("no-check") && !repo.config.check.is_empty() {
        say!(
            io.err,
            "baseline: running {:?} in {}",
            repo.config.check,
            wt.display()
        );
        let result = baseline(&repo.config.check, &repo.config.check_timeout, &wt);
        let commit = git_out(&wt, &["rev-parse", "--short", "HEAD"]).unwrap_or_default();
        track_cmd::record_baseline(&wt_repo, &name, result, &commit, &harness, io)?;
        say!(io.err, "baseline: {result} at {commit}");
        base = Some(result);
    }
    let launch = foremain_adapters::program_for(&harness).unwrap_or("claude");
    if m.get_flag("json") {
        say!(
            io.out,
            "{}",
            json!({"track": name, "worktree": wt, "branch": branch, "resumed": resumed, "picked_up": picked, "baseline": base, "harness": harness})
        );
    } else {
        say!(io.out, "{}", wt.display());
    }
    let interactive = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    if m.get_flag("no-launch") || m.get_flag("json") || !interactive {
        say!(
            io.err,
            "worktree ready on {branch}. Work there with absolute paths and git -C {}; to start the harness there: cd {} && {launch}",
            wt.display(),
            wt.display()
        );
        return Ok(0);
    }
    let _ = io.out.flush();
    let status = std::process::Command::new(launch)
        .current_dir(&wt)
        .env("FOREMAIN_HARNESS", &harness)
        .status()
        .map_err(|e| {
            format!("could not start {launch}: {e}\n  fix: install it, or use --no-launch")
        })?;
    Ok(u8::try_from(status.code().unwrap_or(1)).unwrap_or(1))
}

/// Run `foremain track status`.
pub fn status(m: &ArgMatches, ctx: &Ctx, io: &mut Io<'_>) -> u8 {
    let repo = match Repo::discover(ctx) {
        Ok(r) => r,
        Err(e) => {
            say!(io.err, "{TOOL} status: {e}");
            return 1;
        }
    };
    let main = main_root(&repo);
    let here = std::fs::canonicalize(&repo.root).unwrap_or(repo.root.clone());
    let branch = git_out(&repo.root, &["symbolic-ref", "--short", "-q", "HEAD"]);
    let track = branch
        .as_deref()
        .and_then(|b| b.strip_prefix("track/"))
        .map(str::to_owned);
    let dirty = git_out(&repo.root, &["status", "--porcelain"]).is_some_and(|s| !s.is_empty());
    let in_main = std::fs::canonicalize(&main).ok().as_ref() == Some(&here);
    let all: Vec<(String, String)> = worktrees(&main)
        .into_iter()
        .filter_map(|w| {
            let t = w.branch?.strip_prefix("track/")?.to_owned();
            Some((t, w.path.display().to_string()))
        })
        .collect();
    if m.get_flag("json") {
        say!(
            io.out,
            "{}",
            crate::output::stamped(
                foremain_core::schema::Output::TrackStatus,
                &json!({
                    "directory": here, "main_checkout": in_main, "branch": branch, "track": track,
                    "dirty": dirty, "worktrees": all.iter().map(|(t, p)| json!({"track": t, "path": p})).collect::<Vec<_>>()
                })
            )
        );
        return 0;
    }
    match &track {
        Some(t) if !in_main => say!(
            io.out,
            "track {t} in {} (branch {}, {})",
            here.display(),
            branch.as_deref().unwrap_or(""),
            if dirty {
                "uncommitted changes"
            } else {
                "clean"
            }
        ),
        _ => say!(
            io.out,
            "not in a track worktree ({}, branch {})",
            here.display(),
            branch.as_deref().unwrap_or("detached")
        ),
    }
    for (t, p) in &all {
        say!(io.out, "  {t}: {p}");
    }
    if all.is_empty() {
        say!(
            io.out,
            "  no track worktrees; start one with: foremain track start <name>"
        );
    }
    0
}

/// Run `foremain track stop`.
pub fn stop(_m: &ArgMatches, ctx: &Ctx, io: &mut Io<'_>) -> u8 {
    let repo = match Repo::discover(ctx) {
        Ok(r) => r,
        Err(e) => {
            say!(io.err, "{TOOL} stop: {e}");
            return 1;
        }
    };
    let main = main_root(&repo);
    let track = git_out(&repo.root, &["symbolic-ref", "--short", "-q", "HEAD"])
        .and_then(|b| b.strip_prefix("track/").map(str::to_owned));
    let Some(track) = track else {
        say!(
            io.err,
            "{TOOL} stop: not in a track worktree\n  fix: foremain track status lists the track worktrees"
        );
        return 1;
    };
    let m = track_cmd::command()
        .try_get_matches_from(["track", "update", &track, "--status", "paused"])
        .ok();
    if let Some(m) = m {
        let code = track_cmd::run(&m, ctx, io);
        if code != 0 {
            say!(
                io.err,
                "warning: the record was not marked paused; the worktree is unchanged"
            );
        }
    }
    say!(io.out, "{}", main.display());
    say!(
        io.err,
        "track {track} paused (not released); its worktree stays. Return to the main checkout: cd {}",
        main.display()
    );
    0
}
