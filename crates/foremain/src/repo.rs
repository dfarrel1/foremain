//! Find the repo a command runs in and the marker that configures it.
//!
//! The current worktree's root is the nearest ancestor holding `.git` (a
//! directory in the main worktree, a file in a linked one). The marker is
//! looked for at that root first and then at the main worktree's root, so a
//! linked worktree made before the marker was committed still finds it; at
//! each root `.foremain.yaml` wins over the version 1 marker.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use foremain_core::marker::{Effective, MARKER_V1, MARKER_V2, MarkerError};
use foremain_core::time::Timestamp;
use foremain_git::Outcome;
use foremain_sys::ctx::Vars;

/// How long a git query may take.
pub const GIT_QUERY: Duration = Duration::from_secs(30);

/// Everything a command reads from its surroundings, so tests can supply it.
#[derive(Debug, Clone)]
pub struct Ctx {
    /// Working directory.
    pub cwd: PathBuf,
    /// The current time.
    pub now: Timestamp,
    /// This computer's host name.
    pub host: String,
    /// Environment variables the commands read.
    pub vars: Vars,
    /// The user config, read on first use.
    pub user_config: std::sync::OnceLock<crate::user_config::Loaded>,
}

impl Ctx {
    /// The process's own surroundings.
    pub fn from_process() -> Self {
        Self::from_sys(foremain_sys::ctx::Ctx::from_process())
    }

    /// A command's surroundings as `foremain_sys` reads them.
    pub fn from_sys(c: foremain_sys::ctx::Ctx) -> Self {
        Self {
            cwd: c.cwd,
            now: Timestamp::from_unix(c.now),
            host: c.host,
            vars: c.vars,
            user_config: std::sync::OnceLock::new(),
        }
    }

    /// The same surroundings as `foremain_sys` holds them.
    pub fn sys(&self) -> foremain_sys::ctx::Ctx {
        foremain_sys::ctx::Ctx {
            vars: self.vars.clone(),
            cwd: self.cwd.clone(),
            now: self.now.unix,
            host: self.host.clone(),
            ppid: std::os::unix::process::parent_id(),
        }
    }

    /// One environment variable.
    pub fn var(&self, k: &str) -> Option<String> {
        self.vars.raw(k).map(str::to_owned)
    }

    /// The user config, read once per command.
    pub fn user_config(&self) -> &crate::user_config::Loaded {
        self.user_config
            .get_or_init(|| crate::user_config::load(&self.vars))
    }

    /// The variables as a bus environment.
    pub fn bus_env(&self) -> foremain_bus::env::Env {
        foremain_bus::env::Env::from_vars(&self.vars)
    }
}

/// Standard output and standard error, injectable for tests.
pub struct Io<'a> {
    /// Data a caller may parse.
    pub out: &'a mut dyn Write,
    /// Messages for a person.
    pub err: &'a mut dyn Write,
}

impl std::fmt::Debug for Io<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Io")
    }
}

/// Run `f` with an [`Io`] on this process's standard output and error, for
/// a caller that has no `Io` of its own.
pub fn with_process_io<R>(f: impl FnOnce(&mut Io<'_>) -> R) -> R {
    let (mut out, mut err) = (std::io::stdout(), std::io::stderr());
    f(&mut Io {
        out: &mut out,
        err: &mut err,
    })
}

/// Write a line to a stream; a closed stream is not an error worth stopping for.
#[macro_export]
macro_rules! say {
    ($w:expr, $($arg:tt)*) => {{
        let _ = writeln!($w, $($arg)*);
    }};
}

/// The repo a command runs in.
#[derive(Debug, Clone)]
pub struct Repo {
    /// The current worktree's root.
    pub root: PathBuf,
    /// The main worktree's root, when git can tell.
    pub main_root: Option<PathBuf>,
    /// The common git directory, when git can tell.
    pub common_dir: Option<PathBuf>,
    /// The effective configuration.
    pub config: Effective,
    /// The marker file the configuration came from.
    pub marker_path: Option<PathBuf>,
}

/// Why a command could not find its repo or configuration.
#[derive(Debug)]
pub enum RepoError {
    /// Not inside a git worktree.
    NotARepo(PathBuf),
    /// A marker that cannot be used.
    Marker(PathBuf, MarkerError),
    /// A marker that could not be read.
    Unreadable(PathBuf, std::io::Error),
}

impl std::fmt::Display for RepoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RepoError::NotARepo(cwd) => write!(
                f,
                "not inside a git worktree (no .git in {} or any parent)\n  fix: cd into a repository, or run `git init`",
                cwd.display()
            ),
            RepoError::Marker(path, e) => {
                let mut e = e.clone();
                e.marker = path.display().to_string();
                write!(f, "{e}")
            }
            RepoError::Unreadable(path, e) => write!(
                f,
                "{}: could not be read: {e}\n  fix: check the file's permissions",
                path.display()
            ),
        }
    }
}

/// The nearest ancestor of `cwd` holding `.git`.
pub fn worktree_root(cwd: &Path) -> Option<PathBuf> {
    cwd.ancestors()
        .find(|d| d.join(".git").exists())
        .map(Path::to_path_buf)
}

/// Run a git query in `dir` and return its trimmed output on success.
pub fn git_out(dir: &Path, args: &[&str]) -> Option<String> {
    match foremain_git::git(args, Some(dir), GIT_QUERY) {
        Outcome::Success(o) => Some(o.stdout.trim().to_owned()),
        _ => None,
    }
}

/// An absolute, symlink-resolved path for a git-reported path relative to
/// `base`.
pub fn resolve(base: &Path, p: &str) -> PathBuf {
    let path = Path::new(p);
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        base.join(path)
    };
    std::fs::canonicalize(&abs).unwrap_or(abs)
}

/// True when `root` has no marker but keeps track records where the version 1
/// tool does (`docs/project/active-work/{tracks,recently_completed}`), and
/// none in foremAIn's own layout: the repo is read as version 1, for track
/// commands and guards alike, and nothing is written into it.
pub fn infers_v1(root: &Path) -> bool {
    let has_records = |tracker: &str| {
        ["tracks", "recently_completed"].iter().any(|sub| {
            std::fs::read_dir(root.join(tracker).join(sub)).is_ok_and(|d| {
                let names: Vec<String> = d
                    .flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect();
                foremain_core::marker::holds_track_records(names.iter().map(String::as_str))
            })
        })
    };
    // Records foremAIn already keeps in its own layout win.
    has_records(foremain_core::marker::v1_defaults::TRACKER_DIR)
        && !has_records(foremain_core::marker::v2_defaults::TRACKER_DIR)
}

impl Repo {
    /// Find the repo around `ctx.cwd` and read its marker.
    pub fn discover(ctx: &Ctx) -> Result<Self, RepoError> {
        let root = worktree_root(&ctx.cwd).ok_or_else(|| RepoError::NotARepo(ctx.cwd.clone()))?;
        let common_dir =
            git_out(&ctx.cwd, &["rev-parse", "--git-common-dir"]).map(|c| resolve(&ctx.cwd, &c));
        let main_root = common_dir
            .as_ref()
            .filter(|c| c.file_name().is_some_and(|n| n == ".git"))
            .and_then(|c| c.parent().map(Path::to_path_buf));
        let mut roots = vec![root.clone()];
        if let Some(m) = &main_root
            && std::fs::canonicalize(m).ok() != std::fs::canonicalize(&root).ok()
        {
            roots.push(m.clone());
        }
        for r in &roots {
            for (rel, v2) in [(MARKER_V2, true), (MARKER_V1, false)] {
                let path = r.join(rel);
                if !path.is_file() {
                    continue;
                }
                let text = std::fs::read_to_string(&path)
                    .map_err(|e| RepoError::Unreadable(path.clone(), e))?;
                let config = if v2 {
                    Effective::from_v2(&text)
                } else {
                    Effective::from_v1(&text)
                }
                .map_err(|e| RepoError::Marker(path.clone(), e))?;
                return Ok(Self {
                    root,
                    main_root,
                    common_dir,
                    config,
                    marker_path: Some(path),
                });
            }
        }
        let config = if infers_v1(&root) {
            // The repo has no marker but keeps its track records where the
            // version 1 tool does: read it as version 1, write nothing.
            Effective::inferred_v1()
        } else {
            Effective::defaults()
        };
        Ok(Self {
            root,
            main_root,
            common_dir,
            config,
            marker_path: None,
        })
    }

    /// The tracker directory, absolute.
    pub fn tracker_dir(&self) -> PathBuf {
        self.root.join(&self.config.tracker_dir)
    }

    /// A path relative to the current worktree's root, for messages.
    pub fn rel(&self, p: &Path) -> String {
        p.strip_prefix(&self.root)
            .unwrap_or(p)
            .display()
            .to_string()
    }
}
