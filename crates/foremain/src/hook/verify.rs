//! `verify.check` at `turn.end` (design 15.1): run the repo's `check:` when
//! the session changed the tree since the last passing run, and send the
//! agent back on a red result. The decisions are in
//! [`foremain_core::verify`]; this module hashes the tree, runs the check and
//! keeps the per-session state.

use std::path::{Path, PathBuf};
use std::time::Duration;

use foremain_core::event::Outcome;
use foremain_core::handlers::names;
use foremain_core::verify::{self, Run as CheckRun, State, Verdict};
use foremain_sys::proc::{Cmd, Outcome as Proc};

use super::{Run, state};

/// Time limit of each git call that hashes the tree. They run beside the
/// check, outside the hook's budget, so they get their own limit.
const GIT_LIMIT: Duration = Duration::from_secs(30);

/// Default `check_timeout` when the marker's value does not parse.
const DEFAULT_LIMIT_SECS: u64 = 600;

/// The repo's check and its time limit, when the handler is on for this run.
fn configured(run: &Run) -> Option<(String, String)> {
    let keys = run.marker()?;
    let check = keys.check.trim();
    if check.is_empty() || verify::off(run.env.get("FOREMAIN_STOP_CHECK")) {
        return None;
    }
    Some((check.to_owned(), keys.check_timeout.clone()))
}

fn git_text(dir: &Path, args: &[&str]) -> Option<String> {
    match Cmd::new("git")
        .args(args)
        .dir(Some(dir))
        .timeout(GIT_LIMIT)
        .own_timeout()
        .run()
    {
        Proc::Success(o) => Some(o.stdout),
        _ => None,
    }
}

/// A hash of the work tree's state: HEAD, `git status --porcelain=v2`, the
/// diff against HEAD, and the size and modification time of each untracked
/// file (whose edits neither of the others shows). A commit, an edit and a
/// new file each change it.
pub(crate) fn tree_hash(dir: &Path) -> Option<String> {
    let status = git_text(dir, &["status", "--porcelain=v2", "--untracked-files=all"])?;
    let head = git_text(dir, &["rev-parse", "--verify", "-q", "HEAD"]).unwrap_or_default();
    let diff_args: &[&str] = if head.is_empty() {
        &["diff", "--binary", "--no-ext-diff", "--no-color"]
    } else {
        &["diff", "--binary", "--no-ext-diff", "--no-color", "HEAD"]
    };
    let diff = git_text(dir, diff_args)?;
    let mut buf = Vec::new();
    for part in [&head, &status, &diff] {
        buf.extend_from_slice(part.as_bytes());
        buf.push(0);
    }
    for path in status.lines().filter_map(|l| l.strip_prefix("? ")) {
        if let Ok(m) = std::fs::symlink_metadata(dir.join(path)) {
            let mtime = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_nanos());
            buf.extend_from_slice(format!("{} {mtime}", m.len()).as_bytes());
        }
        buf.push(0);
    }
    Some(foremain_core::converge::sha256_hex(&buf))
}

fn state_path(run: &Run) -> Option<PathBuf> {
    let dir = run.env.state_dir()?;
    let id = run.session_id()?;
    let name = foremain_core::session::file_name(run.harness, &id)?;
    Some(dir.join("verify").join(name))
}

fn load(path: Option<&Path>) -> Option<State> {
    let text = std::fs::read_to_string(path?).ok()?;
    serde_json::from_str(&text).ok()
}

fn save(run: &Run, path: Option<&Path>, s: &State) {
    let Some(p) = path else { return };
    let r = serde_json::to_vec(s)
        .map_err(std::io::Error::other)
        .and_then(|b| state::write_volatile(p, &b));
    if let Err(e) = r {
        run.log(names::VERIFY_CHECK, &format!("saving state: {e}"));
    }
}

/// `session.start`: remember the starting tree, so a session that changes
/// nothing is never made to run the check. A resumed session keeps what it
/// has.
pub(super) fn remember_start(run: &Run) {
    if configured(run).is_none() {
        return;
    }
    let Some(repo) = &run.repo else { return };
    let path = state_path(run);
    let mut s = load(path.as_deref()).unwrap_or_default();
    if s.start.is_some() || s.last_pass.is_some() {
        return;
    }
    let Some(h) = tree_hash(&repo.tree.toplevel) else {
        return;
    };
    s.start = Some(h);
    save(run, path.as_deref(), &s);
}

/// Run `check` in `dir` under `limit`, standard error folded into standard
/// output so the tail keeps their order.
fn run_check(check: &str, limit_text: &str, dir: &Path) -> CheckRun {
    let secs = foremain_core::track_rules::parse_duration(limit_text)
        .and_then(|s| u64::try_from(s).ok())
        .filter(|s| *s > 0)
        .unwrap_or(DEFAULT_LIMIT_SECS);
    let script = format!("exec 2>&1\n{check}");
    match Cmd::new("sh")
        .args(["-c", &script])
        .dir(Some(dir))
        .timeout(Duration::from_secs(secs))
        .own_timeout()
        .run()
    {
        Proc::Success(_) => CheckRun::Pass,
        Proc::Failed(o) => CheckRun::Fail {
            code: o.code,
            output: o.stdout,
        },
        Proc::TimedOut(_) => CheckRun::TimedOut {
            limit: limit_text.to_owned(),
            output: String::new(),
        },
        Proc::NotFound => CheckRun::NotStarted {
            why: "sh was not found".to_owned(),
        },
        Proc::Error(e) => CheckRun::NotStarted { why: e.to_string() },
    }
}

/// `turn.end`: run the check when the tree changed, and send the agent back
/// on a red result.
pub(super) fn check(run: &Run, out: &mut Outcome) {
    let Some((check, limit)) = configured(run) else {
        return;
    };
    let Some(repo) = &run.repo else { return };
    let dir = &repo.tree.toplevel;
    let Some(before) = tree_hash(dir) else {
        run.log(
            names::VERIFY_CHECK,
            "could not hash the tree; check skipped",
        );
        return;
    };
    let path = state_path(run);
    let mut s = load(path.as_deref()).unwrap_or_default();
    if !verify::should_run(&s, &before) {
        return;
    }
    let result = run_check(&check, &limit, dir);
    // The check may write files of its own; the pass is recorded against
    // the tree it leaves, so the next turn does not run it again for them.
    let after = if result == CheckRun::Pass {
        tree_hash(dir).unwrap_or(before)
    } else {
        before
    };
    let verdict = verify::after_run(&mut s, &after, &result, run.event.continuing, &check);
    save(run, path.as_deref(), &s);
    match verdict {
        Verdict::Pass => {}
        Verdict::SendBack(t) => out.send_back = Some(t),
        Verdict::Release(t) => out.notices.push(t),
    }
}
