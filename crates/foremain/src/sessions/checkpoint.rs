//! `foremain sessions checkpoint` and the keeper's checkpoint pass (design
//! 36.4): push each ledger session's uncommitted work and unpushed commits
//! to `refs/foremain/wip/<session>` without touching its branch, its index
//! or its working tree.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::time::Duration;

use foremain_core::continuity::{self, Entry, EntryState};
use foremain_core::session_view::clip;
use serde::{Deserialize, Serialize};

use super::ctx::Ctx;
use super::ledger::{git_out, load_all};
use crate::hook::state;

const GIT: Duration = Duration::from_secs(60);
const PUSH: Duration = Duration::from_secs(180);

/// Untracked files larger than this are left out of a checkpoint.
pub const MAX_FILE_BYTES: u64 = 10 * 1024 * 1024;

/// True when an untracked file's name says it may hold a credential; such
/// files are never pushed.
pub fn looks_secret(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    name == ".env"
        || name.starts_with(".env.")
        || name.starts_with("id_rsa")
        || name.starts_with("id_ed25519")
        || name.starts_with("id_ecdsa")
        || name.contains("credential")
        || name.contains("secret")
        || name.contains("token")
        || [
            ".pem", ".key", ".p12", ".pfx", ".tfstate", ".kdbx", ".age", ".gpg",
        ]
        .iter()
        .any(|x| name.ends_with(x))
}

/// What the last checkpoint of a session pushed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Last {
    /// The `HEAD` it was made on.
    pub head: String,
    /// The tree it holds.
    pub tree: String,
    /// The checkpoint commit.
    pub commit: String,
    /// Pushed to `origin`.
    pub pushed: bool,
    /// When (RFC 3339).
    pub at: String,
}

fn last_path(ctx: &Ctx) -> std::path::PathBuf {
    ctx.state.join("continuity/checkpoints.json")
}

fn read_last(ctx: &Ctx) -> BTreeMap<String, Last> {
    fs::read_to_string(last_path(ctx))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn git_env(
    dir: &Path,
    args: &[&str],
    index: Option<&Path>,
    timeout: Duration,
) -> Result<String, String> {
    let mut c = foremain_git::Cmd::new("git")
        .args(args)
        .dir(Some(dir))
        .timeout(timeout);
    if let Some(i) = index {
        c = c.env("GIT_INDEX_FILE", i);
    }
    match c.run() {
        foremain_git::Outcome::Success(o) => Ok(o.stdout),
        other => Err(crate::tools::common::describe(
            &format!("git {}", args.first().unwrap_or(&"")),
            &other,
        )),
    }
}

/// The outcome for one folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Nothing uncommitted and nothing unpushed.
    Clean,
    /// The same as the last checkpoint.
    Unchanged,
    /// A checkpoint was made (and pushed when `pushed`).
    Made {
        /// The commit.
        commit: String,
        /// Pushed to `origin`.
        pushed: bool,
        /// Files left out (too large, or named like a credential).
        left_out: Vec<String>,
        /// Why the push failed, when it did.
        push_error: Option<String>,
    },
}

/// Make a checkpoint of `dir` for `sid`: a commit of the whole working tree
/// (tracked changes and untracked files, ignored files left out) built in a
/// temporary index, with `HEAD` as its parent, stored at the session's ref
/// locally and pushed to `origin` when `push`.
#[allow(clippy::too_many_lines)]
pub fn checkpoint_dir(
    dir: &Path,
    sid: &str,
    last: Option<&Last>,
    push: bool,
    tmp: &Path,
) -> Result<(Outcome, Option<Last>), String> {
    let head = git_out(dir, &["rev-parse", "HEAD"]).ok_or("no commit checked out")?;
    let status = git_env(
        dir,
        &["status", "--porcelain", "--untracked-files=all"],
        None,
        GIT,
    )?;
    let unpushed: u64 = git_out(dir, &["rev-list", "--count", "HEAD", "--not", "--remotes"])
        .and_then(|n| n.parse().ok())
        .unwrap_or(0);
    if status.trim().is_empty() && unpushed == 0 {
        return Ok((Outcome::Clean, None));
    }
    fs::create_dir_all(tmp).map_err(|e| e.to_string())?;
    let index = tmp.join(format!(
        "index-{}",
        continuity::wip_ref(sid).rsplit('/').next().unwrap_or("x")
    ));
    let _ = fs::remove_file(&index);
    git_env(dir, &["read-tree", "HEAD"], Some(&index), GIT)?;
    git_env(dir, &["add", "-u", "--", "."], Some(&index), GIT)?;
    let others = git_env(
        dir,
        &["ls-files", "-z", "--others", "--exclude-standard"],
        Some(&index),
        GIT,
    )?;
    let mut add: Vec<String> = Vec::new();
    let mut left_out: Vec<String> = Vec::new();
    for f in others.split('\0').filter(|f| !f.is_empty()) {
        let size = fs::symlink_metadata(dir.join(f)).map_or(0, |m| m.len());
        if size > MAX_FILE_BYTES || looks_secret(f) {
            left_out.push(f.to_owned());
        } else {
            add.push(f.to_owned());
        }
    }
    for chunk in add.chunks(200) {
        let mut args = vec!["add", "--"];
        args.extend(chunk.iter().map(String::as_str));
        git_env(dir, &args, Some(&index), GIT)?;
    }
    let tree = git_env(dir, &["write-tree"], Some(&index), GIT)?
        .trim()
        .to_owned();
    let _ = fs::remove_file(&index);
    if let Some(l) = last
        && l.head == head
        && l.tree == tree
        && (l.pushed || !push)
    {
        return Ok((Outcome::Unchanged, None));
    }
    let msg = format!(
        "foremain checkpoint of session {sid}\n\nThe working tree on top of {head}; see design 36.4."
    );
    // A computer with no git identity still gets its checkpoints.
    let mut args: Vec<&str> = Vec::new();
    if git_env(dir, &["var", "GIT_COMMITTER_IDENT"], None, GIT).is_err() {
        args.extend([
            "-c",
            "user.name=foremain checkpoint",
            "-c",
            "user.email=checkpoint@foremain.invalid", // no-personal: allow (a placeholder identity)
        ]);
    }
    args.extend(["commit-tree", &tree, "-p", &head, "-m", &msg]);
    let commit = git_env(dir, &args, None, GIT)?.trim().to_owned();
    let r = continuity::wip_ref(sid);
    git_env(dir, &["update-ref", &r, &commit], None, GIT)?;
    let mut push_error = None;
    let pushed = push && {
        match git_env(
            dir,
            &["push", "--quiet", "origin", &format!("+{commit}:{r}")],
            None,
            PUSH,
        ) {
            Ok(_) => true,
            Err(e) => {
                push_error = Some(e);
                false
            }
        }
    };
    Ok((
        Outcome::Made {
            commit: commit.clone(),
            pushed,
            left_out,
            push_error,
        },
        Some(Last {
            head,
            tree,
            commit,
            pushed,
            at: String::new(),
        }),
    ))
}

/// Checkpoint every active entry of this computer (or `only`); one line
/// each. Folders shared by several sessions are checkpointed once, under
/// the first session's ref. Returns the lines and the number that failed.
pub fn run(ctx: &Ctx, only: &[String], push: bool) -> (Vec<String>, usize) {
    let mut lines: Vec<String> = Vec::new();
    let mut last = read_last(ctx);
    let mut done: BTreeMap<String, String> = BTreeMap::new();
    let tmp = ctx.state.join("continuity/tmp");
    let mut failed = 0;
    let mut entries: Vec<Entry> = load_all(ctx)
        .into_iter()
        .filter(|e| e.state == EntryState::Active && e.machine == ctx.machine)
        .filter(|e| only.is_empty() || only.iter().any(|p| e.session_id.starts_with(p.as_str())))
        .collect();
    entries.sort_by(|a, b| a.role.cmp(&b.role).then(a.session_id.cmp(&b.session_id)));
    for e in entries {
        let dir = Path::new(&e.cwd);
        let sid8 = clip(&e.session_id, 8).to_owned();
        if !dir.is_dir() {
            lines.push(format!("gone    {sid8}  {}", e.cwd));
            continue;
        }
        let Some(top) = git_out(dir, &["rev-parse", "--show-toplevel"]) else {
            continue;
        };
        if let Some(first) = done.get(&top) {
            lines.push(format!("shared  {sid8}  {top} (checkpointed with {first})"));
            continue;
        }
        done.insert(top.clone(), sid8.clone());
        match checkpoint_dir(
            Path::new(&top),
            &e.session_id,
            last.get(&e.session_id),
            push,
            &tmp,
        ) {
            Ok((Outcome::Clean, _)) => lines.push(format!("clean   {sid8}  {top}")),
            Ok((Outcome::Unchanged, _)) => lines.push(format!("same    {sid8}  {top}")),
            Ok((
                Outcome::Made {
                    commit,
                    pushed,
                    left_out,
                    push_error,
                },
                rec,
            )) => {
                lines.push(format!(
                    "saved   {sid8}  {top}  {} {}{}",
                    clip(&commit, 10),
                    if pushed {
                        format!("pushed to {}", continuity::wip_ref(&e.session_id))
                    } else {
                        format!("kept locally at {}", continuity::wip_ref(&e.session_id))
                    },
                    if left_out.is_empty() {
                        String::new()
                    } else {
                        format!(
                            "; left out {}: {}",
                            left_out.len(),
                            clip(&left_out.join(", "), 160)
                        )
                    }
                ));
                if let Some(pe) = push_error {
                    lines.push(format!(
                        "        push failed: {}",
                        clip(&pe.replace('\n', " "), 200)
                    ));
                    failed += 1;
                }
                if let Some(mut r) = rec {
                    r.at = foremain_core::session::rfc3339(ctx.now);
                    last.insert(e.session_id.clone(), r);
                }
            }
            Err(x) => {
                lines.push(format!(
                    "FAILED  {sid8}  {top}: {}",
                    clip(&x.replace('\n', " "), 200)
                ));
                failed += 1;
            }
        }
    }
    if let Ok(t) = serde_json::to_vec_pretty(&last) {
        let _ = state::write_private(&last_path(ctx), &t);
    }
    (lines, failed)
}

/// The keeper's pass (design 36.4): with `sessions.checkpoint: true`,
/// checkpoint and push every 15 minutes.
pub fn keeper_pass(ctx: &Ctx, last: &mut Option<std::time::Instant>) -> Option<Vec<String>> {
    if !ctx.config.checkpoint || last.is_some_and(|t| t.elapsed() < Duration::from_mins(15)) {
        return None;
    }
    *last = Some(std::time::Instant::now());
    let (lines, _) = run(ctx, &[], true);
    Some(
        lines
            .into_iter()
            .filter(|l| !l.starts_with("clean") && !l.starts_with("same"))
            .map(|l| format!("checkpoint: {l}"))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn g(dir: &Path, args: &[&str]) -> String {
        let o = Command::new("git")
            .args(args)
            .current_dir(dir)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .output()
            .unwrap();
        assert!(
            o.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8_lossy(&o.stdout).trim().to_owned()
    }

    #[test]
    fn secrets_and_keys_are_never_pushed() {
        for s in [
            ".env",
            "a/.env.production",
            "id_ed25519",
            "deploy.pem",
            "x/api_token.txt",
            "tf.tfstate",
        ] {
            assert!(looks_secret(s), "{s}");
        }
        for s in ["src/main.rs", "README.md", "envelope.rs"] {
            assert!(!looks_secret(s), "{s}");
        }
    }

    #[test]
    fn a_checkpoint_holds_the_working_tree_and_leaves_branch_index_and_files_alone() {
        let t = tempfile::tempdir().unwrap();
        let remote = t.path().join("remote.git");
        let w = t.path().join("w");
        fs::create_dir_all(&w).unwrap();
        g(
            t.path(),
            &["init", "-q", "--bare", remote.to_str().unwrap()],
        );
        g(&w, &["init", "-q", "-b", "main"]);
        g(&w, &["remote", "add", "origin", remote.to_str().unwrap()]);
        fs::write(w.join(".gitignore"), "target/\n").unwrap();
        fs::write(w.join("a"), "1").unwrap();
        g(&w, &["add", "."]);
        g(&w, &["commit", "-qm", "one"]);
        g(&w, &["push", "-q", "origin", "main"]);
        let tmp = t.path().join("tmp");
        // Clean: nothing to do.
        let (o, _) = checkpoint_dir(&w, "s1", None, true, &tmp).unwrap();
        assert_eq!(o, Outcome::Clean);
        // Edits, a staged file, an untracked file, an ignored file, a key.
        fs::write(w.join("a"), "2").unwrap();
        fs::write(w.join("staged"), "s").unwrap();
        g(&w, &["add", "staged"]);
        fs::write(w.join("new"), "n").unwrap();
        fs::create_dir_all(w.join("target")).unwrap();
        fs::write(w.join("target/big"), "ignored").unwrap();
        fs::write(w.join("id_ed25519"), "KEY").unwrap();
        let status_before = g(&w, &["status", "--porcelain"]);
        let head_before = g(&w, &["rev-parse", "HEAD"]);
        let (o, last) = checkpoint_dir(&w, "s1", None, true, &tmp).unwrap();
        let Outcome::Made {
            commit,
            pushed,
            left_out,
            push_error,
        } = o
        else {
            panic!("{o:?}")
        };
        assert!(pushed, "{push_error:?}");
        assert_eq!(left_out, ["id_ed25519"]);
        // Branch, index and working tree untouched.
        assert_eq!(g(&w, &["rev-parse", "HEAD"]), head_before);
        assert_eq!(g(&w, &["status", "--porcelain"]), status_before);
        // The checkpoint is on the remote, on top of HEAD, with the work.
        let on_remote = g(&remote, &["rev-parse", "refs/foremain/wip/s1"]);
        assert_eq!(on_remote, commit);
        assert_eq!(g(&w, &["rev-parse", &format!("{commit}^")]), head_before);
        assert_eq!(g(&w, &["show", &format!("{commit}:a")]), "2");
        assert_eq!(g(&w, &["show", &format!("{commit}:new")]), "n");
        assert_eq!(g(&w, &["show", &format!("{commit}:staged")]), "s");
        let files = g(&w, &["ls-tree", "-r", "--name-only", &commit]);
        assert!(
            !files.contains("target/big") && !files.contains("id_ed25519"),
            "{files}"
        );
        // Unchanged since: nothing new.
        let (o, _) = checkpoint_dir(&w, "s1", last.as_ref(), true, &tmp).unwrap();
        assert_eq!(o, Outcome::Unchanged);
    }

    #[test]
    fn unpushed_commits_alone_are_checkpointed() {
        let t = tempfile::tempdir().unwrap();
        let remote = t.path().join("remote.git");
        let w = t.path().join("w");
        fs::create_dir_all(&w).unwrap();
        g(
            t.path(),
            &["init", "-q", "--bare", remote.to_str().unwrap()],
        );
        g(&w, &["init", "-q", "-b", "main"]);
        g(&w, &["remote", "add", "origin", remote.to_str().unwrap()]);
        fs::write(w.join("a"), "1").unwrap();
        g(&w, &["add", "."]);
        g(&w, &["commit", "-qm", "one"]);
        g(&w, &["push", "-q", "origin", "main"]);
        fs::write(w.join("a"), "2").unwrap();
        g(&w, &["commit", "-qam", "two, not pushed"]);
        let (o, _) = checkpoint_dir(&w, "s2", None, true, &t.path().join("tmp")).unwrap();
        assert!(matches!(o, Outcome::Made { pushed: true, .. }), "{o:?}");
        let c = g(&remote, &["rev-parse", "refs/foremain/wip/s2^"]);
        assert_eq!(c, g(&w, &["rev-parse", "HEAD"]));
    }
}
