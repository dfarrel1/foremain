//! Facts the phase 4 tools share: the repository, its marker keys, the state
//! directory, private file writes, and bounded `git` and `gh` calls.

use foremain_core::refusal::{Code, Refusal};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use foremain_core::marker::Effective;
use foremain_git::Outcome;

/// Local `git` calls.
pub const GIT_TIMEOUT: Duration = Duration::from_secs(60);

/// Calls that reach a remote (`fetch`, `ls-remote`, `gh`). Override with
/// `FOREMAIN_NET_TIMEOUT` (seconds).
pub fn net_timeout(vars: &foremain_sys::ctx::Vars) -> Duration {
    vars.raw("FOREMAIN_NET_TIMEOUT")
        .and_then(|v| v.parse().ok())
        .map_or(Duration::from_secs(60), Duration::from_secs)
}

/// Describe an outcome that was not a success.
pub fn describe(what: &str, o: &Outcome) -> String {
    match o {
        Outcome::Success(_) => format!("{what}: succeeded"),
        Outcome::Failed(out) => {
            let err = out.stderr.trim();
            let err = if err.is_empty() {
                out.stdout.trim()
            } else {
                err
            };
            format!(
                "{what}: exit {}{}",
                out.code
                    .map_or_else(|| "by signal".to_owned(), |c| c.to_string()),
                if err.is_empty() {
                    String::new()
                } else {
                    format!(": {}", err.lines().next().unwrap_or(err))
                }
            )
        }
        Outcome::NotFound => format!("{what}: program not found on PATH"),
        Outcome::TimedOut(d) => format!("{what}: timed out after {}s", d.as_secs()),
        Outcome::Error(e) => format!("{what}: {e}"),
    }
}

/// Run `git args` in `dir`; standard output on success.
pub fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    git_t(dir, args, GIT_TIMEOUT)
}

/// [`git`] with an explicit timeout.
pub fn git_t(dir: &Path, args: &[&str], timeout: Duration) -> Result<String, String> {
    match foremain_git::git(args, Some(dir), timeout) {
        Outcome::Success(o) => Ok(o.stdout),
        other => Err(describe(&format!("git {}", args.join(" ")), &other)),
    }
}

/// Seconds since the Unix epoch.
pub fn now_secs() -> u64 {
    foremain_sys::clock::since_epoch().as_secs()
}

/// Print a refusal or error as what, why and the fix on standard error;
/// exit 1. For commands that still print to the process's streams.
pub fn refuse(cmd: &str, what: &str, why: &str, fix: &str) -> ExitCode {
    ExitCode::from(refuse_to(&mut std::io::stderr(), cmd, what, why, fix))
}

/// Write a refusal or error as what, why and the fix to `err`; returns
/// its exit code, 1.
pub fn refuse_to(err: &mut dyn Write, cmd: &str, what: &str, why: &str, fix: &str) -> u8 {
    let r = Refusal::new(Code::Other, what, why, fix);
    crate::say!(err, "{}", r.render(cmd));
    r.exit().code()
}

/// Why a repository could not be used.
#[derive(Debug)]
pub enum RepoProblem {
    /// Not inside a git repository.
    NotARepo(String),
    /// The repo marker cannot be used; the text carries what and the fix.
    Marker(String),
}

impl std::fmt::Display for RepoProblem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotARepo(e) | Self::Marker(e) => f.write_str(e),
        }
    }
}

/// One repository, seen from a directory inside it.
#[derive(Debug, Clone)]
pub struct Repo {
    /// Top level of the worktree the command runs in.
    pub top: PathBuf,
    /// The main worktree (parent of the common git directory).
    pub main: PathBuf,
    /// The common git directory.
    pub common: PathBuf,
    /// The effective configuration, read by phase 1's marker loader (the
    /// one marker reader).
    pub config: Effective,
}

fn canon(p: &Path) -> PathBuf {
    fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

impl Repo {
    /// The repository's paths around `dir`, without reading its marker
    /// (for commands that need no configuration).
    pub fn locate(dir: &Path) -> Result<Self, String> {
        let out = git(
            dir,
            &[
                "rev-parse",
                "--path-format=absolute",
                "--show-toplevel",
                "--git-common-dir",
            ],
        )?;
        let mut lines = out.lines();
        let (Some(top), Some(common)) = (lines.next(), lines.next()) else {
            return Err("git rev-parse printed no top level".to_owned());
        };
        let common = canon(Path::new(common));
        let main = if common.file_name().is_some_and(|n| n == ".git") {
            common
                .parent()
                .map_or_else(|| common.clone(), Path::to_path_buf)
        } else {
            common.clone()
        };
        Ok(Self {
            top: canon(Path::new(top)),
            main,
            common,
            config: Effective::defaults(),
        })
    }

    /// Discover the repository containing `dir` and read its marker with
    /// phase 1's loader: `.foremain.yaml`, else `.claude/agent-workflow.yaml`,
    /// in this worktree, then in the main worktree. A marker that cannot be
    /// used is an error, never a silent fallback to defaults.
    pub fn discover(dir: &Path) -> Result<Self, RepoProblem> {
        let mut r = Self::locate(dir).map_err(RepoProblem::NotARepo)?;
        let ctx = crate::repo::Ctx {
            cwd: dir.to_path_buf(),
            ..crate::repo::Ctx::from_process()
        };
        r.config = crate::repo::Repo::discover(&ctx)
            .map_err(|e| RepoProblem::Marker(e.to_string()))?
            .config;
        Ok(r)
    }

    /// The repository containing the current directory, or the refusal to
    /// print for `cmd`.
    pub fn here(cmd: &str) -> Result<Self, ExitCode> {
        let cwd = std::env::current_dir().unwrap_or_default();
        Self::here_in(cmd, &cwd, &mut std::io::stderr()).map_err(ExitCode::from)
    }

    /// The repository containing `dir`, or the refusal for `cmd` written
    /// to `err` and its exit code.
    pub fn here_in(cmd: &str, dir: &Path, err: &mut dyn Write) -> Result<Self, u8> {
        Self::discover(dir).map_err(|e| match e {
            RepoProblem::NotARepo(e) => refuse_to(
                err,
                cmd,
                "not inside a git repository",
                &e,
                "cd into the repository and re-run",
            ),
            RepoProblem::Marker(e) => {
                crate::say!(err, "foremain {cmd}: {e}");
                2
            }
        })
    }

    /// The trunk branch.
    pub fn trunk(&self) -> String {
        self.config.trunk.clone()
    }

    /// The track record directory, relative to the worktree root.
    pub fn tracker_dir(&self) -> String {
        self.config.tracker_dir.clone()
    }

    /// Every remote, `origin` first when present.
    pub fn remotes(&self) -> Vec<String> {
        let mut r: Vec<String> = git(&self.main, &["remote"])
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .filter(|s| !s.is_empty())
            .collect();
        r.sort_by_key(|n| n != "origin");
        r
    }

    /// `owner/name` of a remote.
    pub fn slug(&self, remote: &str) -> Option<String> {
        let url = git(&self.main, &["remote", "get-url", remote]).ok()?;
        foremain_core::git_text::slug_from_url(&url)
    }

    /// Whether `refname` exists.
    pub fn has_ref(&self, refname: &str) -> bool {
        foremain_git::git(
            ["show-ref", "--verify", "--quiet", refname],
            Some(&self.main),
            GIT_TIMEOUT,
        )
        .is_success()
    }
}

pub use crate::hook::state::{ensure_private_dir, state_dir, write_private};

/// Total bytes of regular files under `p`, not following symlinks.
pub fn dir_size(p: &Path) -> u64 {
    let mut total = 0;
    let mut stack = vec![p.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let Ok(m) = e.metadata() else { continue };
            if m.is_dir() {
                stack.push(e.path());
            } else if m.is_file() {
                total += m.len();
            }
        }
    }
    total
}

/// Free bytes on the volume holding `p` (or its nearest existing parent).
pub fn free_bytes(p: &Path) -> Option<u64> {
    let mut q = p;
    while !q.exists() {
        q = q.parent()?;
    }
    let s = rustix::fs::statvfs(q).ok()?;
    Some(s.f_bavail.saturating_mul(s.f_frsize))
}

/// Bytes that can ever be free to a user on the file system that holds `p`:
/// its size less what is kept for the superuser.
pub fn size_bytes(p: &Path) -> Option<u64> {
    let mut q = p;
    while !q.exists() {
        q = q.parent()?;
    }
    let s = rustix::fs::statvfs(q).ok()?;
    let kept = s.f_bfree.saturating_sub(s.f_bavail);
    Some(s.f_blocks.saturating_sub(kept).saturating_mul(s.f_frsize))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_write_is_atomic_and_0600() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("a/b/f.md");
        write_private(&p, b"one").unwrap();
        write_private(&p, b"two").unwrap();
        assert_eq!(fs::read_to_string(&p).unwrap(), "two");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&p).unwrap().permissions().mode() & 0o777,
                0o600
            );
            assert_eq!(
                fs::metadata(p.parent().unwrap())
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o700
            );
        }
        assert_eq!(
            fs::read_dir(p.parent().unwrap()).unwrap().count(),
            1,
            "no temp file left"
        );
    }

    #[test]
    fn sizes_and_free_space() {
        let t = tempfile::tempdir().unwrap();
        fs::create_dir(t.path().join("d")).unwrap();
        fs::write(t.path().join("d/x"), [0u8; 100]).unwrap();
        fs::write(t.path().join("y"), [0u8; 23]).unwrap();
        assert_eq!(dir_size(t.path()), 123);
        #[cfg(unix)]
        assert!(free_bytes(&t.path().join("missing/child")).is_some());
    }
}
