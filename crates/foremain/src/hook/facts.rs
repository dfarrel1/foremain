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
    /// This work tree's own git directory (`git rev-parse --git-dir`).
    pub git_dir: PathBuf,
}

impl Tree {
    /// The current branch's short name, `None` when detached or unknown.
    /// Read from `HEAD` in the git directory; git is asked only when the
    /// file does not say (a reftable repository).
    pub fn branch(&self) -> Option<String> {
        match head(&self.git_dir) {
            Head::Branch(b) => Some(b),
            Head::Detached => None,
            Head::Unknown => branch(&self.toplevel),
        }
    }
}

/// What `<git_dir>/HEAD` says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Head {
    /// On this branch.
    Branch(String),
    /// Detached at a commit.
    Detached,
    /// The file does not say (missing, or a reftable placeholder).
    Unknown,
}

/// Read `<git_dir>/HEAD`.
pub fn head(git_dir: &Path) -> Head {
    let Ok(text) = std::fs::read_to_string(git_dir.join("HEAD")) else {
        return Head::Unknown;
    };
    let text = text.trim();
    if let Some(r) = text.strip_prefix("ref: ") {
        return match r.strip_prefix("refs/heads/") {
            // A reftable repository keeps a placeholder here.
            Some(b) if !b.is_empty() && b != ".invalid" => Head::Branch(b.to_owned()),
            _ => Head::Unknown,
        };
    }
    if (text.len() == 40 || text.len() == 64) && text.bytes().all(|c| c.is_ascii_hexdigit()) {
        Head::Detached
    } else {
        Head::Unknown
    }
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
            "--git-dir",
        ],
    )?;
    let mut lines = out.lines();
    let top = PathBuf::from(lines.next()?.trim());
    let common = canonical(Path::new(lines.next()?.trim()));
    let git_dir = PathBuf::from(lines.next()?.trim());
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
        git_dir,
    })
}

/// [`Facts`] backed by `git` and the filesystem, with answers cached for one
/// hook run.
#[derive(Debug, Default)]
pub struct GitFacts {
    kinds: RefCell<HashMap<String, WorktreeKind>>,
}

impl Facts for GitFacts {
    fn exists(&self, path: &str) -> bool {
        Path::new(path).symlink_metadata().is_ok()
    }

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
    // No marker, but version 1 track records: the version 1 defaults apply,
    // guards included (main checkout read-only), exactly as an empty
    // version 1 marker would give.
    for d in dirs {
        if crate::repo::infers_v1(d) {
            let mut keys = MarkerKeys::parse("", MarkerVersion::V1);
            keys.inferred = true;
            let p = d.join(foremain_core::marker::v1_defaults::TRACKER_DIR);
            return Some((p, MarkerVersion::V1, keys));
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

/// True when `program` is an executable file in one of `path`'s
/// directories: a file check, not a process.
pub fn on_path(program: &str, path: Option<&str>) -> bool {
    std::env::split_paths(path.unwrap_or_default()).any(|d| {
        std::fs::metadata(d.join(program)).is_ok_and(|m| {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                m.is_file() && m.permissions().mode() & 0o111 != 0
            }
            #[cfg(not(unix))]
            {
                m.is_file()
            }
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn head_says_branch_detached_or_cannot_tell() {
        let t = tempfile::tempdir().unwrap();
        let read = |s: &str| {
            std::fs::write(t.path().join("HEAD"), s).unwrap();
            head(t.path())
        };
        assert_eq!(
            read("ref: refs/heads/track/x\n"),
            Head::Branch("track/x".into())
        );
        assert_eq!(read(&format!("{}\n", "a".repeat(40))), Head::Detached);
        assert_eq!(read("ref: refs/heads/.invalid\n"), Head::Unknown);
        assert_eq!(read("ref: refs/remotes/origin/main\n"), Head::Unknown);
        assert_eq!(read("garbage"), Head::Unknown);
        assert_eq!(head(&t.path().join("missing")), Head::Unknown);
    }

    #[cfg(unix)]
    #[test]
    fn on_path_finds_executables_only() {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("tool");
        std::fs::write(&p, "#!/bin/sh\n").unwrap();
        let path = format!("/nonexistent:{}", t.path().display());
        assert!(!on_path("tool", Some(&path)), "not executable");
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(on_path("tool", Some(&path)));
        assert!(!on_path("other", Some(&path)));
        assert!(!on_path("tool", None));
    }
}
