//! `guard.main-checkout` (design 9): in a repo whose marker keeps the main
//! checkout read-only, refuse file writes there and git operations that
//! would commit, push or move refs from it.
//!
//! The directory a git command acts on is resolved from the parsed command:
//! the session's directory, then any `cd` before it, then each `-C`. A
//! directory named by `-C` passes when its path lies under the marker's
//! worktree directory or git reports it as a linked worktree; a directory
//! reached by `cd` (which can fail and leave the shell where it was) passes
//! only when git reports it as a linked worktree.

use super::{
    Facts, GuardContext, GuardId, Refusal, RepoFacts, WorktreeKind, command_allows, override_line,
    shown,
};
use crate::command::{Cwd, GitInvocation, ParsedCommand, SimpleCommand, Word};
use crate::path;

/// git subcommands that commit, push or move refs from the directory they
/// run in. `reset`, `restore`, `clean`, `stash` and branch deletion belong to
/// the destructive-git guard.
const MUTATING: &[&str] = &[
    "add",
    "commit",
    "am",
    "push",
    "merge",
    "rebase",
    "cherry-pick",
    "revert",
    "pull",
    "mv",
    "rm",
    "apply",
    "tag",
    "notes",
];

/// Where a git command acts.
enum Target {
    /// A directory, and whether any part of it came from a `cd`.
    Dir { path: String, via_cd: bool },
    /// Not knowable; the string says why.
    Unknown(String),
}

fn is_worktree(repo: &RepoFacts, facts: &dyn Facts, dir: &str, via_cd: bool) -> bool {
    let mark = format!("/{}/", repo.worktrees_dir.trim_matches('/'));
    if !via_cd && dir.contains(&mark) {
        return true;
    }
    facts.worktree_kind(dir) == WorktreeKind::Linked
}

fn target(cmd: &SimpleCommand, git: &GitInvocation, ctx: &GuardContext) -> Target {
    let (mut dir, mut via_cd) = match &cmd.cwd {
        Cwd::Session => (Some(ctx.cwd.clone()), false),
        Cwd::Path(p) => (ctx.resolve(&ctx.cwd, p), true),
        Cwd::Unknown => (None, true),
    };
    if dir.is_none() && !matches!(cmd.cwd, Cwd::Unknown) {
        return Target::Unknown("the cd target cannot be resolved".into());
    }
    for hop in &git.c_hops {
        let Some(v) = hop.literal.as_deref() else {
            return Target::Unknown(format!(
                "-C target cannot be resolved statically, use a literal path: {}",
                hop.raw
            ));
        };
        let Some(v) = path::expand_tilde(v, ctx.home.as_deref()) else {
            return Target::Unknown(format!(
                "-C target cannot be resolved statically, use a literal path: {}",
                hop.raw
            ));
        };
        if v.starts_with('/') {
            dir = Some(path::normalize(&v));
            via_cd = false;
        } else if let Some(d) = &dir {
            dir = Some(path::normalize(&path::join(d, &v)));
        }
    }
    match dir {
        Some(path) => Target::Dir { path, via_cd },
        None => Target::Unknown(
            "the directory is unknown (a cd whose target cannot be read); use git -C <worktree>"
                .into(),
        ),
    }
}

/// `--git-dir`/`--work-tree` values resolve against the `-C` target.
fn override_ok(
    repo: &RepoFacts,
    facts: &dyn Facts,
    ctx: &GuardContext,
    base: &str,
    w: &Word,
) -> bool {
    let Some(v) = w.literal.as_deref() else {
        return false;
    };
    let Some(resolved) = ctx.resolve(base, v) else {
        return false;
    };
    // A linked worktree's git dir lives under the main repo's
    // .git/worktrees/<name>, which carries no worktree-directory mark.
    is_worktree(repo, facts, &resolved, false) || resolved.contains("/.git/worktrees/")
}

/// True when this subcommand, with these arguments, only reads.
fn reads_only(sub: &str, git: &GitInvocation) -> bool {
    if !MUTATING.contains(&sub) {
        return true;
    }
    let first = git.args.first().map(Word::text);
    match sub {
        "tag" => first.is_none_or(|t| {
            let flag = t.split('=').next().unwrap_or(t);
            [
                "--list",
                "-l",
                "--contains",
                "--no-contains",
                "--merged",
                "--no-merged",
                "-n",
                "--column",
                "--sort",
            ]
            .contains(&flag)
        }),
        "notes" => matches!(first, None | Some("list" | "show")),
        _ => false,
    }
}

fn finding(
    cmd: &SimpleCommand,
    ctx: &GuardContext,
    repo: &RepoFacts,
    facts: &dyn Facts,
) -> Option<String> {
    let (_, argv) = cmd.effective();
    let git = GitInvocation::parse(argv)?;
    let sub = git.sub?;
    let target = target(cmd, &git, ctx);
    let mut bad_overrides = Vec::new();
    let dir_ok = match &target {
        Target::Dir { path, via_cd } => {
            for w in &git.dir_overrides {
                if !override_ok(repo, facts, ctx, path, w) {
                    bad_overrides.push(w.raw.clone());
                }
            }
            is_worktree(repo, facts, path, *via_cd)
        }
        Target::Unknown(_) => false,
    };
    if dir_ok && bad_overrides.is_empty() {
        return None;
    }
    let sub_name = sub.literal.as_deref();
    if let Some(name) = sub_name
        && git.unknown_option.is_none()
        && reads_only(name, &git)
    {
        return None;
    }
    let reason = if sub_name.is_none() {
        format!(
            "the subcommand cannot be read statically ({}); use git -C <worktree> <subcommand>",
            sub.raw
        )
    } else if let Some(opt) = &git.unknown_option {
        format!(
            "could not parse the git invocation (unknown option {opt}); use git -C <worktree> <subcommand>"
        )
    } else if let Target::Unknown(why) = &target {
        why.clone()
    } else if !bad_overrides.is_empty() {
        format!(
            "--git-dir/--work-tree resolves outside the worktree: {}",
            bad_overrides.join(", ")
        )
    } else if let (Target::Dir { path, .. }, true) = (&target, !git.c_hops.is_empty()) {
        format!("-C target is not a worktree: {path}")
    } else {
        "no -C worktree path".to_owned()
    };
    Some(format!(
        "  - git {} ({reason}; command: {})",
        sub_name.unwrap_or("?"),
        shown(cmd)
    ))
}

pub(super) fn check_shell(
    parsed: &ParsedCommand,
    ctx: &GuardContext,
    facts: &dyn Facts,
) -> Option<Refusal> {
    let repo = ctx.marker_repo().filter(|r| r.master_readonly)?;
    let findings: Vec<String> = parsed
        .commands
        .iter()
        .filter(|c| !command_allows(c, GuardId::MainCheckout))
        .filter_map(|c| finding(c, ctx, repo, facts))
        .collect();
    if findings.is_empty() {
        return None;
    }
    let wt = repo.worktrees_dir.trim_end_matches('/');
    let text = format!(
        "Refused: a git operation that commits, pushes or moves refs would run in the read-only main checkout.\n\n\
Offending command(s):\n{}\n\n\
Why: this repo keeps its main checkout read-only (master_readonly in its\n\
marker), so concurrent sessions cannot sweep up each other's files and the\n\
trunk stays a clean fast-forward target. A git command acts on the\n\
directory it runs in; without an explicit worktree it lands in the main\n\
checkout.\n\n\
Instead, name your worktree explicitly:\n\
  git -C <repo>/{wt}/<name> add <paths>\n\
  git -C <repo>/{wt}/<name> commit -s -F <msgfile>\n\
  git -C <repo>/{wt}/<name> push -u origin <branch>\n\
A linked worktree anywhere (git worktree add <path>) is accepted too, and\n\
so is a command run after cd into one. Start one with:\n\
  foremain track start <name>\n\n\
{}\n\
Confirm with the person first when the main checkout carries uncommitted work.",
        findings.join("\n"),
        override_line(GuardId::MainCheckout)
    );
    Some(Refusal {
        guard: GuardId::MainCheckout,
        what: "mutating git in the main checkout".into(),
        text,
    })
}

pub(super) fn check_write(file: &str, tool: &str, ctx: &GuardContext) -> Option<Refusal> {
    let repo = ctx.marker_repo().filter(|r| r.master_readonly)?;
    if ctx.env_allow.contains(&GuardId::MainCheckout) {
        return None;
    }
    let abs = ctx.resolve(&ctx.cwd, file)?;
    let root = path::normalize(&repo.master_root);
    if !path::is_within(&abs, &root) {
        return None;
    }
    let wt_root = path::normalize(&path::join(&root, repo.worktrees_dir.trim_end_matches('/')));
    if path::is_within(&abs, &wt_root) && abs != wt_root {
        return None;
    }
    let wt = repo.worktrees_dir.trim_end_matches('/');
    let text = format!(
        "Refused: {tool} on a file in the read-only main checkout.\n\
Target:      {abs}\n\
Main root:   {root}\n\n\
Why: this repo keeps its main checkout read-only (master_readonly in its\n\
marker). Edits belong in a worktree of their own, so concurrent sessions\n\
cannot collide and the trunk stays a clean fast-forward target.\n\n\
Instead, start a track worktree and edit there:\n\
  foremain track start <name>\n\
It creates {wt}/<name>/ on branch track/<name> from the trunk.\n\n\
If this edit is truly meant for the main checkout, the person starts the\n\
agent with FOREMAIN_ALLOW=main-checkout in its environment (an edit carries\n\
no command line to put a one-shot override in)."
    );
    Some(Refusal {
        guard: GuardId::MainCheckout,
        what: format!("{tool} in the main checkout"),
        text,
    })
}
