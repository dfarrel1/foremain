//! `guard.main-checkout` (design 9): in a repo whose marker keeps the main
//! checkout read-only, refuse file writes there (by an edit tool, an output
//! redirection, or a command that writes its file operands) and git
//! operations that would commit, push, move refs or change files from it.
//!
//! The directory a git command acts on is resolved from the parsed command:
//! the session's directory, then any `cd` before it, any `env -C`, then each
//! `-C`; `--git-dir`/`--work-tree` and the `GIT_DIR`/`GIT_WORK_TREE`
//! variables must name a worktree too. A directory passes when git reports it
//! as a linked worktree. A path under the marker's worktree directory that
//! does not exist yet (and was not reached by `cd`, which can fail and leave
//! the shell where it was) passes on its name; one git reports as part of the
//! main worktree never does.

use super::{
    Facts, GuardContext, GuardId, Refusal, RepoFacts, WorktreeKind, command_allows, override_line,
    shown,
};
use crate::command::{Cwd, GitInvocation, ParsedCommand, SimpleCommand, Word};
use crate::path;

/// git subcommands that commit, push, move refs or change files from the
/// directory they run in. `clean`, `stash` and the destructive forms of the
/// others (`reset --hard`, `restore .`) also meet the destructive-git guard,
/// which runs first.
const MUTATING: &[&str] = &[
    "checkout",
    "switch",
    "reset",
    "restore",
    "branch",
    "update-ref",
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
    match facts.worktree_kind(dir) {
        WorktreeKind::Linked => true,
        // A plain directory under the worktree directory (a removed or
        // half-made worktree) belongs to the main worktree: git run there
        // commits to main.
        WorktreeKind::Main => false,
        WorktreeKind::NotWorktree => {
            let mark = format!("/{}/", repo.worktrees_dir.trim_matches('/'));
            !via_cd && dir.contains(&mark)
        }
    }
}

fn target(cmd: &SimpleCommand, git: &GitInvocation, ctx: &GuardContext) -> Target {
    let (mut dir, mut via_cd) = match &cmd.run_dir() {
        Cwd::Session => (Some(ctx.cwd.clone()), false),
        Cwd::Path(p) => (ctx.resolve(&ctx.cwd, p), true),
        Cwd::Unknown => (None, true),
    };
    if dir.is_none() && !matches!(cmd.run_dir(), Cwd::Unknown) {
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

/// `GIT_DIR`/`GIT_WORK_TREE` the command will see: its own assignments,
/// `env` assignments, and variables set earlier in the shell.
fn env_dir_overrides(cmd: &SimpleCommand) -> Vec<Word> {
    let (env, _) = cmd.effective();
    env.into_iter()
        .chain(cmd.scope.iter().cloned())
        .filter(|(k, _)| k == "GIT_DIR" || k == "GIT_WORK_TREE")
        .map(|(_, v)| v)
        .collect()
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
        "branch" => branch_reads_only(git),
        _ => false,
    }
}

/// `git pull --ff-only` and `git merge --ff-only`: the sanctioned way to
/// bring the main checkout up to date. A fast-forward moves the branch to a
/// commit already on the remote and never creates one; git refuses it when
/// it would overwrite local changes.
fn fast_forward_only(sub: &str, git: &GitInvocation) -> bool {
    const NOT_FF: &[&str] = &[
        "--no-ff",
        "--ff",
        "--squash",
        "--commit",
        "--rebase",
        "-r",
        "--autostash",
        "--no-verify",
        "-s",
        "--strategy",
        "-X",
        "--strategy-option",
        "--allow-unrelated-histories",
    ];
    matches!(sub, "pull" | "merge")
        && git.has_flag(&["--ff-only"])
        && !git
            .options()
            .any(|t| NOT_FF.contains(&t.split('=').next().unwrap_or(t)))
}

/// `git branch` that only lists: no operand, or a listing option, and no
/// option that creates, moves, copies, deletes or retracks a branch.
fn branch_reads_only(git: &GitInvocation) -> bool {
    const CHANGES: &[&str] = &[
        "--delete",
        "--move",
        "--copy",
        "--force",
        "--set-upstream-to",
        "--unset-upstream",
        "--edit-description",
        "--track",
        "--no-track",
        "--create-reflog",
        "--recurse-submodules",
    ];
    const LISTS: &[&str] = &[
        "--list",
        "--all",
        "--remotes",
        "--contains",
        "--no-contains",
        "--merged",
        "--no-merged",
        "--points-at",
        "--show-current",
    ];
    let mut lists = false;
    for t in git.options() {
        let flag = t.split('=').next().unwrap_or(t);
        if CHANGES.contains(&flag) {
            return false;
        }
        if t.starts_with('-') && !t.starts_with("--") {
            if t[1..].chars().any(|c| "dDmMcCfut".contains(c)) {
                return false;
            }
            lists |= t[1..].chars().any(|c| "alr".contains(c));
        }
        lists |= LISTS.contains(&flag);
    }
    lists || branch_operands(git).is_empty()
}

/// `git branch` operands, skipping the values of its options that take one.
fn branch_operands<'a>(git: &GitInvocation<'a>) -> Vec<&'a Word> {
    const VALUED: &[&str] = &[
        "--contains",
        "--no-contains",
        "--merged",
        "--no-merged",
        "--points-at",
        "--format",
        "--sort",
        "--column",
        "--color",
    ];
    let mut out = Vec::new();
    let mut skip = false;
    for w in git.args {
        let t = w.text();
        if skip {
            skip = false;
            continue;
        }
        if t.starts_with('-') {
            skip = VALUED.contains(&t);
            continue;
        }
        out.push(w);
    }
    out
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
    let mut overrides = git.dir_overrides.clone();
    overrides.extend(env_dir_overrides(cmd));
    let mut bad_overrides = Vec::new();
    let dir_ok = match &target {
        Target::Dir { path, via_cd } => {
            for w in &overrides {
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
        && (reads_only(name, &git) || fast_forward_only(name, &git))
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
            "--git-dir/--work-tree (or GIT_DIR/GIT_WORK_TREE) resolves outside the worktree: {}",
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

/// True when `abs` (normalized) is in the main checkout and outside its
/// worktree directory.
fn in_main_checkout(abs: &str, repo: &RepoFacts) -> bool {
    let root = path::normalize(&repo.master_root);
    if !path::is_within(abs, &root) {
        return false;
    }
    let wt_root = path::normalize(&path::join(&root, repo.worktrees_dir.trim_end_matches('/')));
    !(path::is_within(abs, &wt_root) && abs != wt_root)
}

/// The files in the main checkout this command writes. A target whose
/// value needs an expansion, or a relative one where the directory is
/// unknown, cannot be placed and is not counted.
fn main_writes(cmd: &SimpleCommand, ctx: &GuardContext, repo: &RepoFacts) -> Vec<String> {
    let base = match cmd.run_dir() {
        Cwd::Session => Some(ctx.cwd.clone()),
        Cwd::Path(p) => ctx.resolve(&ctx.cwd, &p),
        Cwd::Unknown => None,
    };
    let mut out = Vec::new();
    for w in cmd.write_targets() {
        let Some(v) = w.literal.as_deref() else {
            continue;
        };
        let abs = if v.starts_with('/') || v.starts_with('~') {
            ctx.resolve("/", v)
        } else {
            base.as_deref().and_then(|b| ctx.resolve(b, v))
        };
        if let Some(abs) = abs
            && in_main_checkout(&abs, repo)
            && !out.contains(&abs)
        {
            out.push(abs);
        }
    }
    out
}

pub(super) fn check_shell(
    parsed: &ParsedCommand,
    ctx: &GuardContext,
    facts: &dyn Facts,
) -> Option<Refusal> {
    let repo = ctx.marker_repo().filter(|r| r.master_readonly)?;
    let mut git_findings = Vec::new();
    let mut write_findings = Vec::new();
    for c in parsed
        .commands
        .iter()
        .filter(|c| !command_allows(c, GuardId::MainCheckout))
    {
        git_findings.extend(finding(c, ctx, repo, facts));
        for abs in main_writes(c, ctx, repo) {
            write_findings.push(format!("  - write to {abs} (command: {})", shown(c)));
        }
    }
    if git_findings.is_empty() && write_findings.is_empty() {
        return None;
    }
    let wt = repo.worktrees_dir.trim_end_matches('/');
    let (what, headline) = if git_findings.is_empty() {
        (
            "file write in the main checkout",
            "Refused: a command would write files in the read-only main checkout.",
        )
    } else {
        (
            "mutating git in the main checkout",
            "Refused: a git operation that commits, pushes, moves refs or changes files would run in the read-only main checkout.",
        )
    };
    let findings: Vec<String> = git_findings.into_iter().chain(write_findings).collect();
    let text = format!(
        "{headline}\n\n\
Offending command(s):\n{}\n\n\
Why: this repo keeps its main checkout read-only (master_readonly in its\n\
marker), so concurrent sessions cannot sweep up each other's files and the\n\
trunk stays a clean fast-forward target. A command acts on the directory\n\
it runs in; without an explicit worktree it lands in the main checkout.\n\n\
Instead, name your worktree explicitly:\n\
  git -C <repo>/{wt}/<name> add <paths>\n\
  git -C <repo>/{wt}/<name> commit -s -F <msgfile>\n\
  git -C <repo>/{wt}/<name> push -u origin <branch>\n\
and write files under <repo>/{wt}/<name>/. To bring the main checkout\n\
up to date, fast-forward it: git pull --ff-only (or git fetch, then\n\
git merge --ff-only origin/<trunk>). A linked worktree anywhere\n\
(git worktree add <path>) is accepted too, and so is a command run after\n\
cd into one. Start one with:\n\
  foremain track start <name>\n\n\
{}\n\
Confirm with the person first when the main checkout carries uncommitted work.",
        findings.join("\n"),
        override_line(GuardId::MainCheckout)
    );
    Some(Refusal {
        guard: GuardId::MainCheckout,
        what: what.into(),
        text,
    })
}

pub(super) fn check_write(file: &str, tool: &str, ctx: &GuardContext) -> Option<Refusal> {
    let repo = ctx.marker_repo().filter(|r| r.master_readonly)?;
    if ctx.env_allow.contains(&GuardId::MainCheckout) {
        return None;
    }
    let abs = ctx.resolve(&ctx.cwd, file)?;
    if !in_main_checkout(&abs, repo) {
        return None;
    }
    let root = path::normalize(&repo.master_root);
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
