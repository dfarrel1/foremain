//! `guard.build-placement` (design 30.9): a heavy command (a cargo build,
//! test, check, clippy, nextest or bench, or a command the person declared
//! heavy) on a machine the person marked `interactive` is refused, with the
//! command to run it on the least-loaded build machine instead.
//!
//! Off until the person names machine roles (`placement.roles` in the user
//! config); with no build machine named, nothing is refused. One command
//! passes with a stated reason:
//! `FOREMAIN_ALLOW=build-placement FOREMAIN_REASON='<why>' <command>`.
//!
//! No I/O: the roles, the declared commands and the build machines' last
//! headroom come in [`Placement`].

use regex::Regex;

use super::{GuardContext, GuardId, Refusal, command_allows, shown};
use crate::command::{ParsedCommand, SimpleCommand, Word};

/// Cargo subcommands that compile the workspace.
pub const CARGO_HEAVY: [&str; 6] = ["build", "test", "check", "clippy", "nextest", "bench"];

/// A build machine's headroom, as last read.
#[derive(Debug, Clone, PartialEq)]
pub struct Target {
    /// Its name (as in `sessions.machines`).
    pub machine: String,
    /// How to reach it (`ssh <route>`).
    pub route: String,
    /// Load average over 5 minutes per core, when read recently.
    pub load_per_core: Option<f64>,
    /// Free bytes on its fullest disk, when read recently.
    pub disk_free: Option<u64>,
    /// How long ago it was read, in minutes, when it was.
    pub age_min: Option<i64>,
}

/// What the guard knows: this machine's role and where heavy work goes.
#[derive(Debug, Clone, Default)]
pub struct Placement {
    /// This machine's name.
    pub machine: String,
    /// This machine is marked `interactive`.
    pub interactive: bool,
    /// Extra heavy commands, as regexes on one command segment.
    pub heavy: Vec<Regex>,
    /// The build machines, in the person's order.
    pub targets: Vec<Target>,
}

impl Placement {
    /// The build machines, least loaded first: those with a recent reading
    /// by load per core, then the rest in the person's order.
    pub fn ranked(&self) -> Vec<&Target> {
        let mut known: Vec<&Target> = self
            .targets
            .iter()
            .filter(|t| t.load_per_core.is_some())
            .collect();
        known.sort_by(|a, b| {
            a.load_per_core
                .unwrap_or(f64::MAX)
                .total_cmp(&b.load_per_core.unwrap_or(f64::MAX))
        });
        known.extend(self.targets.iter().filter(|t| t.load_per_core.is_none()));
        known
    }
}

/// What a command is, when it is heavy.
fn heavy(cmd: &SimpleCommand, p: &Placement) -> Option<String> {
    let (_, argv) = cmd.effective();
    let words: Vec<&str> = argv.iter().map(Word::text).collect();
    let first = words.first().map(|w| crate::command::basename(w))?;
    if first == "cargo" {
        // `cargo +nightly test`, `cargo -q build`: the first word that is
        // neither a toolchain nor a flag is the subcommand.
        let sub = words[1..]
            .iter()
            .find(|w| !w.starts_with('+') && !w.starts_with('-'))?;
        if CARGO_HEAVY.contains(sub) {
            return Some(format!("cargo {sub}"));
        }
    }
    let line = words.join(" ");
    p.heavy
        .iter()
        .find(|re| re.is_match(&line))
        .map(|re| format!("a declared heavy command (`{}`)", re.as_str()))
}

/// `dir` as the build machine would find it: under `~` when it is in the
/// person's home.
fn there(dir: &str, home: Option<&str>) -> String {
    match home.and_then(|h| dir.strip_prefix(h)) {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => format!("~{rest}"),
        _ => dir.to_owned(),
    }
}

fn gb(b: u64) -> u64 {
    b / 1_000_000_000
}

/// Decide a shell command.
pub fn check(parsed: &ParsedCommand, p: &Placement, ctx: &GuardContext) -> Option<Refusal> {
    if !p.interactive || p.targets.is_empty() {
        return None;
    }
    for cmd in &parsed.commands {
        let Some(what) = heavy(cmd, p) else { continue };
        if command_allows(cmd, GuardId::BuildPlacement) && super::stated_reason(cmd) {
            continue;
        }
        let ranked = p.ranked();
        let best = ranked[0];
        let reading = match (best.load_per_core, best.disk_free, best.age_min) {
            (Some(l), Some(d), Some(a)) => format!(
                " (load {l:.2} per core, {} GB free, read {a} min ago)",
                gb(d)
            ),
            (Some(l), _, Some(a)) => format!(" (load {l:.2} per core, read {a} min ago)"),
            _ => " (no recent reading; it is the first build machine named)".to_owned(),
        };
        let others: Vec<&str> = ranked[1..].iter().map(|t| t.machine.as_str()).collect();
        let also = if others.is_empty() {
            String::new()
        } else {
            format!("\nOther build machines: {}.", others.join(", "))
        };
        let line = shown(cmd);
        let text = format!(
            "Refused: {what} on {}, a machine marked interactive.\nCommand: {line}\n\n\
Why: heavy builds on the person's own machine take its cores, memory and\n\
disk from everything else they run; build machines exist for this.\n\n\
Run it on {}{reading}:\n  \
ssh {} 'cd {} && {line}'\n\
(push your branch first, or use a worktree that machine has).{also}\n\n\
If it must run here, run it again with the reason stated:\n  \
FOREMAIN_ALLOW=build-placement FOREMAIN_REASON='<why>' <command>",
            p.machine,
            best.machine,
            best.route,
            there(&ctx.cwd, ctx.home.as_deref()),
        );
        return Some(Refusal {
            guard: GuardId::BuildPlacement,
            what,
            text,
        });
    }
    None
}
