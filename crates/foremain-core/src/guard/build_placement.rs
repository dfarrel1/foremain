//! `guard.build-placement` (design 30.9): heavy work on a machine the
//! person marked `interactive` is refused, with the `foremain job` line that
//! runs it on a build machine instead. [`super::heavy`] says what is heavy;
//! the person adds to it with `placement.heavy` and exempts with
//! `placement.light`.
//!
//! Off until the person names machine roles (`placement.roles` in the user
//! config); with no build machine named, nothing is refused. Work only a Mac
//! can do passes with one line saying so. One command passes with a stated
//! reason, which the caller logs:
//! `FOREMAIN_ALLOW=build-placement FOREMAIN_REASON='<why>' <command>`.
//!
//! No I/O: the roles, the patterns and the build machines' last headroom
//! come in [`Placement`], and a script's text through [`ReadScript`].

use regex::Regex;

use super::heavy::{self, Kind};
use super::{GuardContext, GuardId, Refusal, command_allows, shown, stated_reason};
use crate::command::{Origin, ParsedCommand, SimpleCommand};

pub use super::heavy::{CARGO_HEAVY, ReadScript};

/// What runs a command on a build machine.
const JOB: &str = "foremain job run --any --";

/// A build machine's headroom, as last read.
#[derive(Debug, Clone, PartialEq)]
pub struct Target {
    /// Its name (as in `sessions.machines`).
    pub machine: String,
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
    /// Commands that pass whatever else says, as regexes on one segment.
    pub light: Vec<Regex>,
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

/// A heavy command let through by its stated reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Override {
    /// What it was.
    pub what: String,
    /// The reason given.
    pub reason: String,
}

/// The guard's answer to one shell call.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Verdict {
    /// The refusal, when a command must go elsewhere.
    pub refusal: Option<Refusal>,
    /// Commands let through by their stated reason.
    pub overrides: Vec<Override>,
    /// One line for each command that is heavy and only a Mac can do.
    pub notes: Vec<String>,
}

/// What a command is, when it is heavy.
fn kind(
    cmd: &SimpleCommand,
    p: &Placement,
    ctx: &GuardContext,
    has_input: bool,
    read: ReadScript,
) -> Option<Kind> {
    let words = heavy::words(cmd);
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    if heavy::exempt(&words) {
        return None;
    }
    let line = words.join(" ");
    if p.light.iter().any(|re| re.is_match(&line)) {
        return None;
    }
    heavy::kind(cmd, &words, ctx, has_input, read).or_else(|| {
        p.heavy
            .iter()
            .find(|re| re.is_match(&line))
            .map(|re| Kind::Heavy(format!("a declared heavy command (`{}`)", re.as_str())))
    })
}

/// The reason stated with an override.
fn reason(cmd: &SimpleCommand) -> String {
    let (env, _) = cmd.effective();
    env.iter()
        .chain(cmd.scope.iter())
        .find(|(k, _)| k == "FOREMAIN_REASON")
        .map_or_else(String::new, |(_, v)| v.text().trim().to_owned())
}

fn single_quoted(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// `text` run by a shell on the build machine: `sh`, or `bash` when it uses
/// what only bash has.
fn in_shell(text: &str) -> String {
    let bash = ["[[", "pipefail", "<(", ">(", "<<<", "&>", "|&", "(("];
    let shell = if bash.iter().any(|b| text.contains(b)) {
        "bash"
    } else {
        "sh"
    };
    format!("{JOB} {shell} -c {}", single_quoted(text))
}

fn raw_words(words: &[crate::command::Word]) -> String {
    let raw: Vec<&str> = words.iter().map(|w| w.raw.as_str()).collect();
    raw.join(" ")
}

/// Where a command starts, judged by the text before it.
fn starts_a_command(before: &str) -> bool {
    let b = before.trim_end();
    b.is_empty()
        || b.ends_with(['&', ';', '(', '\n'])
        || b.ends_with("||")
        || before.ends_with('\n')
}

/// `command` with only its heavy parts sent to a build machine, so folders,
/// git, pipes and output files stay as written. `None` when a part cannot
/// move alone: it needs the shell around it (a variable, a loop, input).
fn parts_moved(command: &str, cmds: &[&SimpleCommand]) -> Option<String> {
    let mut out = String::new();
    let mut rest = command;
    for cmd in cmds {
        if cmd.origin != Origin::TopLevel
            || !cmd.scope.is_empty()
            || !cmd.stdin_docs.is_empty()
            || cmd.argv.iter().any(|w| w.literal.is_none())
            || cmd.assignments.iter().any(|(_, v)| v.literal.is_none())
        {
            return None;
        }
        let (_, argv) = cmd.effective();
        let wrapper = &cmd.argv[..cmd.argv.len() - argv.len()];
        if wrapper.iter().any(|w| w.is("xargs")) {
            return None;
        }
        let mut assigned = String::new();
        for (k, v) in &cmd.assignments {
            assigned.push_str(&format!("{k}={} ", v.raw));
        }
        let full = format!("{assigned}{}", raw_words(&cmd.argv));
        let (at, _) = rest.match_indices(&full).find(|(i, _)| {
            starts_a_command(&rest[..*i])
                && rest[i + full.len()..]
                    .chars()
                    .next()
                    .is_none_or(|c| c.is_whitespace() || ";&|)".contains(c))
        })?;
        let after = &rest[at + full.len()..];
        if after.trim_start().starts_with('<') {
            return None;
        }
        out.push_str(&rest[..at]);
        // Variables set for the command, and words this shell would change,
        // need a shell there; `env` travels with its command.
        let sets = wrapper
            .iter()
            .any(|w| w.is("env") || w.text().ends_with("/env"));
        if !assigned.is_empty() || cmd.argv.iter().any(heavy::is_tilde) {
            out.push_str(&in_shell(&full));
        } else if sets {
            out.push_str(&format!("{JOB} {full}"));
        } else {
            let own = raw_words(argv);
            out.push_str(&full[..full.len() - own.len()]);
            out.push_str(&format!("{JOB} {own}"));
        }
        rest = after;
    }
    out.push_str(rest);
    Some(out)
}

/// The line to run instead of `command`.
fn elsewhere(command: &str, parsed: &ParsedCommand, cmds: &[&SimpleCommand]) -> String {
    let command = command.trim();
    if let Some(line) = parts_moved(command, cmds) {
        return line;
    }
    // A job runs in the folder it is started from, so a leading `cd` stays.
    let (mut before, mut rest) = ("", command);
    if let Some(cd) = parsed.commands.first()
        && cd.name() == Some("cd")
        && let Some(after) = command.strip_prefix(&raw_words(&cd.argv))
        && let Some(after) = after.trim_start().strip_prefix("&&")
    {
        rest = after.trim_start();
        before = &command[..command.len() - rest.len()];
    }
    // `bash -c '...'` is one command already.
    let one = parsed.commands.iter().any(|c| {
        c.assignments.is_empty()
            && c.argv
                .iter()
                .all(|w| w.literal.is_some() && !heavy::is_tilde(w))
            && raw_words(&c.argv) == rest
    });
    if one {
        format!("{before}{JOB} {rest}")
    } else {
        format!("{before}{}", in_shell(rest))
    }
}

/// The search as written, with `folder` in place of the home folder.
fn search_in(cmd: &SimpleCommand, at: Option<usize>, folder: &str) -> String {
    let (_, argv) = cmd.effective();
    let mut words: Vec<&str> = argv.iter().map(|w| w.raw.as_str()).collect();
    match at.and_then(|i| words.get_mut(i)) {
        Some(w) => *w = folder,
        None => words.push(folder),
    }
    words.join(" ")
}

fn build_machines(p: &Placement) -> String {
    let named: Vec<String> = p
        .ranked()
        .iter()
        .map(|t| match (t.load_per_core, t.age_min) {
            (Some(l), Some(a)) => {
                let disk = t
                    .disk_free
                    .map_or_else(String::new, |d| format!(", {} GB free", d / 1_000_000_000));
                format!(
                    "{} (load {l:.2} per core{disk}, read {a} min ago)",
                    t.machine
                )
            }
            _ => format!("{} (no recent reading)", t.machine),
        })
        .collect();
    named.join(", ")
}

/// Decide a shell command. `command` is its text and `parsed` the same,
/// parsed.
pub fn check(
    command: &str,
    parsed: &ParsedCommand,
    p: &Placement,
    ctx: &GuardContext,
    read: ReadScript,
) -> Verdict {
    let mut v = Verdict::default();
    if !p.interactive || p.targets.is_empty() {
        return v;
    }
    let has_input = command.contains(['|', '<']);
    let mut first: Option<(&SimpleCommand, String)> = None;
    let mut search = None;
    let mut cmds = Vec::new();
    for cmd in &parsed.commands {
        let Some(kind) = kind(cmd, p, ctx, has_input, read) else {
            continue;
        };
        let what = match &kind {
            Kind::MacOnly(what) => {
                v.notes.push(format!(
                    "foremain: {what} runs here on {}, a machine marked interactive: only a Mac can do it.",
                    p.machine
                ));
                continue;
            }
            Kind::Heavy(what) | Kind::HomeSearch { what, .. } => what.clone(),
        };
        if command_allows(cmd, GuardId::BuildPlacement) && stated_reason(cmd) {
            v.overrides.push(Override {
                what,
                reason: reason(cmd),
            });
            continue;
        }
        match kind {
            Kind::HomeSearch { at, .. } if search.is_none() => search = Some((cmd, what, at)),
            Kind::HomeSearch { .. } => {}
            _ => {
                first.get_or_insert((cmd, what));
                cmds.push(cmd);
            }
        }
    }
    let (cmd, what, why, instead) = if let Some((cmd, what)) = first {
        (
            cmd,
            what,
            "heavy work on the person's own machine takes its cores, memory and\n\
disk from everything else they run; build machines exist for this.",
            format!(
                "Run this instead:\n  {}\n\
(it sends this folder and runs there. Build machines: {}.)",
                elsewhere(command, parsed, &cmds),
                build_machines(p),
            ),
        )
    } else if let Some((cmd, what, at)) = search {
        (
            cmd,
            what,
            "reading every file under the home folder keeps the person's disk and\n\
cores busy for minutes, and a build machine does not have these files.",
            format!(
                "Instead: name the folder that holds it:\n  {}\n\
or, for a large folder, search a copy on a build machine:\n  \
cd <folder> && {JOB} {}",
                search_in(cmd, at, "<folder>"),
                search_in(cmd, at, "."),
            ),
        )
    } else {
        return v;
    };
    // A refused call runs nothing, so nothing else about it is reported.
    v.notes.clear();
    v.overrides.clear();
    let text = format!(
        "Refused: {what} on {}, a machine marked interactive.\nCommand: {}\n\n\
Why: {why}\n\n{instead}\n\n\
If it must run here, run it again with the reason stated (it is logged):\n  \
FOREMAIN_ALLOW=build-placement FOREMAIN_REASON='<why>' <command>",
        p.machine,
        shown(cmd),
    );
    v.refusal = Some(Refusal {
        guard: GuardId::BuildPlacement,
        what,
        text,
    });
    v
}
