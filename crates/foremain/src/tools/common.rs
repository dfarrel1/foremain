//! Facts the phase 4 tools share: the repository, its marker keys, the state
//! directory, private file writes, and bounded `git` and `gh` calls.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use foremain_core::marker::Effective;
use foremain_git::Outcome;

/// Local `git` calls.
pub const GIT_TIMEOUT: Duration = Duration::from_secs(60);

/// Calls that reach a remote (`fetch`, `ls-remote`, `gh`). Override with
/// `FOREMAIN_NET_TIMEOUT` (seconds).
pub fn net_timeout() -> Duration {
    std::env::var("FOREMAIN_NET_TIMEOUT")
        .ok()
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

/// Run `gh args`; `Ok(None)` when gh is not installed.
pub fn gh(dir: &Path, args: &[&str]) -> Result<Option<String>, String> {
    match foremain_git::run("gh", args, Some(dir), net_timeout()) {
        Outcome::Success(o) => Ok(Some(o.stdout)),
        Outcome::NotFound => Ok(None),
        other => Err(describe(&format!("gh {}", args.join(" ")), &other)),
    }
}

/// Seconds since the Unix epoch.
pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Print a refusal or error as what, why and the fix; exit 2.
pub fn refuse(cmd: &str, what: &str, why: &str, fix: &str) -> ExitCode {
    eprintln!("foremain {cmd}: {what}\n  why: {why}\n  fix: {fix}");
    ExitCode::from(2)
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
        Self::discover(&cwd).map_err(|e| match e {
            RepoProblem::NotARepo(e) => refuse(
                cmd,
                "not inside a git repository",
                &e,
                "cd into the repository and re-run",
            ),
            RepoProblem::Marker(e) => {
                eprintln!("foremain {cmd}: {e}");
                ExitCode::from(2)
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

/// Extension for the runner's outcome.
pub trait OutcomeExt {
    /// Exit status 0.
    fn is_success(&self) -> bool;
}

impl OutcomeExt for Outcome {
    fn is_success(&self) -> bool {
        matches!(self, Outcome::Success(_))
    }
}

/// `${XDG_STATE_HOME:-~/.local/state}/foremain`.
pub fn state_dir() -> Result<PathBuf, String> {
    base_dir("XDG_STATE_HOME", ".local/state")
}

fn base_dir(var: &'static str, suffix: &str) -> Result<PathBuf, String> {
    let home = std::env::var("HOME").ok();
    let value = std::env::var(var).ok();
    foremain_core::doctor::resolve_base_dir(var, value.as_deref(), home.as_deref(), suffix)
        .path
        .map(|p| PathBuf::from(p).join("foremain"))
        .ok_or_else(|| format!("neither {var} nor HOME is an absolute path"))
}

/// Create `dir` and its missing parents, the leaf with mode 0700.
pub fn private_dir(dir: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Write `bytes` to `path` atomically (temp file and rename), mode 0600, in
/// a 0700 directory.
pub fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| std::io::Error::other("path has no parent"))?;
    private_dir(dir)?;
    let tmp = dir.join(format!(
        ".{}.tmp.{}",
        path.file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
        std::process::id()
    ));
    {
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    fs::rename(&tmp, path).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })
}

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
#[cfg(unix)]
pub fn free_bytes(p: &Path) -> Option<u64> {
    let mut q = p;
    while !q.exists() {
        q = q.parent()?;
    }
    let s = rustix::fs::statvfs(q).ok()?;
    Some(s.f_bavail.saturating_mul(s.f_frsize))
}

/// Free bytes are not measured off Unix.
#[cfg(not(unix))]
pub fn free_bytes(_p: &Path) -> Option<u64> {
    None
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
