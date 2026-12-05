//! Run the user's own `git` and `gh` with explicit timeouts.
//!
//! foremAIn never uses a library git implementation, so the user's config,
//! signing and hooks apply. A timeout or an error is never a pass: every
//! result says which of the outcomes happened (design 7.1).
//!
//! The process runner itself is `foremain_sys::proc`, shared by every crate;
//! it is re-exported here so git callers keep their paths.

use std::ffi::OsStr;
use std::path::Path;
use std::time::Duration;

pub use foremain_sys::proc::{Cmd, Outcome, Output, run, run_attached, run_input};

/// Run `git args...`.
pub fn git<I, S>(args: I, dir: Option<&Path>, timeout: Duration) -> Outcome
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    run("git", args, dir, timeout)
}

/// Variables that point git at a repository, index or object store other
/// than the one its directory names. git sets several of them for its
/// hooks, so a caller started from a hook inherits them.
pub const REPO_ENV: &[&str] = &[
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_NAMESPACE",
    "GIT_PREFIX",
];

/// Run `git args...` in `dir` with [`REPO_ENV`] removed, so the repository
/// is the one `dir` (or a `--git-dir` argument) names, whatever the caller
/// inherited. Not for a git hook's own checks, which must see the index git
/// gave them.
pub fn git_isolated<I, S>(args: I, dir: Option<&Path>, timeout: Duration) -> Outcome
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    REPO_ENV
        .iter()
        .fold(
            Cmd::new("git").args(args).dir(dir).timeout(timeout),
            Cmd::env_remove,
        )
        .run()
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: Duration = Duration::from_secs(10);

    #[test]
    fn missing_program_is_not_found() {
        assert!(matches!(
            run("foremain-no-such-program-xyz", ["x"], None, T),
            Outcome::NotFound
        ));
    }

    #[test]
    fn git_version_succeeds() {
        match git(["--version"], None, T) {
            Outcome::Success(o) => assert!(o.stdout.starts_with("git version ")),
            other => panic!("expected success, got {other:?}"),
        }
    }

    #[test]
    fn non_zero_exit_is_failed_with_stderr() {
        let dir = tempfile::tempdir().unwrap();
        match git(["rev-parse", "HEAD"], Some(dir.path()), T) {
            Outcome::Failed(o) => {
                assert_ne!(o.code, Some(0));
                assert_ne!(o.stderr, "");
            }
            other => panic!("expected failure, got {other:?}"),
        }
    }

    #[test]
    fn attached_run_reports_exit_status() {
        let dir = tempfile::tempdir().unwrap();
        assert!(matches!(
            run_attached("git", ["--version"], None, T),
            Outcome::Success(_)
        ));
        assert!(matches!(
            run_attached(
                "git",
                ["rev-parse", "--verify", "--quiet", "HEAD"],
                Some(dir.path()),
                T
            ),
            Outcome::Failed(_)
        ));
        assert!(matches!(
            run_attached("foremain-no-such-program-xyz", ["x"], None, T),
            Outcome::NotFound
        ));
    }

    #[test]
    fn input_reaches_the_program() {
        let dir = tempfile::tempdir().unwrap();
        match run_input(
            "git",
            ["hash-object", "--stdin"],
            Some(dir.path()),
            &[],
            b"hello\n",
            T,
        ) {
            Outcome::Success(o) => {
                assert_eq!(o.stdout.trim(), "ce013625030ba8dba906f756967f9e9ca394464a");
            }
            other => panic!("expected success, got {other:?}"),
        }
    }

    #[cfg(unix)]
    #[test]
    fn slow_program_times_out() {
        let t = Duration::from_millis(100);
        match run("sleep", ["5"], None, t) {
            Outcome::TimedOut(d) => assert_eq!(d, t),
            other => panic!("expected timeout, got {other:?}"),
        }
    }
}
