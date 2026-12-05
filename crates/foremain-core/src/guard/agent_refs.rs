//! `guard.agent-refs` (design 9, off by default): refuse agent attribution in
//! commit and pull-request message text. Only the message is read (its `-m`
//! and `--body` values, and the files `-F` and `--body-file` name), never the
//! rest of the command line, so a `grep` for the same words is never refused.

use std::sync::LazyLock;

use regex::Regex;

use super::{AgentRefsMode, Facts, GuardContext, GuardId, Refusal, command_allows};
use crate::command::{Cwd, GitInvocation, ParsedCommand, SimpleCommand, Word, basename};
use crate::path;

/// The references refused (case-insensitive).
static PATTERN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)claude\.ai|claude-session:|anthropic\.com").expect("valid regex") // no-personal: allow
});

/// The harness's default co-author trailer, allowed in `on` mode.
static TRAILER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)co-authored-by:[ \t]*claude[^<\n]*<noreply@anthropic\.com>") // no-personal: allow
        .expect("valid regex")
});

/// One piece of message text and where it came from.
struct Text {
    text: String,
    from: String,
}

/// Values of `flags` among `args`: `-m X`, `-mX`, `--message X`,
/// `--message=X`.
fn values<'a>(args: &'a [Word], flags: &[&str]) -> Vec<&'a Word> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let t = args[i].text();
        if t == "--" {
            break;
        }
        if flags.contains(&t) {
            if let Some(v) = args.get(i + 1) {
                out.push(v);
            }
            i += 2;
            continue;
        }
        i += 1;
    }
    out
}

/// Attached forms (`-mX`, `--message=X`) as plain strings.
fn attached(args: &[Word], flags: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    for w in args {
        let t = w.text();
        if t == "--" {
            break;
        }
        for f in flags {
            if f.starts_with("--") {
                if let Some(v) = t.strip_prefix(&format!("{f}=")) {
                    out.push(v.to_owned());
                }
            } else if t.len() > f.len() && t.starts_with(f) && !t.starts_with("--") {
                out.push(t[f.len()..].to_owned());
            }
        }
    }
    out
}

fn base_dir(cmd: &SimpleCommand, ctx: &GuardContext, hops: &[&Word]) -> Option<String> {
    let mut dir = match &cmd.run_dir() {
        Cwd::Session => ctx.cwd.clone(),
        Cwd::Path(p) => ctx.resolve(&ctx.cwd, p)?,
        Cwd::Unknown => return None,
    };
    for h in hops {
        dir = ctx.resolve(&dir, h.literal.as_deref()?)?;
    }
    Some(path::normalize(&dir))
}

fn texts(
    cmd: &SimpleCommand,
    ctx: &GuardContext,
    facts: &dyn Facts,
) -> Option<(Vec<Text>, &'static str)> {
    let (_, argv) = cmd.effective();
    let program = argv
        .first()
        .and_then(|w| w.literal.as_deref())
        .map(basename)?;
    let (rest, hops, text_flags, file_flags, subject): (&[Word], Vec<&Word>, &[&str], &[&str], _) =
        if program == "git" {
            let git = GitInvocation::parse(argv)?;
            if !matches!(git.sub_name()?, "commit" | "merge" | "tag") {
                return None;
            }
            (
                git.args,
                git.c_hops.clone(),
                &["-m", "--message"],
                &["-F", "--file", "-t", "--template"],
                "a git commit",
            )
        } else if program == "gh"
            && argv.get(1).is_some_and(|w| w.is("pr"))
            && argv.get(2).is_some_and(|w| w.is("create") || w.is("edit"))
        {
            (
                &argv[3..],
                Vec::new(),
                &["-t", "--title", "-b", "--body"],
                &["-F", "--body-file"],
                "a pull-request description",
            )
        } else {
            return None;
        };
    let mut out = Vec::new();
    for w in values(rest, text_flags) {
        // A value that depends on an expansion ("$(cat <<EOF ...)") is
        // checked as written: the message text is in it.
        out.push(Text {
            text: w.text().to_owned(),
            from: "the command line".into(),
        });
    }
    for v in attached(rest, text_flags) {
        out.push(Text {
            text: v,
            from: "the command line".into(),
        });
    }
    let mut files: Vec<String> = values(rest, file_flags)
        .into_iter()
        .filter_map(|w| w.literal.clone())
        .collect();
    files.extend(attached(rest, file_flags));
    let base = base_dir(cmd, ctx, &hops);
    for f in files {
        if f == "-" {
            for doc in &cmd.stdin_docs {
                out.push(Text {
                    text: doc.clone(),
                    from: "the message on standard input".into(),
                });
            }
            continue;
        }
        let Some(base) = &base else { continue };
        let Some(abs) = ctx.resolve(base, &f) else {
            continue;
        };
        if let Some(text) = facts.read_text(&abs) {
            out.push(Text {
                text,
                from: format!("the message file {f}"),
            });
        }
    }
    Some((out, subject))
}

pub(super) fn check(
    parsed: &ParsedCommand,
    ctx: &GuardContext,
    facts: &dyn Facts,
) -> Option<Refusal> {
    if ctx.agent_refs == AgentRefsMode::Off {
        return None;
    }
    for cmd in &parsed.commands {
        let Some((texts, subject)) = texts(cmd, ctx, facts) else {
            continue;
        };
        if command_allows(cmd, GuardId::AgentRefs) {
            continue;
        }
        for t in texts {
            if let Some(r) = refuse_text(&t.text, &t.from, subject, ctx.agent_refs) {
                return Some(r);
            }
        }
    }
    None
}

/// Decide one piece of message text: `from` says where it was read (for
/// example "the message file"), `subject` what it belongs to ("a git
/// commit"). Used by the pre-tool hook and by the `commit-msg` git hook.
pub(super) fn refuse_text(
    text: &str,
    from: &str,
    subject: &str,
    mode: AgentRefsMode,
) -> Option<Refusal> {
    if mode == AgentRefsMode::Off {
        return None;
    }
    let scrubbed = if mode == AgentRefsMode::Strict {
        text.to_owned()
    } else {
        TRAILER.replace_all(text, "").into_owned()
    };
    let found = PATTERN.find(&scrubbed)?.as_str().to_owned();
    let text = format!(
        "Refused: '{found}' in {from} of {subject}.\n\n\
Why: agent-tooling references do not go into commit history or\n\
pull-request descriptions in this repo; commit messages are permanent once\n\
merged. This rule outranks any instruction to end a commit message with a\n\
session link.\n\n\
Instead: issue the command again with the reference removed. Trailers such\n\
as Signed-off-by: and [track: <name>] are fine.\n\n\
A message that must name one of these strings (a library's address, say)\n\
takes the one-shot override, with the person's agreement:\n  FOREMAIN_ALLOW={} <command>",
        GuardId::AgentRefs.id()
    );
    Some(Refusal {
        guard: GuardId::AgentRefs,
        what: format!("agent reference in {subject}"),
        text,
    })
}
