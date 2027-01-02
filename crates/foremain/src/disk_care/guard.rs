//! What must hold before a folder is removed: everything in it belongs to
//! this user, nothing in it changed lately, and no git repository in it
//! holds work that exists nowhere else. Any doubt keeps the folder, with
//! the reason.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use foremain_git::{Outcome, git_isolated};

const GIT_TIMEOUT: Duration = Duration::from_secs(120);

/// Files git state leaves while an operation is half done.
const UNDER_WAY: &[(&str, &str)] = &[
    ("rebase-merge", "a rebase"),
    ("rebase-apply", "a rebase"),
    ("MERGE_HEAD", "a merge"),
    ("CHERRY_PICK_HEAD", "a cherry-pick"),
    ("REVERT_HEAD", "a revert"),
    ("BISECT_LOG", "a bisect"),
];

/// Ignored files a build or a package manager makes again.
const REBUILT: &[&str] = &[
    "target",
    "node_modules",
    "__pycache__",
    ".venv",
    "venv",
    "dist",
    "build",
    ".next",
    ".turbo",
    ".pytest_cache",
    ".mypy_cache",
    ".ruff_cache",
    ".DS_Store",
];

/// One folder, read once from top to bottom.
#[derive(Debug, Default, Clone)]
pub struct Survey {
    /// Bytes on disk; a hard link counts once.
    pub bytes: u64,
    /// The latest change of anything in it, Unix seconds.
    pub newest: i64,
    /// Work trees: folders with a `.git` entry.
    pub work_trees: Vec<PathBuf>,
    /// Git directories: a `HEAD` beside `objects` and `refs`.
    pub git_dirs: Vec<PathBuf>,
    /// The first reason found not to touch it.
    pub blocked: Option<String>,
}

/// Read `dir` (or one file) without following symbolic links. With `since`,
/// reading ends at the first thing changed after it.
pub fn survey(dir: &Path, since: Option<i64>) -> Survey {
    let mut s = Survey::default();
    let top = match fs::symlink_metadata(dir) {
        Ok(m) => m,
        Err(e) => {
            s.blocked = Some(format!("cannot read it: {e}"));
            return s;
        }
    };
    if top.file_type().is_symlink() {
        s.blocked = Some("it is a symbolic link".into());
        return s;
    }
    let uid = rustix::process::getuid().as_raw();
    let mut linked = BTreeSet::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(p) = stack.pop() {
        let m = match fs::symlink_metadata(&p) {
            Ok(m) => m,
            Err(e) => {
                block(&mut s, format!("cannot read {}: {e}", p.display()));
                continue;
            }
        };
        s.newest = s.newest.max(m.mtime());
        if since.is_some_and(|t| s.newest > t) {
            s.blocked = None;
            return s;
        }
        if m.uid() != uid {
            block(&mut s, format!("{} belongs to another user", p.display()));
        }
        if MetadataExt::dev(&m) != MetadataExt::dev(&top) {
            block(
                &mut s,
                format!("another disk is mounted at {}", p.display()),
            );
            continue;
        }
        if m.nlink() < 2 || m.is_dir() || linked.insert(m.ino()) {
            s.bytes += m.blocks() * 512;
        }
        if !m.is_dir() {
            continue;
        }
        let entries: Vec<PathBuf> =
            match fs::read_dir(&p).and_then(|rd| rd.map(|e| e.map(|e| e.path())).collect()) {
                Ok(v) => v,
                Err(e) => {
                    block(&mut s, format!("cannot read {}: {e}", p.display()));
                    continue;
                }
            };
        let has = |n: &str| entries.iter().any(|e| e.file_name() == Some(OsStr::new(n)));
        if has(".git") {
            s.work_trees.push(p.clone());
        }
        if has("HEAD") && has("objects") && has("refs") {
            s.git_dirs.push(p.clone());
        }
        if let Some(other) = [".hg", ".jj", ".svn"].into_iter().find(|n| has(n)) {
            block(
                &mut s,
                format!(
                    "{} is a {other} checkout, which is not checked",
                    p.display()
                ),
            );
        }
        stack.extend(entries);
    }
    s
}

fn block(s: &mut Survey, why: String) {
    s.blocked.get_or_insert(why);
}

fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let fixed = [
        "--no-optional-locks",
        "-c",
        "core.fsmonitor=false",
        "-c",
        "core.hooksPath=/dev/null",
        "-c",
        "core.quotePath=false",
    ];
    match git_isolated(fixed.iter().chain(args).copied(), Some(dir), GIT_TIMEOUT) {
        Outcome::Success(o) => Ok(o.stdout),
        o => Err(format!(
            "git {} in {}: {}",
            args.first().unwrap_or(&""),
            dir.display(),
            crate::tools::common::describe("git", &o)
        )),
    }
}

/// Why the git work under `root` would be lost with it, if any would.
/// `Err` when git could not say, which also keeps the folder.
pub fn unsaved(root: &Path, s: &Survey) -> Result<Option<String>, String> {
    for w in &s.work_trees {
        if let Some(why) = changes(w)? {
            return Ok(Some(format!("{}: {why}", w.display())));
        }
        // The commits of a work tree whose git directory is elsewhere: its
        // own HEAD may be on no branch.
        if let Some(why) = commits(root, w)? {
            return Ok(Some(format!("{}: {why}", w.display())));
        }
    }
    for g in &s.git_dirs {
        if let Some(why) = commits(root, g)? {
            return Ok(Some(format!("{}: {why}", g.display())));
        }
    }
    Ok(None)
}

/// Why removing `dir` would lose work, or that it cannot be told; `None`
/// when nothing in it would be missed.
pub fn holds_work(dir: &Path) -> Option<String> {
    let s = survey(dir, None);
    s.blocked
        .clone()
        .or_else(|| unsaved(dir, &s).unwrap_or_else(Some))
}

/// Changes in a work tree that no commit holds.
fn changes(w: &Path) -> Result<Option<String>, String> {
    let status = git(
        w,
        &[
            "status",
            "--porcelain",
            "--untracked-files=all",
            "--ignored=traditional",
            "--ignore-submodules=none",
        ],
    )?;
    let mut changed = 0;
    for l in status.lines() {
        match l.strip_prefix("!! ") {
            None => changed += 1,
            Some(p) if rebuilt(p) => {}
            Some(p) => {
                return Ok(Some(format!(
                    "{p} is ignored by git and is not known build output"
                )));
            }
        }
    }
    if changed > 0 {
        return Ok(Some(format!("{changed} uncommitted change(s)")));
    }
    // Files git was told not to compare: a change in one never shows above.
    // `S` (skip-worktree) is upper case, assume-unchanged lower.
    let hidden = git(w, &["ls-files", "-v"])?
        .lines()
        .any(|l| l.starts_with('S') || l.starts_with(|c: char| c.is_ascii_lowercase()));
    Ok(hidden.then(|| "files marked assume-unchanged or skip-worktree".into()))
}

fn rebuilt(ignored: &str) -> bool {
    let p = ignored.trim_matches('"').trim_end_matches('/');
    p.split('/').any(|c| REBUILT.contains(&c))
        || Path::new(p).extension().is_some_and(|e| e == "pyc")
}

/// Commits, stashes and half-done operations in the repository at `at` (a
/// work tree or a git directory) that no remote outside `root` holds.
fn commits(root: &Path, at: &Path) -> Result<Option<String>, String> {
    let git_dir = git(at, &["rev-parse", "--absolute-git-dir"])?;
    let git_dir = PathBuf::from(git_dir.trim_end_matches('\n'));
    for (file, what) in UNDER_WAY {
        if git_dir.join(file).exists() {
            return Ok(Some(format!("{what} is under way")));
        }
    }
    let common = git(
        at,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    if !Path::new(common.trim_end_matches('\n')).starts_with(root) {
        return linked(at);
    }
    if !git(at, &["for-each-ref", "refs/stash"])?.is_empty() {
        return Ok(Some("a stash".into()));
    }
    // A repository here can hold the history of a work tree elsewhere.
    for l in git(at, &["worktree", "list", "--porcelain"])?.lines() {
        if let Some(p) = l.strip_prefix("worktree ").map(Path::new)
            && git_dir.starts_with(root)
            && !p.starts_with(root)
            && p.exists()
        {
            return Ok(Some(format!("it is the repository of {}", p.display())));
        }
    }
    let mut args = vec!["rev-list".to_owned(), "--max-count=1".into()];
    args.extend(["--all".to_owned(), "--reflog".into()]);
    if git(at, &["rev-parse", "--verify", "HEAD"]).is_ok() {
        args.push("HEAD".into());
    }
    args.push("--not".into());
    for r in git(at, &["remote"])?.lines() {
        if remote_outlives(root, at, r)? {
            args.push(format!("--remotes={r}"));
        }
    }
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    missing(at, &args, "is on no remote")
}

/// A linked work tree whose repository is outside the folder: branches,
/// tags and stashes stay with that repository, and only commits its own
/// HEAD reached and nothing names would go.
fn linked(at: &Path) -> Result<Option<String>, String> {
    let past = git(at, &["log", "--walk-reflogs", "--format=%H", "HEAD"])?;
    let mut args = vec!["rev-list", "--max-count=1", "HEAD"];
    args.extend(past.split_whitespace().collect::<BTreeSet<_>>());
    args.extend(["--not", "--branches", "--tags", "--remotes"]);
    missing(at, &args, "is on no branch and no remote")
}

fn missing(at: &Path, args: &[&str], what: &str) -> Result<Option<String>, String> {
    let missing = git(at, args)?;
    Ok((!missing.trim().is_empty())
        .then(|| format!("commit {} {what}", missing.trim().get(..12).unwrap_or(""))))
}

/// The remote is still there once `root` is gone: a network address, or a
/// folder that exists outside it.
fn remote_outlives(root: &Path, at: &Path, remote: &str) -> Result<bool, String> {
    let url = git(at, &["remote", "get-url", remote])?;
    let url = url.trim();
    let path = match url.strip_prefix("file://") {
        Some(p) => p,
        // `host:path` and `scheme://` are network addresses.
        None if url.contains(':') => return Ok(true),
        None => url,
    };
    Ok(fs::canonicalize(at.join(path)).is_ok_and(|p| !p.starts_with(root)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    struct Repo {
        _tmp: tempfile::TempDir,
        root: PathBuf,
    }

    fn sh(dir: &Path, args: &[&str]) {
        let o = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .current_dir(dir)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .output()
            .unwrap();
        assert!(o.status.success(), "git {args:?}: {o:?}");
    }

    /// `scratch/work`, a clone of `origin` with one pushed commit.
    fn pushed() -> (Repo, PathBuf, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(tmp.path()).unwrap();
        let scratch = root.join("scratch");
        let work = scratch.join("deep/work");
        fs::create_dir_all(&scratch).unwrap();
        sh(&root, &["init", "-q", "--bare", "origin"]);
        let origin = root.join("origin");
        sh(
            &root,
            &[
                "clone",
                "-q",
                origin.to_str().unwrap(),
                work.to_str().unwrap(),
            ],
        );
        fs::write(work.join("a"), "a").unwrap();
        fs::write(work.join(".gitignore"), "target\n.env\n").unwrap();
        sh(&work, &["add", "."]);
        sh(&work, &["commit", "-qm", "a"]);
        sh(&work, &["push", "-q", "origin", "HEAD:main"]);
        sh(&work, &["fetch", "-q"]);
        (Repo { _tmp: tmp, root }, scratch, work)
    }

    fn why(dir: &Path) -> Option<String> {
        unsaved(dir, &survey(dir, None)).unwrap()
    }

    #[test]
    fn a_clone_with_everything_pushed_holds_nothing() {
        let (_r, scratch, work) = pushed();
        fs::create_dir(work.join("target")).unwrap();
        fs::write(work.join("target/o"), "x").unwrap();
        assert_eq!(why(&scratch), None);
    }

    #[test]
    fn an_unpushed_commit_keeps_it() {
        let (_r, scratch, work) = pushed();
        sh(&work, &["commit", "-q", "--allow-empty", "-m", "b"]);
        assert!(why(&scratch).unwrap().contains("is on no remote"));
    }

    #[test]
    fn a_commit_on_another_branch_or_only_in_the_reflog_keeps_it() {
        let (_r, scratch, work) = pushed();
        sh(&work, &["checkout", "-q", "--detach"]);
        sh(&work, &["commit", "-q", "--allow-empty", "-m", "b"]);
        sh(&work, &["checkout", "-q", "-"]);
        assert!(why(&scratch).unwrap().contains("is on no remote"));
    }

    #[test]
    fn changed_untracked_stashed_and_ignored_files_keep_it() {
        let (_r, scratch, work) = pushed();
        fs::write(work.join("new"), "x").unwrap();
        assert!(why(&scratch).unwrap().contains("1 uncommitted"));
        fs::remove_file(work.join("new")).unwrap();
        fs::write(work.join(".env"), "x").unwrap();
        assert!(why(&scratch).unwrap().contains(".env is ignored"));
        fs::remove_file(work.join(".env")).unwrap();
        fs::write(work.join("a"), "changed").unwrap();
        assert!(why(&scratch).unwrap().contains("1 uncommitted"));
        sh(&work, &["stash", "-q"]);
        assert!(why(&scratch).unwrap().contains("a stash"));
    }

    #[test]
    fn a_change_git_was_told_to_ignore_keeps_it() {
        let (_r, scratch, work) = pushed();
        sh(&work, &["update-index", "--assume-unchanged", "a"]);
        fs::write(work.join("a"), "changed").unwrap();
        assert!(why(&scratch).unwrap().contains("assume-unchanged"));
    }

    #[test]
    fn a_remote_inside_the_same_folder_or_gone_does_not_count() {
        let (r, _scratch, _work) = pushed();
        assert!(why(&r.root).unwrap().contains("is on no remote"));
        let (r, scratch, _work) = pushed();
        fs::remove_dir_all(r.root.join("origin")).unwrap();
        assert!(why(&scratch).unwrap().contains("is on no remote"));
    }

    #[test]
    fn a_repository_with_no_remote_or_a_worktree_elsewhere_is_kept() {
        let (r, scratch, work) = pushed();
        let out = r.root.join("outside");
        sh(
            &work,
            &["worktree", "add", "-q", "--detach", out.to_str().unwrap()],
        );
        assert!(why(&scratch).unwrap().contains("it is the repository of"));
        sh(&work, &["worktree", "remove", out.to_str().unwrap()]);
        assert_eq!(why(&scratch), None);
        sh(&work, &["remote", "remove", "origin"]);
        assert!(why(&scratch).unwrap().contains("is on no remote"));
    }

    #[test]
    fn a_linked_work_tree_is_kept_only_for_what_it_alone_holds() {
        let (r, _scratch, work) = pushed();
        sh(&work, &["branch", "local"]);
        sh(&work, &["commit", "-q", "--allow-empty", "-m", "b"]);
        let tree = r.root.join("tree");
        sh(
            &work,
            &["worktree", "add", "-q", tree.to_str().unwrap(), "local"],
        );
        assert_eq!(why(&tree), None);
        sh(&tree, &["checkout", "-q", "--detach"]);
        sh(&tree, &["commit", "-q", "--allow-empty", "-m", "c"]);
        assert!(why(&tree).unwrap().contains("is on no branch"));
    }

    #[test]
    fn removal_at_session_end_keeps_unpushed_work() {
        let (r, scratch, work) = pushed();
        let end = || crate::tools::scratch::remove_own(&r.root, "deep", "scratch");
        sh(&work, &["commit", "-q", "--allow-empty", "-m", "b"]);
        assert!(end().unwrap_err().contains("is on no remote"));
        assert!(work.exists());
        sh(&work, &["push", "-q", "origin", "HEAD:main"]);
        assert_eq!(end(), Ok(true));
        assert!(scratch.exists() && !work.exists());
    }

    #[test]
    fn a_bare_repository_is_checked_too() {
        let (r, _scratch, _work) = pushed();
        assert!(
            why(&r.root.join("origin"))
                .unwrap()
                .contains("is on no remote")
        );
    }

    #[test]
    fn a_repository_git_cannot_read_is_an_error_not_a_clean_answer() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join(".git"), "gitdir: /no/such/place\n").unwrap();
        assert!(unsaved(tmp.path(), &survey(tmp.path(), None)).is_err());
    }

    #[test]
    fn a_survey_sizes_dates_and_blocks() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join("f"), vec![1; 100_000]).unwrap();
        fs::hard_link(tmp.path().join("f"), tmp.path().join("g")).unwrap();
        let s = survey(tmp.path(), None);
        assert!((100_000..180_000).contains(&s.bytes), "{}", s.bytes);
        assert!(s.newest > 0 && s.blocked.is_none());
        let link = tmp.path().join("l");
        std::os::unix::fs::symlink("/", &link).unwrap();
        assert!(survey(&link, None).blocked.is_some());
        assert!(
            survey(tmp.path(), None).blocked.is_none(),
            "a link inside is not followed"
        );
    }
}
