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

/// One option value: its text, and whether that text is known without
/// running anything (a file name must be literal to be read).
struct OptValue {
    text: String,
    literal: bool,
}

/// The values of `flags` among `args`, before `--`: `-m X`, `-mX`,
/// `--message X`, `--message=X`, and a short cluster ending in or holding a
/// flag letter (`-am X`, `-sm X`, `-amX`). `value_letters` are the short
/// options of the program that take a value; in a cluster the first of them
/// takes the rest of the cluster, or the next word. `attached_letters` take
/// an optional value only when attached (`-S<keyid>`), so the cluster ends
/// there without taking the next word.
fn option_values(
    args: &[Word],
    flags: &[&str],
    value_letters: &str,
    attached_letters: &str,
) -> Vec<OptValue> {
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(w) = args.get(i) {
        let t = w.text();
        i += 1;
        if t == "--" {
            break;
        }
        if let Some((k, v)) = t.split_once('=')
            && k.starts_with("--")
            && flags.contains(&k)
        {
            out.push(OptValue {
                text: v.to_owned(),
                literal: w.literal.is_some(),
            });
            continue;
        }
        if flags.contains(&t) {
            if let Some(v) = args.get(i) {
                out.push(OptValue {
                    text: v.text().to_owned(),
                    literal: v.literal.is_some(),
                });
            }
            i += 1;
            continue;
        }
        if !t.starts_with('-') || t.starts_with("--") || t.len() < 2 {
            continue;
        }
        // A short cluster: walk its letters until one takes a value.
        for (pos, c) in t.char_indices().skip(1) {
            if attached_letters.contains(c) {
                break;
            }
            if !value_letters.contains(c) {
                continue;
            }
            let rest = &t[pos + c.len_utf8()..];
            let ours = flags.iter().any(|f| f.len() == 2 && f.ends_with(c));
            if rest.is_empty() {
                if ours && let Some(v) = args.get(i) {
                    out.push(OptValue {
                        text: v.text().to_owned(),
                        literal: v.literal.is_some(),
                    });
                }
                i += 1;
            } else if ours {
                out.push(OptValue {
                    text: rest.to_owned(),
                    literal: w.literal.is_some(),
                });
            }
            break;
        }
    }
    out
}

/// The `gh` subcommands whose options carry pull-request text, after `gh`'s
/// global options (`-R`/`--repo`).
fn gh_pr_args(argv: &[Word]) -> Option<&[Word]> {
    let mut i = 1;
    while let Some(w) = argv.get(i) {
        let t = w.text();
        if t == "-R" || t == "--repo" {
            i += 2;
        } else if t.starts_with("--repo=") || (t.starts_with("-R") && t.len() > 2) {
            i += 1;
        } else {
            break;
        }
    }
    let is_pr = argv.get(i).is_some_and(|w| w.is("pr"));
    let verb = argv.get(i + 1)?;
    (is_pr
        && ["create", "edit", "comment", "review", "merge"]
            .iter()
            .any(|v| verb.is(v)))
    .then(|| argv.get(i + 2..).unwrap_or(&[]))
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
    #[allow(clippy::type_complexity)]
    let (rest, hops, text_flags, file_flags, value_letters, attached, subject): (
        &[Word],
        Vec<&Word>,
        &[&str],
        &[&str],
        &str,
        &str,
        _,
    ) = if program == "git" {
        let git = GitInvocation::parse(argv)?;
        if !matches!(git.sub_name()?, "commit" | "merge" | "tag") {
            return None;
        }
        (
            git.args,
            git.c_hops.clone(),
            &["-m", "--message"],
            &["-F", "--file", "-t", "--template"],
            // Short options of commit, merge and tag that take a value.
            "mFtcC",
            "Su",
            "a git commit",
        )
    } else if program == "gh"
        && let Some(rest) = gh_pr_args(argv)
    {
        (
            rest,
            Vec::new(),
            &["-t", "--title", "-b", "--body", "--subject"],
            &["-F", "--body-file"],
            "tbFBHaAlmMprRwTj",
            "",
            "a pull-request description",
        )
    } else {
        return None;
    };
    let mut out = Vec::new();
    for v in option_values(rest, text_flags, value_letters, attached) {
        // A value that depends on an expansion ("$(cat <<EOF ...)") is
        // checked as written: the message text is in it.
        out.push(Text {
            text: v.text,
            from: "the command line".into(),
        });
    }
    let files: Vec<String> = option_values(rest, file_flags, value_letters, attached)
        .into_iter()
        .filter(|v| v.literal)
        .map(|v| v.text)
        .collect();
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

#[cfg(test)]
mod tests {
    use super::*;

    fn w(s: &str) -> Vec<Word> {
        s.split_whitespace().map(Word::lit).collect()
    }

    fn vals(s: &str) -> Vec<String> {
        option_values(&w(s), &["-m", "--message"], "mFtcC", "Su")
            .into_iter()
            .map(|v| v.text)
            .collect()
    }

    #[test]
    fn clustered_and_attached_message_flags_are_read() {
        assert_eq!(vals("-m a"), ["a"]);
        assert_eq!(vals("-am a"), ["a"]);
        assert_eq!(vals("-sam a"), ["a"]);
        assert_eq!(vals("-amx"), ["x"]);
        assert_eq!(vals("--message=a --message b"), ["a", "b"]);
        // A value letter before m takes the rest: -Cm reuses commit "m".
        assert_eq!(vals("-Cm a"), Vec::<String>::new());
        // -S takes only an attached key id, so -S -m still reads -m.
        assert_eq!(vals("-S -m a"), ["a"]);
        assert_eq!(vals("-- -m a"), Vec::<String>::new());
    }

    #[test]
    fn gh_global_repo_option_is_skipped() {
        assert!(gh_pr_args(&w("gh -R o/r pr create -b x")).is_some());
        assert!(gh_pr_args(&w("gh --repo=o/r pr edit 1")).is_some());
        assert!(gh_pr_args(&w("gh pr merge 1 --body x")).is_some());
        assert!(gh_pr_args(&w("gh pr list")).is_none());
        assert!(gh_pr_args(&w("gh issue create")).is_none());
    }
}
