//! `issue.check` on agent hooks (design 21.5): a session on a track whose
//! issue someone else holds is told so at session start, and its file
//! writes, `git commit` and `git push` are refused, naming the holder.
//!
//! Hooks never ask the forge: they read the holder `foremain issue
//! take|check|list` and `track start --issue` last saw, kept per repository
//! under `${XDG_STATE_HOME}/foremain/issues/`. When that answer is older
//! than [`REFRESH_SECS`], session start runs `foremain issue check` in the
//! background to renew it. No answer, or an unreadable one, allows: the
//! check fails open, as a guard with an internal error does (design 13.3).

use std::path::{Path, PathBuf};

use foremain_core::event::{Outcome, Tool};
use foremain_core::guard::{self, GuardId, Refusal};
use foremain_core::handlers;
use foremain_core::issue_claim::{self, CheckMode, IssueRef};
use foremain_core::track::{ACTIVE_DIR, Track};
use serde::{Deserialize, Serialize};

use super::Run;

/// How old a holder answer may be before session start renews it.
pub(crate) const REFRESH_SECS: i64 = 15 * 60;

/// An answer older than this is not acted on: the refusal would rest on
/// what may no longer be true.
pub(crate) const TRUST_SECS: i64 = 7 * 86_400;

/// One issue's holder as last seen.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Cached {
    /// The issue key (`42`, or a claim name).
    pub issue: String,
    /// `free`, `mine`, `held` or `closed`.
    pub state: String,
    /// Who holds it.
    #[serde(default)]
    pub holders: Vec<String>,
    /// `policies.issue_check` when this was written.
    #[serde(default)]
    pub mode: String,
    /// Unix seconds when the forge or claims branch was asked.
    pub checked_at: i64,
}

/// A stable name for one repository's answers: FNV-1a of its main
/// worktree path.
fn repo_key(main: &Path) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in main.to_string_lossy().bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{h:016x}")
}

/// Where the answer for `key` in the repository whose main worktree is
/// `main` is kept.
pub(crate) fn cache_path(state: &Path, main: &Path, key: &str) -> PathBuf {
    state
        .join("issues")
        .join(repo_key(main))
        .join(format!("{key}.json"))
}

/// Keep an answer.
pub(crate) fn write_cache(state: &Path, main: &Path, c: &Cached) -> std::io::Result<()> {
    let text = serde_json::to_vec(c).map_err(std::io::Error::other)?;
    super::state::write_volatile(&cache_path(state, main, &c.issue), &text)
}

fn read_cache(state: &Path, main: &Path, key: &str) -> Option<Cached> {
    let bytes = std::fs::read(cache_path(state, main, key)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// The track this session is on and the issue its record names.
fn linked(run: &Run) -> Option<(String, IssueRef)> {
    let repo = run.repo.as_ref()?;
    let keys = repo.keys()?;
    let branch = run.branch()?;
    let track = handlers::track_of_branch(&branch)?.to_owned();
    let rel = Path::new(&keys.tracker_dir)
        .join(ACTIVE_DIR)
        .join(format!("{track}.yaml"));
    let bytes = [&repo.tree.toplevel, &repo.tree.main]
        .iter()
        .find_map(|d| std::fs::read(d.join(&rel)).ok())?;
    let t = Track::parse(&bytes).ok()?;
    let issue = issue_claim::track_issue(&t.extra)?;
    Some((track, issue))
}

/// The answer to act on: someone else holds the issue, the mode is not
/// off, and the answer is recent enough to trust.
fn held_by_other(run: &Run) -> Option<(String, IssueRef, Cached, CheckMode)> {
    let (track, issue) = linked(run)?;
    let state = run.env.state_dir()?;
    let main = &run.repo.as_ref()?.tree.main;
    let c = read_cache(&state, main, &issue.key())?;
    let mode = CheckMode::parse(
        run.env
            .get("FOREMAIN_ISSUE_CHECK")
            .or(Some(c.mode.as_str()).filter(|m| !m.is_empty())),
    );
    let age = run.env.now - c.checked_at;
    (c.state == "held" && mode != CheckMode::Off && (0..TRUST_SECS).contains(&age))
        .then_some((track, issue, c, mode))
}

fn text(issue: &IssueRef, track: &str, c: &Cached, age: i64, what: &str) -> String {
    format!(
        "{what}: issue {issue} (track {track}) is held by {}, as seen {} ago\n  why: an issue has one holder, so two people or their agents never do the same work\n  fix: stop and ask {} to release it, or move to another issue (`foremain issue list --free`); if the holder changed, refresh with `foremain issue check {}`",
        c.holders.join(", "),
        issue_claim::age(age.max(0)),
        c.holders.join(", "),
        issue.key()
    )
}

/// Session start: say so when someone else holds this track's issue, and
/// renew an old answer in the background.
pub(super) fn session_start(run: &Run, out: &mut Outcome) {
    if let Some((track, issue, c, _)) = held_by_other(run) {
        out.notices.push(format!(
            "foremain: {}",
            text(
                &issue,
                &track,
                &c,
                run.env.now - c.checked_at,
                "issue check"
            )
        ));
    }
    let Some((_, issue)) = linked(run) else {
        return;
    };
    let fresh = run
        .env
        .state_dir()
        .zip(run.repo.as_ref())
        .and_then(|(s, r)| read_cache(&s, &r.tree.main, &issue.key()))
        .is_some_and(|c| run.env.now - c.checked_at < REFRESH_SECS);
    if !fresh {
        refresh(run, &issue);
    }
}

/// Run `foremain issue check <key>` detached, so the forge round trip never
/// counts against the hook's time.
fn refresh(run: &Run, issue: &IssueRef) {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let spawned = std::process::Command::new(exe)
        .args(["issue", "check", &issue.key(), "--quiet"])
        .current_dir(&run.cwd)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
    if let Err(e) = spawned {
        run.log("issue.check", &format!("could not start the refresh: {e}"));
    }
}

/// True when a shell command commits or pushes.
fn commits_or_pushes(command: &str) -> Option<String> {
    let parsed = foremain_shell::parse(command);
    parsed.commands.iter().find_map(|c| {
        let (env, argv) = c.effective();
        let git = foremain_core::command::GitInvocation::parse(argv)?;
        let sub = git.sub?.literal.as_deref()?;
        let allowed = guard::overrides_in(
            env.iter()
                .chain(c.scope.iter())
                .map(|(k, v)| (k.as_str(), v.text())),
        )
        .contains(&GuardId::IssueClaim);
        (matches!(sub, "commit" | "push") && !allowed).then(|| format!("git {sub}"))
    })
}

/// Tool before: refuse a write, commit or push on a track whose issue
/// someone else holds (`warn` mode notes it instead).
pub(super) fn tool_before(run: &Run, tool: &Tool, out: &mut Outcome) -> Option<Refusal> {
    let what = match tool {
        Tool::Write { tool, path } => format!("{tool} {path}"),
        Tool::Writes { tool, paths } => format!("{tool} {}", paths.join(" ")),
        Tool::Shell { command } => commits_or_pushes(command)?,
        Tool::Other { .. } => return None,
    };
    if !matches!(tool, Tool::Shell { .. })
        && run.guard_context().env_allow.contains(&GuardId::IssueClaim)
    {
        return None;
    }
    let (track, issue, c, mode) = held_by_other(run)?;
    let body = text(
        &issue,
        &track,
        &c,
        run.env.now - c.checked_at,
        &format!("refused {what}"),
    );
    if mode == CheckMode::Warn {
        out.notices.push(format!("foremain: {body}"));
        return None;
    }
    Some(Refusal {
        guard: GuardId::IssueClaim,
        what: format!("{what} on issue {issue} held by {}", c.holders.join(", ")),
        text: format!("{body}\n{}", guard::override_line(GuardId::IssueClaim)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commits_and_pushes_are_found_and_overridable() {
        assert_eq!(
            commits_or_pushes("git commit -m x").as_deref(),
            Some("git commit")
        );
        assert_eq!(
            commits_or_pushes("cd a && git -C b push origin x").as_deref(),
            Some("git push")
        );
        assert_eq!(commits_or_pushes("git status && ls"), None);
        assert_eq!(
            commits_or_pushes("FOREMAIN_ALLOW=issue-claim git commit -m x"),
            None
        );
    }

    #[test]
    fn answers_are_kept_per_repository() {
        let t = tempfile::tempdir().unwrap();
        let c = Cached {
            issue: "42".into(),
            state: "held".into(),
            holders: vec!["login-a".into()],
            mode: String::new(),
            checked_at: 10,
        };
        write_cache(t.path(), Path::new("/r/one"), &c).unwrap();
        assert_eq!(read_cache(t.path(), Path::new("/r/one"), "42"), Some(c));
        assert_eq!(read_cache(t.path(), Path::new("/r/two"), "42"), None);
    }
}
