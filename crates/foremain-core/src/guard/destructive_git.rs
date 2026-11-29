//! `guard.destructive-git` (design 9): refuse operations that can destroy
//! uncommitted work without warning. On everywhere; `stash` only in repos
//! with a marker, where concurrent sessions share one `refs/stash`.

use super::{GuardContext, GuardId, Refusal, command_allows, override_line, shown};
use crate::command::{GitInvocation, ParsedCommand, SimpleCommand, Word, basename};

/// The pattern a command matched, or `None`.
fn matched(cmd: &SimpleCommand, stash_guarded: bool) -> Option<&'static str> {
    let (_, argv) = cmd.effective();
    let name = argv
        .first()
        .and_then(|w| w.literal.as_deref())
        .map(basename)?;
    if name == "rm" {
        return rm_git_dir(argv).then_some("rm -rf .git (destroys the repository)");
    }
    let git = GitInvocation::parse(argv)?;
    match git.sub_name()? {
        "reset" if git.has_flag(&["--hard"]) => Some("git reset --hard"),
        "push" if force_push(&git) => Some("git push --force (without --force-with-lease)"),
        "branch" if branch_force_delete(&git) => Some("git branch -D (force-deletes a branch)"),
        "checkout" if discards_tree(&git, true) => {
            Some("git checkout that discards uncommitted changes")
        }
        "switch" if git.has_flag(&["--discard-changes", "-f", "--force"]) => {
            Some("git switch --discard-changes")
        }
        "restore" if restore_discards(&git) => {
            Some("git restore . (discards uncommitted worktree changes)")
        }
        "clean" if clean_force(&git) => Some("git clean -f (deletes untracked files)"),
        "worktree" if worktree_force_remove(&git) => {
            Some("git worktree remove --force (drops uncommitted work in that worktree)")
        }
        "stash" if stash_guarded && stash_mutates(&git) => {
            Some("git stash (refs/stash is one list shared by every worktree and session)")
        }
        _ => None,
    }
}

fn rm_git_dir(argv: &[Word]) -> bool {
    let mut recursive = false;
    let mut after = false;
    let mut git_dir = false;
    for w in &argv[1..] {
        let t = w.text();
        if !after && t == "--" {
            after = true;
            continue;
        }
        if !after && t.starts_with("--") {
            recursive |= t == "--recursive";
        } else if !after && t.starts_with('-') && t.len() > 1 {
            recursive |= t.contains('r') || t.contains('R');
        } else {
            let p = t.trim_end_matches('/');
            git_dir |= p == ".git" || p.ends_with("/.git") || t.starts_with(".git/");
        }
    }
    recursive && git_dir
}

fn force_push(git: &GitInvocation) -> bool {
    if git.options().any(|t| t.starts_with("--force-with-lease")) {
        return false;
    }
    git.has_flag(&["--force"])
        || git.has_short('f')
        || git
            .operands()
            .iter()
            .skip(1)
            .any(|w| w.text().starts_with('+'))
}

fn branch_force_delete(git: &GitInvocation) -> bool {
    let delete = git.has_flag(&["--delete"]) || git.has_short('d') || git.has_short('D');
    let force = git.has_short('D') || git.has_flag(&["--force"]) || git.has_short('f');
    delete && force
}

/// A pathspec that names the whole tree.
fn whole_tree(w: &Word) -> bool {
    matches!(w.text(), "." | "./" | ":/" | ":" | "*" | ":(top)" | ":/*")
}

fn discards_tree(git: &GitInvocation, allow_force_flag: bool) -> bool {
    if allow_force_flag && git.has_flag(&["-f", "--force"]) {
        return true;
    }
    // `git checkout .` or `git checkout -- .`: the operands are pathspecs.
    git.operands().first().is_some_and(|w| whole_tree(w))
        || (git.args.iter().any(|w| w.is("--")) && git.operands().iter().any(|w| whole_tree(w)))
}

fn restore_discards(git: &GitInvocation) -> bool {
    let staged_only = git.has_flag(&["--staged", "-S"]) && !git.has_flag(&["--worktree", "-W"]);
    !staged_only && git.operands().iter().any(|w| whole_tree(w))
}

fn clean_force(git: &GitInvocation) -> bool {
    let force = git.has_flag(&["--force"]) || git.has_short('f');
    let dry = git.has_flag(&["--dry-run"]) || git.has_short('n');
    force && !dry
}

fn worktree_force_remove(git: &GitInvocation) -> bool {
    git.args.first().is_some_and(|w| w.is("remove"))
        && git.args[1..]
            .iter()
            .any(|w| w.is("--force") || w.is("-f") || w.is("-ff"))
}

fn stash_mutates(git: &GitInvocation) -> bool {
    !matches!(
        git.args.first().and_then(|w| w.literal.as_deref()),
        Some("list" | "show")
    )
}

pub(super) fn check(parsed: &ParsedCommand, ctx: &GuardContext) -> Option<Refusal> {
    let stash_guarded = ctx.marker_repo().is_some();
    for cmd in &parsed.commands {
        let Some(what) = matched(cmd, stash_guarded) else {
            continue;
        };
        if command_allows(cmd, GuardId::DestructiveGit) {
            continue;
        }
        let text = format!(
            "Refused: {what}.\nCommand: {}\n\n\
Why: this can overwrite or delete uncommitted work without warning, and\n\
refs/stash is shared by every worktree and every concurrent session.\n\n\
Instead:\n\
  - Inspect first: git status, git diff.\n\
  - Keep work in progress uncommitted in your own track worktree\n\
    (foremain track start <name>); no other session can see or pop it.\n\
  - To keep state across an operation that rewrites the branch, note the\n\
    commit, tag it (git tag wip/before-<x> HEAD) or commit it as\n\
    wip(<track>): ...; the reflog keeps it for 90 days.\n\
  - Use git push --force-with-lease instead of --force, git restore\n\
    --staged <path> to unstage only, git branch -d for a merged branch.\n\n\
{}\n\
Confirm with the person first when the tree carries uncommitted work.",
            shown(cmd),
            override_line(GuardId::DestructiveGit)
        );
        return Some(Refusal {
            guard: GuardId::DestructiveGit,
            what: what.to_owned(),
            text,
        });
    }
    None
}
