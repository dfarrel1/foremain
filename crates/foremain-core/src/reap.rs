//! `foremain worktree reap` decisions (design 13.2).
//!
//! foremAIn deletes only what it can prove is safe to delete, and holds
//! everything else:
//!
//! - unknown merge state (no remote, no trunk ref, failed fetch, `git cherry`
//!   error) is HOLD, never reap;
//! - any change holds: tracked edits, untracked files, and gitignored files
//!   (unless the person says those are build output);
//! - a branch is deleted with `git branch -d`; `-D` only after a merged pull
//!   request whose head is the branch tip was proven through `gh`;
//! - idle age is the newest file mtime in the worktree.
//!
//! The CLI gathers every fact; [`decide`] turns them into one plan row.

use serde::Serialize;

use crate::git_text::StatusSummary;

/// How many held files a reason lists by name.
const LIST_FILES: usize = 3;

/// Whether a branch's work is in a remote trunk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MergeState {
    /// Proven merged.
    Merged {
        /// The proof, in words (`every commit's patch is in origin/main`).
        how: String,
        /// The merged pull request whose head is the branch tip, when that
        /// was the proof.
        pr: Option<u64>,
    },
    /// Proven not merged: `commits` patches are not in `against`.
    Unmerged {
        /// Commits whose patch is not in the trunk.
        commits: usize,
        /// The trunk compared against (`origin/main`).
        against: String,
    },
    /// Could not be established.
    Unknown {
        /// Why (`no remote`, `fetch of origin/main failed`).
        why: String,
    },
}

/// The branch is also on a remote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteCopy {
    /// `origin/track/x`.
    pub remote_ref: String,
    /// Local commits not on that remote branch.
    pub ahead: usize,
}

/// Everything known about one linked worktree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeFacts {
    /// Absolute path.
    pub path: String,
    /// Branch, `None` when detached.
    pub branch: Option<String>,
    /// Commit checked out.
    pub head: Option<String>,
    /// The command was run from inside this worktree.
    pub contains_cwd: bool,
    /// The directory exists.
    pub exists: bool,
    /// `Some(reason)` when `git worktree lock`ed.
    pub locked: Option<String>,
    /// Running processes whose current directory is inside, or why that
    /// could not be checked.
    pub processes: Result<Vec<String>, String>,
    /// `git status`, or why it failed.
    pub status: Result<StatusSummary, String>,
    /// Merge state of the branch, or of the detached commit.
    pub merge: MergeState,
    /// An open pull request from this branch (only looked up on request).
    pub open_pr: Option<u64>,
    /// The branch on a remote, the closest copy.
    pub remote_copy: Option<RemoteCopy>,
    /// Whole days since the newest file in the worktree changed; `None` when
    /// unknown.
    pub idle_days: Option<u64>,
}

/// Choices the person made on the command line.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReapOptions {
    /// Gitignored files do not hold a worktree.
    pub allow_ignored: bool,
    /// Remove a clean worktree whose branch is unmerged but fully pushed,
    /// once idle longer than this; the branch is kept.
    pub idle_days: Option<u64>,
}

/// What `--apply` does with a worktree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Action {
    /// Remove the worktree; delete the branch as [`BranchDelete`] says.
    Reap,
    /// Remove the clean worktree, keep the branch (it is on a remote).
    Reclaim,
    /// Retained: something exists only here, or a fact is unknown.
    Hold,
    /// Never touched: in use, the current directory, an open pull request.
    Keep,
}

impl Action {
    /// The word printed in the plan.
    pub fn label(self) -> &'static str {
        match self {
            Self::Reap => "REAP",
            Self::Reclaim => "RECLAIM",
            Self::Hold => "HOLD",
            Self::Keep => "KEEP",
        }
    }
}

/// How the branch of a reaped worktree is deleted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case", tag = "mode")]
pub enum BranchDelete {
    /// Kept.
    None,
    /// `git branch -d`: deleted only when git itself agrees it is merged.
    Safe,
    /// `git branch -D`: a merged pull request with this exact tip was proven.
    Force {
        /// That pull request.
        pr: u64,
    },
}

/// One row of the plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PlanRow {
    /// What `--apply` does.
    pub action: Action,
    /// Branch, or `(detached <sha>)`.
    pub label: String,
    /// The branch name when there is one.
    pub branch: Option<String>,
    /// Worktree path.
    pub path: String,
    /// Why, in words, with the next step when held.
    pub reason: String,
    /// Branch deletion after a reap.
    pub branch_delete: BranchDelete,
    /// The directory is already gone (only the admin entry is pruned).
    pub dir_gone: bool,
}

fn label(f: &WorktreeFacts) -> String {
    match (&f.branch, &f.head) {
        (Some(b), _) => b.clone(),
        (None, Some(h)) => format!("(detached {})", &h[..h.len().min(10)]),
        (None, None) => "(detached)".to_owned(),
    }
}

fn list(files: &[String]) -> String {
    let mut s = files
        .iter()
        .take(LIST_FILES)
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    if files.len() > LIST_FILES {
        s.push_str(&format!(", and {} more", files.len() - LIST_FILES));
    }
    s
}

fn idle_text(d: Option<u64>) -> String {
    d.map_or_else(|| "idle unknown".to_owned(), |d| format!("idle {d}d"))
}

/// The facts that keep or hold a worktree before its merge state matters.
fn retained(f: &WorktreeFacts, o: ReapOptions) -> Option<(Action, String)> {
    if f.contains_cwd {
        return Some((
            Action::Keep,
            "the current directory is inside it".to_owned(),
        ));
    }
    if let Some(r) = &f.locked {
        let why = if r.is_empty() {
            String::new()
        } else {
            format!(" ({r})")
        };
        return Some((
            Action::Hold,
            format!(
                "locked{why}; to let reap consider it: git worktree unlock {}",
                f.path
            ),
        ));
    }
    if !f.exists {
        return None;
    }
    match &f.processes {
        Err(e) => {
            return Some((
                Action::Hold,
                format!("could not check for running processes ({e}); a removal could break one"),
            ));
        }
        Ok(p) if !p.is_empty() => {
            return Some((
                Action::Keep,
                format!("in use by running process(es) {}", p.join(" ")),
            ));
        }
        Ok(_) => {}
    }
    let status = match &f.status {
        Err(e) => {
            return Some((
                Action::Hold,
                format!("git status failed ({e}); inspect it by hand"),
            ));
        }
        Ok(s) => s,
    };
    if !status.is_clean() {
        let mut parts = Vec::new();
        if !status.changed.is_empty() {
            parts.push(format!(
                "{} changed file(s) ({})",
                status.changed.len(),
                list(&status.changed)
            ));
        }
        if !status.untracked.is_empty() {
            parts.push(format!(
                "{} untracked file(s) ({})",
                status.untracked.len(),
                list(&status.untracked)
            ));
        }
        return Some((
            Action::Hold,
            format!(
                "{} exist only here, {}; commit and push them, or move them out",
                parts.join(" and "),
                idle_text(f.idle_days)
            ),
        ));
    }
    if !o.allow_ignored && !status.ignored.is_empty() {
        return Some((
            Action::Hold,
            format!(
                "{} gitignored path(s) exist only here ({}); move them, or pass --allow-ignored if they are build output",
                status.ignored.len(),
                list(&status.ignored)
            ),
        ));
    }
    f.open_pr
        .map(|n| (Action::Keep, format!("open pull request #{n}")))
}

/// The decision for a clean worktree, from its merge state.
fn by_merge(f: &WorktreeFacts, o: ReapOptions) -> (Action, String, BranchDelete) {
    if f.branch.is_none() {
        return match &f.merge {
            MergeState::Merged { how, .. } => (
                Action::Reap,
                format!("detached HEAD already in {how}"),
                BranchDelete::None,
            ),
            MergeState::Unmerged { against, .. } => (
                Action::Hold,
                format!("detached HEAD not in {against}; inspect it by hand"),
                BranchDelete::None,
            ),
            MergeState::Unknown { why } => (
                Action::Hold,
                format!("detached HEAD, merge state unknown ({why}); inspect it by hand"),
                BranchDelete::None,
            ),
        };
    }
    let idle = idle_text(f.idle_days);
    let hold = |r: String| (Action::Hold, r, BranchDelete::None);
    match &f.merge {
        MergeState::Merged { how, pr: Some(n) } => (
            Action::Reap,
            format!("{how} (merged pull request #{n} has this tip), {idle}"),
            BranchDelete::Force { pr: *n },
        ),
        MergeState::Merged { how, pr: None } => {
            (Action::Reap, format!("{how}, {idle}"), BranchDelete::Safe)
        }
        MergeState::Unknown { why } => hold(format!(
            "merge state unknown ({why}); nothing is removed until it is proven, {idle}"
        )),
        MergeState::Unmerged { commits, against } => {
            let idle_ok = matches!((o.idle_days, f.idle_days), (Some(t), Some(d)) if d > t);
            let not_in = format!("{commits} commit(s) not in {against}");
            match &f.remote_copy {
                Some(rc) if rc.ahead == 0 && idle_ok => (
                    Action::Reclaim,
                    format!(
                        "{not_in}, all on {}, {idle}; worktree removed, branch kept",
                        rc.remote_ref
                    ),
                    BranchDelete::None,
                ),
                Some(rc) if rc.ahead == 0 => hold(format!(
                    "{not_in}, all on {}, {idle}; reclaim with --idle-days <n>",
                    rc.remote_ref
                )),
                Some(rc) => hold(format!(
                    "{not_in}, {} not pushed to {}, {idle}; push them first",
                    rc.ahead, rc.remote_ref
                )),
                None => hold(format!(
                    "{not_in} and the branch is on no remote, {idle}; push it first"
                )),
            }
        }
    }
}

/// Decide one worktree.
pub fn decide(f: &WorktreeFacts, o: ReapOptions) -> PlanRow {
    let (action, reason, branch_delete) = if let Some((a, r)) = retained(f, o) {
        (a, r, BranchDelete::None)
    } else if !f.exists {
        // Only the admin entry goes; the branch may hold unmerged commits, so
        // it is deleted only when git agrees it is merged.
        let bd = if f.branch.is_some() {
            BranchDelete::Safe
        } else {
            BranchDelete::None
        };
        (
            Action::Reap,
            "directory gone from disk; prune the admin entry".to_owned(),
            bd,
        )
    } else {
        by_merge(f, o)
    };
    PlanRow {
        action,
        label: label(f),
        branch: f.branch.clone(),
        path: f.path.clone(),
        reason,
        branch_delete,
        dir_gone: !f.exists,
    }
}

/// Counts per action, for the summary line.
pub fn summary(rows: &[PlanRow]) -> String {
    let mut parts = Vec::new();
    for a in [Action::Reap, Action::Reclaim, Action::Hold, Action::Keep] {
        let n = rows.iter().filter(|r| r.action == a).count();
        if n > 0 {
            parts.push(format!("{}={n}", a.label()));
        }
    }
    if parts.is_empty() {
        "no linked worktrees".to_owned()
    } else {
        parts.join(" ")
    }
}

/// A file-name-safe form of a branch name for a snapshot bundle.
pub fn snapshot_name(branch: &str, stamp: &str) -> String {
    let safe: String = branch
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '.' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!("{safe}-{stamp}.bundle")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clean() -> StatusSummary {
        StatusSummary::default()
    }

    fn facts() -> WorktreeFacts {
        WorktreeFacts {
            path: "/r/wt/a".into(),
            branch: Some("track/a".into()),
            head: Some("abcdef0123456789".into()),
            contains_cwd: false,
            exists: true,
            locked: None,
            processes: Ok(vec![]),
            status: Ok(clean()),
            merge: MergeState::Merged {
                how: "every commit's patch is in origin/main".into(),
                pr: None,
            },
            open_pr: None,
            remote_copy: None,
            idle_days: Some(3),
        }
    }

    fn d(f: &WorktreeFacts) -> PlanRow {
        decide(f, ReapOptions::default())
    }

    #[test]
    fn merged_and_clean_reaps_with_safe_branch_delete() {
        let r = d(&facts());
        assert_eq!(r.action, Action::Reap);
        assert_eq!(r.branch_delete, BranchDelete::Safe);
    }

    #[test]
    fn only_a_proven_pr_allows_force_delete() {
        let mut f = facts();
        f.merge = MergeState::Merged {
            how: "x".into(),
            pr: Some(7),
        };
        assert_eq!(d(&f).branch_delete, BranchDelete::Force { pr: 7 });
    }

    #[test]
    fn unknown_merge_state_holds_even_when_idle_and_pushed() {
        let mut f = facts();
        f.merge = MergeState::Unknown {
            why: "no remote".into(),
        };
        f.remote_copy = Some(RemoteCopy {
            remote_ref: "origin/track/a".into(),
            ahead: 0,
        });
        f.idle_days = Some(100);
        let r = decide(
            &f,
            ReapOptions {
                allow_ignored: true,
                idle_days: Some(1),
            },
        );
        assert_eq!(r.action, Action::Hold);
        assert!(r.reason.contains("merge state unknown (no remote)"));
    }

    #[test]
    fn any_change_holds_even_when_merged() {
        for s in [
            StatusSummary {
                changed: vec!["g".into()],
                ..clean()
            },
            StatusSummary {
                untracked: vec!["precious.txt".into()],
                ..clean()
            },
            StatusSummary {
                ignored: vec![".env".into()],
                ..clean()
            },
        ] {
            let mut f = facts();
            f.status = Ok(s);
            assert_eq!(d(&f).action, Action::Hold, "{:?}", f.status);
        }
    }

    #[test]
    fn allow_ignored_lets_ignored_files_go_but_not_untracked() {
        let mut f = facts();
        f.status = Ok(StatusSummary {
            ignored: vec!["target/".into()],
            ..clean()
        });
        let o = ReapOptions {
            allow_ignored: true,
            idle_days: None,
        };
        assert_eq!(decide(&f, o).action, Action::Reap);
        f.status = Ok(StatusSummary {
            untracked: vec!["u".into()],
            ..clean()
        });
        assert_eq!(decide(&f, o).action, Action::Hold);
    }

    #[test]
    fn held_files_are_named() {
        let mut f = facts();
        f.status = Ok(StatusSummary {
            untracked: (0..5).map(|i| format!("f{i}")).collect(),
            ..clean()
        });
        let r = d(&f);
        assert!(
            r.reason
                .contains("5 untracked file(s) (f0, f1, f2, and 2 more)")
        );
    }

    #[test]
    fn locked_cwd_processes_and_status_errors_never_reap() {
        let mut f = facts();
        f.locked = Some(String::new());
        assert_eq!(d(&f).action, Action::Hold);
        let mut f = facts();
        f.contains_cwd = true;
        assert_eq!(d(&f).action, Action::Keep);
        let mut f = facts();
        f.processes = Ok(vec!["12(bash)".into()]);
        assert_eq!(d(&f).action, Action::Keep);
        let mut f = facts();
        f.processes = Err("no lsof".into());
        assert_eq!(d(&f).action, Action::Hold);
        let mut f = facts();
        f.status = Err("boom".into());
        assert_eq!(d(&f).action, Action::Hold);
        let mut f = facts();
        f.open_pr = Some(3);
        assert_eq!(d(&f).action, Action::Keep);
    }

    #[test]
    fn gone_directory_prunes_with_safe_delete() {
        let mut f = facts();
        f.exists = false;
        f.merge = MergeState::Unknown { why: "x".into() };
        let r = d(&f);
        assert_eq!(
            (r.action, r.branch_delete, r.dir_gone),
            (Action::Reap, BranchDelete::Safe, true)
        );
    }

    #[test]
    fn unmerged_pushed_and_idle_reclaims_keeping_the_branch() {
        let mut f = facts();
        f.merge = MergeState::Unmerged {
            commits: 2,
            against: "origin/main".into(),
        };
        f.remote_copy = Some(RemoteCopy {
            remote_ref: "origin/track/a".into(),
            ahead: 0,
        });
        f.idle_days = Some(10);
        let o = ReapOptions {
            allow_ignored: false,
            idle_days: Some(5),
        };
        let r = decide(&f, o);
        assert_eq!(
            (r.action, r.branch_delete),
            (Action::Reclaim, BranchDelete::None)
        );
        assert_eq!(d(&f).action, Action::Hold, "no --idle-days, no reclaim");
        f.idle_days = Some(5);
        assert_eq!(
            decide(&f, o).action,
            Action::Hold,
            "not idle beyond the threshold"
        );
        f.idle_days = None;
        assert_eq!(
            decide(&f, o).action,
            Action::Hold,
            "unknown idle is not idle"
        );
        f.idle_days = Some(10);
        f.remote_copy = Some(RemoteCopy {
            remote_ref: "origin/track/a".into(),
            ahead: 1,
        });
        assert_eq!(decide(&f, o).action, Action::Hold, "unpushed commits hold");
        f.remote_copy = None;
        assert_eq!(decide(&f, o).action, Action::Hold, "on no remote holds");
    }

    #[test]
    fn detached_reaps_only_when_in_a_trunk() {
        let mut f = facts();
        f.branch = None;
        let r = d(&f);
        assert_eq!(
            (r.action, r.branch_delete),
            (Action::Reap, BranchDelete::None)
        );
        assert_eq!(r.label, "(detached abcdef0123)");
        f.merge = MergeState::Unknown { why: "x".into() };
        assert_eq!(d(&f).action, Action::Hold);
    }

    #[test]
    fn summary_and_snapshot_names() {
        let rows = vec![d(&facts()), d(&facts())];
        assert_eq!(summary(&rows), "REAP=2");
        assert_eq!(summary(&[]), "no linked worktrees");
        assert_eq!(snapshot_name("track/a b", "S"), "track_a_b-S.bundle");
    }
}
