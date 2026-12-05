//! Guard policies (design 9 and 13.3): a parsed command or a file write, plus
//! the facts about where it runs, in; allow or refuse with text, out.
//!
//! The policies do no I/O. What they need to know about the filesystem comes
//! through [`Facts`], which the caller implements (the CLI runs `git`; tests
//! use a table).

mod agent_refs;
pub mod build_placement;
mod container_vm;
mod destructive_git;
pub mod home_root;
pub mod inchworm;
mod main_checkout;
pub mod wait_in_turn;
mod worktree_path;

use crate::command::{ParsedCommand, SimpleCommand};
use crate::path;

/// One guard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GuardId {
    /// Refuse git operations that can destroy uncommitted work.
    DestructiveGit,
    /// Refuse writes and mutating git in a read-only main checkout.
    MainCheckout,
    /// Refuse starting a container VM (opt-in).
    ContainerVm,
    /// Refuse agent attribution in commit and PR message text (opt-in).
    AgentRefs,
    /// Refuse writes on a track whose issue someone else holds (design
    /// 21.5); on when a track names an issue, `policies.issue_check`.
    IssueClaim,
    /// Refuse starting a long run in an area of the person's stable without
    /// a fresh probe record (on when a stable is configured).
    Inchworm,
    /// Refuse creating a git worktree in a folder a restart empties (design
    /// 36.4); on by default.
    WorktreePath,
    /// Refuse a foreground shell call that waits in a sleep loop and may run
    /// past three minutes (off by default).
    WaitInTurn,
    /// Refuse a heavy build on a machine marked interactive, naming the
    /// least-loaded build machine (off until machine roles are set).
    BuildPlacement,
    /// Refuse a command that makes a new entry directly in the home folder
    /// (on by default).
    HomeRoot,
    /// Refuse a tool call whose hook input could not be read or parsed. Not
    /// in [`GuardId::ALL`]: it is not a policy and has no override.
    HookInput,
}

impl GuardId {
    /// Every guard, in the order they run.
    pub const ALL: [GuardId; 10] = [
        GuardId::DestructiveGit,
        GuardId::WorktreePath,
        GuardId::HomeRoot,
        GuardId::MainCheckout,
        GuardId::ContainerVm,
        GuardId::AgentRefs,
        GuardId::Inchworm,
        GuardId::WaitInTurn,
        GuardId::BuildPlacement,
        GuardId::IssueClaim,
    ];

    /// The id used in `FOREMAIN_ALLOW=<id>` and in logs.
    pub fn id(self) -> &'static str {
        match self {
            GuardId::DestructiveGit => "destructive-git",
            GuardId::MainCheckout => "main-checkout",
            GuardId::ContainerVm => "container-vm",
            GuardId::AgentRefs => "agent-refs",
            GuardId::IssueClaim => "issue-claim",
            GuardId::Inchworm => "inchworm",
            GuardId::WorktreePath => "worktree-path",
            GuardId::WaitInTurn => "wait-in-turn",
            GuardId::BuildPlacement => "build-placement",
            GuardId::HomeRoot => "home-root",
            GuardId::HookInput => "hook-input",
        }
    }

    /// Override variables of the tools foremAIn replaces, read until 1.0
    /// (design 8.2). Each counts when set to `1`.
    pub fn legacy_overrides(self) -> &'static [&'static str] {
        match self {
            GuardId::DestructiveGit => &["AGENT_ALLOW_DESTRUCTIVE_GIT"],
            GuardId::MainCheckout => &["AGENT_ALLOW_MASTER_GIT_MUTATE", "AGENT_ALLOW_MASTER_WRITE"],
            GuardId::ContainerVm => &["AGENT_ALLOW_DOCKER_DESKTOP"],
            GuardId::AgentRefs => &["AGENT_ALLOW_AGENT_REFS"],
            GuardId::Inchworm => &["INCHWORM_OK"],
            GuardId::WaitInTurn => &["AGENT_ALLOW_WAIT"],
            GuardId::IssueClaim
            | GuardId::HookInput
            | GuardId::WorktreePath
            | GuardId::BuildPlacement
            | GuardId::HomeRoot => &[],
        }
    }

    /// Parse a guard id, with or without the `guard.` prefix.
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim();
        let s = s.strip_prefix("guard.").unwrap_or(s);
        GuardId::ALL.into_iter().find(|g| g.id() == s)
    }
}

/// The guards a `FOREMAIN_ALLOW` value names (comma or space separated).
pub fn parse_allow(value: &str) -> Vec<GuardId> {
    value.split([',', ' ']).filter_map(GuardId::parse).collect()
}

/// The guards an environment (name, value pairs) overrides: `FOREMAIN_ALLOW`
/// and the legacy `*_ALLOW_*=1` names.
pub fn overrides_in<'a, I>(env: I) -> Vec<GuardId>
where
    I: IntoIterator<Item = (&'a str, &'a str)>,
{
    let mut out = Vec::new();
    for (k, v) in env {
        if k == "FOREMAIN_ALLOW" {
            out.extend(parse_allow(v));
        } else if v == "1" {
            out.extend(
                GuardId::ALL
                    .into_iter()
                    .filter(|g| g.legacy_overrides().contains(&k)),
            );
        }
    }
    out
}

/// What a directory is, as git sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorktreeKind {
    /// A linked worktree (`git worktree add`), or a directory inside one.
    Linked,
    /// The main worktree of a repository, or a directory inside it.
    Main,
    /// Not inside a git work tree, or does not exist.
    NotWorktree,
}

/// Facts about the filesystem the policies may ask for.
pub trait Facts {
    /// What `path` (absolute, normalized) is.
    fn worktree_kind(&self, path: &str) -> WorktreeKind;
    /// The text of a file (absolute path), for message files; `None` when it
    /// cannot be read.
    fn read_text(&self, path: &str) -> Option<String>;
    /// Whether `path` (absolute) exists. The default says yes, so a guard
    /// asking it refuses nothing where the filesystem is not read.
    fn exists(&self, path: &str) -> bool {
        let _ = path;
        true
    }
}

/// The agent-reference guard's mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AgentRefsMode {
    /// Off (the default).
    #[default]
    Off,
    /// Refuse agent references, but allow the harness's default co-author
    /// trailer.
    On,
    /// Refuse the co-author trailer too.
    Strict,
}

impl AgentRefsMode {
    /// Parse a mode word: `on`/`refuse`/`1`/`true`/`yes`, `strict`, anything
    /// else is off.
    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "strict" => AgentRefsMode::Strict,
            "on" | "refuse" | "1" | "true" | "yes" => AgentRefsMode::On,
            _ => AgentRefsMode::Off,
        }
    }
}

/// The repository the session's working directory is in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoFacts {
    /// The main worktree's top directory (absolute).
    pub master_root: String,
    /// The repo carries a foremAIn marker (`.foremain.yaml`, or the version 1
    /// `.claude/agent-workflow.yaml`).
    pub marker: bool,
    /// `master_readonly` from the marker (default true).
    pub master_readonly: bool,
    /// Worktree directory, relative to the main worktree (`worktrees_dir`
    /// in a version 1 marker; default `.claude/worktrees`).
    pub worktrees_dir: String,
}

/// Everything a guard needs besides the command.
#[derive(Debug, Clone)]
pub struct GuardContext {
    /// The session's working directory (absolute).
    pub cwd: String,
    /// The person's home directory, for `~`.
    pub home: Option<String>,
    /// The repository `cwd` is in.
    pub repo: Option<RepoFacts>,
    /// The container-VM guard is on (after the person's opt-in and opt-out).
    pub container_vm: bool,
    /// The agent-reference guard's mode.
    pub agent_refs: AgentRefsMode,
    /// `$TMPDIR`, a folder a restart empties (`guard.worktree-path`).
    pub tmpdir: Option<String>,
    /// The operating system, for the folders a restart empties.
    pub os: crate::continuity::Os,
    /// Overrides from the process environment. Shell commands ignore these
    /// (their override goes in the command itself); file writes, which carry
    /// no command, read them.
    pub env_allow: Vec<GuardId>,
}

impl GuardContext {
    /// A context for `cwd` with every opt-in guard off and no repo.
    pub fn new(cwd: &str) -> Self {
        Self {
            cwd: cwd.to_owned(),
            home: None,
            repo: None,
            container_vm: false,
            agent_refs: AgentRefsMode::Off,
            tmpdir: None,
            os: crate::continuity::Os::this(),
            env_allow: Vec::new(),
        }
    }

    /// The marker repo, when there is one.
    pub(crate) fn marker_repo(&self) -> Option<&RepoFacts> {
        self.repo.as_ref().filter(|r| r.marker)
    }

    /// Resolve a path word's value against `base`, with `~` expanded.
    pub(crate) fn resolve(&self, base: &str, value: &str) -> Option<String> {
        let v = path::expand_tilde(value, self.home.as_deref())?;
        Some(path::normalize(&path::join(base, &v)))
    }
}

/// A guard's refusal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// The guard that refused.
    pub guard: GuardId,
    /// One line naming what was refused.
    pub what: String,
    /// The full text: what, why, the safe alternative, and the override.
    pub text: String,
}

/// True when this command carries an override for `guard`: `FOREMAIN_ALLOW`
/// (or a legacy name) as one of its own assignments, an `env` assignment, or
/// a variable set earlier in the same shell.
pub(crate) fn command_allows(cmd: &SimpleCommand, guard: GuardId) -> bool {
    let (env, _) = cmd.effective();
    let pairs = env
        .iter()
        .chain(cmd.scope.iter())
        .map(|(k, v)| (k.as_str(), v.text()));
    overrides_in(pairs).contains(&guard)
}

/// The words of a command as one line, for messages.
pub(crate) fn shown(cmd: &SimpleCommand) -> String {
    let words: Vec<String> = cmd
        .assignments
        .iter()
        .map(|(k, v)| format!("{k}={}", v.raw))
        .chain(cmd.argv.iter().map(|w| w.raw.clone()))
        .chain(cmd.writes.iter().map(|w| format!("> {}", w.raw)))
        .collect();
    let line = words.join(" ");
    let line = line.replace('\n', "\\n");
    if line.chars().count() > 160 {
        let cut: String = line.chars().take(157).collect();
        format!("{cut}...")
    } else {
        line
    }
}

/// True when the command states a reason for its override
/// (`FOREMAIN_REASON='<why>'`), as the guards that require one ask.
pub(crate) fn stated_reason(cmd: &SimpleCommand) -> bool {
    let (env, _) = cmd.effective();
    env.iter()
        .chain(cmd.scope.iter())
        .any(|(k, v)| k == "FOREMAIN_REASON" && !v.text().trim().is_empty())
}

/// The override line every refusal ends with.
pub fn override_line(guard: GuardId) -> String {
    format!(
        "If this is truly intended, run it again with the one-shot override:\n  FOREMAIN_ALLOW={} <command>",
        guard.id()
    )
}

/// Decide a shell command. The first guard that refuses wins.
pub fn check_shell(
    parsed: &ParsedCommand,
    ctx: &GuardContext,
    facts: &dyn Facts,
) -> Option<Refusal> {
    destructive_git::check(parsed, ctx)
        .or_else(|| worktree_path::check(parsed, ctx))
        .or_else(|| home_root::check(parsed, ctx, facts))
        .or_else(|| main_checkout::check_shell(parsed, ctx, facts))
        .or_else(|| container_vm::check(parsed, ctx))
        .or_else(|| agent_refs::check(parsed, ctx, facts))
}

/// Decide a shell command with the destructive-git guard alone: the `git`
/// shim (design 4.4) runs only this guard on the argv it receives.
pub fn check_destructive_git(parsed: &ParsedCommand, ctx: &GuardContext) -> Option<Refusal> {
    destructive_git::check(parsed, ctx)
}

/// Decide commit message text with the agent-reference guard (the
/// `commit-msg` git hook). `from` names where the text was read.
pub fn check_message(text: &str, from: &str, mode: AgentRefsMode) -> Option<Refusal> {
    agent_refs::refuse_text(text, from, "a git commit", mode)
}

/// Decide a file write by a harness's edit tool (`tool` names it).
pub fn check_write(file: &str, tool: &str, ctx: &GuardContext) -> Option<Refusal> {
    main_checkout::check_write(file, tool, ctx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_round_trip_and_legacy_names_map() {
        for g in GuardId::ALL {
            assert_eq!(GuardId::parse(g.id()), Some(g));
            assert_eq!(GuardId::parse(&format!("guard.{}", g.id())), Some(g));
        }
        assert_eq!(
            overrides_in([("FOREMAIN_ALLOW", "destructive-git,agent-refs")]),
            vec![GuardId::DestructiveGit, GuardId::AgentRefs]
        );
        assert_eq!(
            overrides_in([("AGENT_ALLOW_MASTER_WRITE", "1")]),
            vec![GuardId::MainCheckout]
        );
        assert_eq!(overrides_in([("AGENT_ALLOW_DESTRUCTIVE_GIT", "0")]), vec![]);
        assert_eq!(
            overrides_in([("INCHWORM_OK", "1")]),
            vec![GuardId::Inchworm]
        );
        assert_eq!(
            overrides_in([("AGENT_ALLOW_WAIT", "1")]),
            vec![GuardId::WaitInTurn]
        );
        assert_eq!(
            overrides_in([("FOREMAIN_ALLOW", "wait-in-turn")]),
            vec![GuardId::WaitInTurn]
        );
        assert_eq!(AgentRefsMode::parse("Refuse"), AgentRefsMode::On);
        assert_eq!(AgentRefsMode::parse("off"), AgentRefsMode::Off);
    }
}
