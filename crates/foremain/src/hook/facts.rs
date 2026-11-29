//! Facts about the repo and the filesystem, gathered with the user's `git`
//! for the core's guards and handlers.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use foremain_core::guard::{Facts, WorktreeKind};
use foremain_core::marker_keys::{MarkerKeys, MarkerVersion};
use foremain_git::Outcome;

/// Every git call a hook makes is bounded by this.
pub const GIT_TIMEOUT: Duration = Duration::from_secs(3);

/// Largest message file the agent-reference guard reads.
const MAX_MESSAGE_FILE: u64 = 1024 * 1024;

fn git_out(dir: &Path, args: &[&str]) -> Option<String> {
    git_out_with("git", dir, args)
}

fn git_out_with(program: &str, dir: &Path, args: &[&str]) -> Option<String> {
    match foremain_git::run(program, args, Some(dir), GIT_TIMEOUT) {
        Outcome::Success(o) => Some(o.stdout),
        _ => None,
    }
}

fn canonical(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

/// A work tree's top directory and its repository's main worktree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tree {
    /// `git rev-parse --show-toplevel`.
    pub toplevel: PathBuf,
    /// The main worktree: the parent of the common git directory.
    pub main: PathBuf,
}

/// The work tree `dir` is in, or `None` (not a repo, git missing, timeout).
pub fn tree_of(dir: &Path) -> Option<Tree> {
    tree_of_with("git", dir)
}

/// [`tree_of`] with a named `git` program (the shim passes the real git, so
/// it never calls itself).
pub fn tree_of_with(program: &str, dir: &Path) -> Option<Tree> {
    if !dir.is_dir() {
        return None;
    }
    let out = git_out_with(
        program,
        dir,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--show-toplevel",
            "--git-common-dir",
        ],
    )?;
    let mut lines = out.lines();
    let top = PathBuf::from(lines.next()?.trim());
    let common = canonical(Path::new(lines.next()?.trim()));
    let main = if common.file_name().is_some_and(|n| n == ".git") {
        common
            .parent()
            .map_or_else(|| top.clone(), Path::to_path_buf)
    } else {
        // A bare repository or a separate git dir: treat the work tree as
        // its own main worktree.
        top.clone()
    };
    Some(Tree {
        toplevel: canonical(&top),
        main: canonical(&main),
    })
}

/// [`Facts`] backed by `git` and the filesystem, with answers cached for one
/// hook run.
#[derive(Debug, Default)]
pub struct GitFacts {
    kinds: RefCell<HashMap<String, WorktreeKind>>,
}

impl Facts for GitFacts {
    fn worktree_kind(&self, path: &str) -> WorktreeKind {
        if let Some(k) = self.kinds.borrow().get(path) {
            return *k;
        }
        let kind = match tree_of(Path::new(path)) {
            None => WorktreeKind::NotWorktree,
            Some(t) if t.toplevel != t.main => WorktreeKind::Linked,
            Some(_) => WorktreeKind::Main,
        };
        self.kinds.borrow_mut().insert(path.to_owned(), kind);
        kind
    }

    fn read_text(&self, path: &str) -> Option<String> {
        let meta = std::fs::metadata(path).ok()?;
        if !meta.is_file() || meta.len() > MAX_MESSAGE_FILE {
            return None;
        }
        std::fs::read_to_string(path).ok()
    }
}

/// The marker a repo carries, from the first of `dirs` that has one
/// (version 2 before version 1 in each).
pub fn find_marker(dirs: &[&Path]) -> Option<(PathBuf, MarkerVersion, MarkerKeys)> {
    for d in dirs {
        for v in [MarkerVersion::V2, MarkerVersion::V1] {
            let p = d.join(v.rel_path());
            if let Ok(text) = std::fs::read_to_string(&p) {
                let keys = MarkerKeys::parse(&text, v);
                return Some((p, v, keys));
            }
        }
    }
    None
}

/// The current branch's short name, `None` when detached or unknown.
pub fn branch(dir: &Path) -> Option<String> {
    git_out(dir, &["symbolic-ref", "--short", "-q", "HEAD"])
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

/// True when tracked files differ from HEAD (staged or not). Unknown counts
/// as clean, so a failed probe never produces a nudge.
pub fn dirty(dir: &Path) -> bool {
    git_out(dir, &["status", "--porcelain", "--untracked-files=no"])
        .is_some_and(|s| !s.trim().is_empty())
}

/// Unix time of the last handoff baton commit on HEAD (`wip(<track>):
/// handoff baton`).
pub fn last_baton(dir: &Path, track: &str) -> Option<i64> {
    let grep = format!("wip({track}): handoff baton");
    git_out(dir, &["log", "-1", "--format=%ct", "-F", "--grep", &grep])
        .and_then(|s| s.trim().parse().ok())
}
