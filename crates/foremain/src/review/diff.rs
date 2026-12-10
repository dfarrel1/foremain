//! `foremain review` (design 15.2): the `reviewer` brief in one fresh,
//! read-only headless turn, for harnesses without the Claude Code subagent.
//!
//! Read-only is enforced twice: by the harness (`codex exec --sandbox
//! read-only`; `claude -p --tools Read,Grep,Glob`), and by hashing the tree
//! before and after the turn, so a reviewer that changed anything is
//! reported and the command fails.
//!
//! Exit 0 on `verdict: ready` with no `must` finding, 2 on `verdict: not
//! ready` or a `must`, 1 when the review itself failed or gave no verdict.

use std::path::Path;
use std::time::Duration;

use clap::{Arg, ArgAction, ArgMatches, Command};
use foremain_sys::proc::{Cmd, Outcome};

use crate::hook::{facts, verify::tree_hash};

/// The brief every reviewer runs: the `reviewer` skill from its "The brief"
/// heading on.
const SKILL: &str = include_str!("../../../../skills/reviewer/SKILL.md");

/// Largest diff put into the prompt; past it the diff is cut and the cut
/// stated, and the reviewer reads the files instead.
const MAX_DIFF: usize = 200 * 1024;

/// How long one review turn may run.
const LIMIT: Duration = Duration::from_mins(30);

/// Tools a Claude Code headless reviewer gets: reading and searching only.
pub const CLAUDE_TOOLS: &str = "Read,Grep,Glob";

/// Exit code when the reviewer's verdict is `not ready` or a finding is a
/// `must`: the change is not ready, as distinct from the review failing (1).
pub const NOT_READY: u8 = 2;

/// The `review` command.
pub fn command() -> Command {
    Command::new("review")
        .about("Read-only review of this change in a fresh headless turn (design 15.2)")
        .arg(
            Arg::new("harness")
                .long("harness")
                .value_name("HARNESS")
                .required(true)
                .value_parser(["codex", "claude-code"])
                .help("The harness that runs the review turn"),
        )
        .arg(
            Arg::new("base")
                .long("base")
                .value_name("REF")
                .help("Review the diff against REF [default: origin/<trunk>]"),
        )
        .arg(
            Arg::new("spec")
                .long("spec")
                .value_name("PATH")
                .help("The spec, plan or track record the change is checked against"),
        )
        .arg(
            Arg::new("model")
                .long("model")
                .value_name("ID")
                .help("Model for the review turn"),
        )
        .arg(
            Arg::new("max-budget-usd")
                .long("max-budget-usd")
                .value_name("USD")
                .default_value("1")
                .help("Spending cap for a Claude Code review turn"),
        )
        .arg(
            Arg::new("program")
                .long("program")
                .value_name("PATH")
                .help("Run this program instead of `codex` or `claude`"),
        )
        .arg(
            Arg::new("dry-run")
                .long("dry-run")
                .action(ArgAction::SetTrue)
                .help("Print the command as a JSON array and run nothing"),
        )
}

/// The brief: the skill's text from "## The brief" on.
pub fn brief() -> &'static str {
    SKILL
        .find("## The brief")
        .map_or(SKILL, |i| &SKILL[i..])
        .trim()
}

fn git_text(dir: &Path, args: &[&str]) -> Result<String, String> {
    match foremain_git::git(args, Some(dir), Duration::from_secs(60)) {
        Outcome::Success(o) => Ok(o.stdout),
        Outcome::Failed(o) => Err(o.stderr.trim().to_owned()),
        Outcome::TimedOut(_) => Err("timed out".to_owned()),
        Outcome::NotFound => Err("git was not found".to_owned()),
        Outcome::Error(e) => Err(e.to_string()),
    }
}

/// The prompt: the brief, what to review, and the diff.
pub fn prompt(base: &str, spec: Option<&str>, stat: &str, diff: &str) -> String {
    let mut p = format!(
        "{}\n\n## This change\n\nBase: {base} (the diff below is the work tree against it, committed or not).\n",
        brief()
    );
    match spec {
        Some(s) => p.push_str(&format!("Spec, plan or track record: {s}\n")),
        None => p.push_str(
            "No spec was named: review against the change's own commit messages and comments.\n",
        ),
    }
    p.push_str(&format!("\nChanged files:\n{stat}\n"));
    if diff.len() > MAX_DIFF {
        let mut cut = MAX_DIFF;
        while !diff.is_char_boundary(cut) {
            cut -= 1;
        }
        p.push_str(&format!(
            "\nDiff (cut at {} KiB of {} KiB; read the changed files for the rest):\n{}\n",
            MAX_DIFF / 1024,
            diff.len() / 1024,
            &diff[..cut]
        ));
    } else {
        p.push_str(&format!("\nDiff:\n{diff}\n"));
    }
    p
}

/// The command line of one review turn. Nothing in it may grant writes:
/// the Codex sandbox is `read-only`, and Claude Code gets only
/// [`CLAUDE_TOOLS`] and no MCP servers.
pub fn argv(
    harness: &str,
    program: Option<&str>,
    dir: &Path,
    model: Option<&str>,
    budget: &str,
    prompt: &str,
) -> Vec<String> {
    let s = |x: &str| x.to_owned();
    let mut v = match harness {
        "codex" => vec![
            s(program.unwrap_or("codex")),
            s("exec"),
            s("--sandbox"),
            s("read-only"),
            s("--ephemeral"),
            s("-C"),
            dir.display().to_string(),
        ],
        _ => vec![
            s(program.unwrap_or("claude")),
            s("-p"),
            s("--tools"),
            s(CLAUDE_TOOLS),
            s("--strict-mcp-config"),
            s("--max-budget-usd"),
            s(budget),
        ],
    };
    if let Some(m) = model {
        v.extend([s(if harness == "codex" { "-m" } else { "--model" }), s(m)]);
    }
    v.push(s(prompt));
    v
}

fn refuse(err: &mut dyn std::io::Write, what: &str, why: &str, fix: &str) -> u8 {
    let r =
        foremain_core::refusal::Refusal::new(foremain_core::refusal::Code::Other, what, why, fix);
    crate::say!(err, "{}", r.render("review"));
    r.exit().code()
}

/// Run `foremain review`.
pub fn run(m: &ArgMatches, sys: &crate::repo::Ctx, io: &mut crate::repo::Io<'_>) -> u8 {
    let harness = m
        .get_one::<String>("harness")
        .map_or("codex", String::as_str);
    let Some(tree) = facts::tree_of(&sys.cwd) else {
        return refuse(
            io.err,
            "this directory is not in a git work tree",
            "the review reads the diff of a change",
            "cd into the worktree of the change, then run foremain review again",
        );
    };
    let top = tree.toplevel.clone();
    let base = m.get_one::<String>("base").cloned().unwrap_or_else(|| {
        let trunk = facts::find_marker(&[&tree.toplevel, &tree.main])
            .map_or_else(|| "main".to_owned(), |(_, _, k)| k.trunk);
        format!("origin/{trunk}")
    });
    let (stat, diff) = match (
        git_text(&top, &["diff", "--stat", &base]),
        git_text(&top, &["diff", "--no-ext-diff", "--no-color", &base]),
    ) {
        (Ok(s), Ok(d)) => (s, d),
        (Err(e), _) | (_, Err(e)) => {
            return refuse(
                io.err,
                &format!("could not diff against {base}"),
                &e,
                "name a base that exists: foremain review --base <ref> (fetch it first if it is a remote branch)",
            );
        }
    };
    if diff.trim().is_empty() {
        return refuse(
            io.err,
            &format!("nothing to review: the work tree does not differ from {base}"),
            "a review compares a change with its spec",
            "commit or make the change first, or pass --base <ref> for an older base",
        );
    }
    let p = prompt(
        &base,
        m.get_one::<String>("spec").map(String::as_str),
        &stat,
        &diff,
    );
    let args = argv(
        harness,
        m.get_one::<String>("program").map(String::as_str),
        &top,
        m.get_one::<String>("model").map(String::as_str),
        m.get_one::<String>("max-budget-usd")
            .map_or("1", String::as_str),
        &p,
    );
    if m.get_flag("dry-run") {
        crate::say!(io.out, "{}", serde_json::Value::from(args));
        return 0;
    }
    let Some(before) = tree_hash(&top) else {
        return refuse(
            io.err,
            "could not read the work tree's state",
            "the review checks that the reviewer changed nothing, by hashing the tree before and after",
            "run git status in the worktree and fix what it reports",
        );
    };
    let outcome = Cmd::new(&args[0])
        .args(&args[1..])
        .dir(Some(&top))
        .timeout(LIMIT)
        .run();
    if tree_hash(&top).as_deref() != Some(before.as_str()) {
        if let Outcome::Success(o) | Outcome::Failed(o) = &outcome {
            let _ = write!(io.out, "{}", o.stdout);
        }
        return refuse(
            io.err,
            "the reviewer changed the work tree",
            "a review must be read-only; its changes are not reviewed work",
            "inspect with git status and git diff, and discard what the reviewer wrote before going on",
        );
    }
    report(outcome, &args[0], io)
}

/// The reviewer's verdict: `Some(true)` on a last `verdict: ready` with no
/// `must:` finding, `Some(false)` on `verdict: not ready` or any `must:`
/// finding, `None` when the answer has no verdict line.
pub fn verdict(answer: &str) -> Option<bool> {
    let lines = || answer.lines().map(|l| l.trim().trim_matches('`').trim());
    let must = lines().any(|l| l.starts_with("must:"));
    let last = lines()
        .filter_map(|l| l.strip_prefix("verdict:"))
        .map(str::trim)
        .next_back()?;
    match last {
        "ready" => Some(!must),
        "not ready" => Some(false),
        _ => None,
    }
}

/// The review turn's result: its findings on success, else what went wrong.
fn report(outcome: Outcome, program: &str, io: &mut crate::repo::Io<'_>) -> u8 {
    match outcome {
        Outcome::Success(o) => {
            let _ = write!(io.out, "{}", o.stdout);
            match verdict(&o.stdout) {
                Some(true) => 0,
                Some(false) => NOT_READY,
                None => refuse(
                    io.err,
                    "the review turn gave no verdict",
                    "a review passes only on `verdict: ready` with no `must` finding; anything else is unchecked",
                    "run foremain review again; if the harness keeps answering without a verdict, review the change by hand",
                ),
            }
        }
        Outcome::Failed(o) => {
            let _ = write!(io.out, "{}", o.stdout);
            refuse(
                io.err,
                &format!("the review turn exited {:?}", o.code),
                o.stderr.trim(),
                "read the harness's message above; check it is signed in, then run foremain review again",
            )
        }
        Outcome::NotFound => refuse(
            io.err,
            &format!("{program} was not found"),
            "the review runs in a headless turn of that harness",
            "install it, or pass --program <path>, or use the other --harness",
        ),
        Outcome::TimedOut(_) => refuse(
            io.err,
            "the review turn ran past 30 minutes and was stopped",
            "a review that long is stuck",
            "review a smaller change, or name the spec with --spec",
        ),
        Outcome::Error(e) => refuse(
            io.err,
            "the review turn could not start",
            &e.to_string(),
            "run foremain doctor",
        ),
    }
}
