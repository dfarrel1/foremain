//! `guard.home-root` (design 9 and 13.3): refuse a command that would make a
//! new entry directly in the home folder, with the path to use instead.
//!
//! A home folder fills with build folders and stray files one session at a
//! time, and nobody owns them after the session ends. The guard reads five
//! ways a command makes a top-level entry: a cargo build folder
//! (`CARGO_TARGET_DIR`, `--target-dir`), `mkdir`, `git clone` and
//! `git worktree add`, an output option (`-o`, `--out`, `--output`) given a
//! path, and a shell redirection. An entry that already exists is not
//! refused, nor is anything inside one.
//!
//! One command passes with a stated reason:
//! `FOREMAIN_ALLOW=home-root FOREMAIN_REASON='<why>' <command>`.

use super::{Facts, GuardContext, GuardId, Refusal, command_allows, shown};
use crate::command::{ParsedCommand, SimpleCommand, Word};

/// What kind of entry a command would make.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Made {
    /// A cargo build folder.
    Build,
    /// A folder.
    Folder,
    /// A clone or a worktree.
    Checkout,
    /// A file.
    File,
}

impl Made {
    fn instead(self) -> &'static str {
        match self {
            Made::Build => {
                "leave CARGO_TARGET_DIR unset (the build goes in the worktree's own target/), or use a folder under ~/.cache, such as ~/.cache/cargo-target/<name>"
            }
            Made::Folder => {
                "make it in the session's scratch folder ($TMPDIR), or inside the worktree or project it belongs to"
            }
            Made::Checkout => {
                "clone under ~/src/<host>/<owner>/<repo>, and add worktrees in the repository's worktrees folder"
            }
            Made::File => {
                "write it to the session's scratch folder ($TMPDIR), or inside the worktree"
            }
        }
    }
}

/// The absolute path `value` names from `cwd`, with `~`, `$HOME` and
/// `${HOME}` expanded.
fn path_of(ctx: &GuardContext, value: &str) -> Option<String> {
    let home = ctx.home.as_deref()?;
    let v = value
        .strip_prefix("$HOME")
        .or_else(|| value.strip_prefix("${HOME}"))
        .map_or_else(|| value.to_owned(), |rest| format!("{home}{rest}"));
    ctx.resolve(&ctx.cwd, &v)
}

/// The home folder's entry `path` is in or is (`/home/p/x` for
/// `/home/p/x/y`): the one a command making `path` would create when it is
/// missing (`mkdir -p`, a build folder, a clone all make their parents).
fn top_entry(ctx: &GuardContext, path: &str) -> Option<String> {
    let home = ctx.home.as_deref()?.trim_end_matches('/');
    let rest = path.strip_prefix(home)?.strip_prefix('/')?;
    let first = rest.split('/').next().filter(|f| !f.is_empty())?;
    Some(format!("{home}/{first}"))
}

/// True when the value names a path explicitly (not a bare word such as
/// `ps -o pid`).
fn explicit(value: &str) -> bool {
    value.starts_with('/')
        || value.starts_with('~')
        || value.starts_with("$HOME")
        || value.starts_with("${HOME}")
        || value.starts_with("./")
}

/// Each (value, kind) the command would create.
fn candidates(cmd: &SimpleCommand) -> Vec<(String, Made)> {
    let mut out = Vec::new();
    let (env, argv) = cmd.effective();
    for (k, v) in &env {
        if k == "CARGO_TARGET_DIR" {
            out.push((v.text().to_owned(), Made::Build));
        }
    }
    let words: Vec<&str> = argv.iter().map(Word::text).collect();
    let first = words.first().map_or("", |w| crate::command::basename(w));
    match first {
        "export" => {
            for w in &words[1..] {
                if let Some(v) = w.strip_prefix("CARGO_TARGET_DIR=") {
                    out.push((v.to_owned(), Made::Build));
                }
            }
        }
        "mkdir" => {
            let mut opts = true;
            let mut skip = false;
            for w in &words[1..] {
                if skip {
                    skip = false;
                } else if opts && *w == "--" {
                    opts = false;
                } else if opts && (*w == "-m" || *w == "--mode") {
                    skip = true;
                } else if opts && w.starts_with('-') {
                } else {
                    out.push(((*w).to_owned(), Made::Folder));
                }
            }
        }
        "git" => {
            // The first word after the subcommand that is not a flag, past
            // `git -C <dir>` and the like.
            let mut i = 1;
            while i < words.len() && words[i].starts_with('-') {
                i += if matches!(words[i], "-C" | "-c") {
                    2
                } else {
                    1
                };
            }
            let rest: Vec<&str> = words.get(i + 1..).unwrap_or_default().to_vec();
            let plain: Vec<&str> = rest
                .iter()
                .copied()
                .filter(|w| !w.starts_with('-'))
                .collect();
            match words.get(i).copied() {
                Some("clone") if plain.len() >= 2 => {
                    out.push((plain[1].to_owned(), Made::Checkout));
                }
                // No destination: the repository's name, in the current folder.
                Some("clone") if plain.len() == 1 => {
                    let name = plain[0]
                        .trim_end_matches('/')
                        .rsplit(['/', ':'])
                        .next()
                        .unwrap_or("")
                        .trim_end_matches(".git");
                    if !name.is_empty() {
                        out.push((name.to_owned(), Made::Checkout));
                    }
                }
                Some("worktree") if plain.first() == Some(&"add") && plain.len() >= 2 => {
                    out.push((plain[1].to_owned(), Made::Checkout));
                }
                _ => {}
            }
        }
        _ => {}
    }
    for (i, w) in words.iter().enumerate().skip(1) {
        if let Some(v) = w.strip_prefix("--target-dir=") {
            out.push((v.to_owned(), Made::Build));
        } else if *w == "--target-dir" {
            if let Some(v) = words.get(i + 1) {
                out.push(((*v).to_owned(), Made::Build));
            }
        } else if let Some(v) = w
            .strip_prefix("--out=")
            .or_else(|| w.strip_prefix("--output="))
        {
            if explicit(v) {
                out.push((v.to_owned(), Made::File));
            }
        } else if matches!(*w, "-o" | "--out" | "--output")
            && let Some(v) = words.get(i + 1)
            && explicit(v)
        {
            out.push(((*v).to_owned(), Made::File));
        }
    }
    for w in &cmd.writes {
        out.push((w.text().to_owned(), Made::File));
    }
    out
}

/// Decide a shell command.
pub fn check(parsed: &ParsedCommand, ctx: &GuardContext, facts: &dyn Facts) -> Option<Refusal> {
    ctx.home.as_deref()?;
    for cmd in &parsed.commands {
        for (value, made) in candidates(cmd) {
            if value.is_empty() || value.starts_with("/dev/") {
                continue;
            }
            let Some(path) = path_of(ctx, &value) else {
                continue;
            };
            let Some(entry) = top_entry(ctx, &path) else {
                continue;
            };
            if facts.exists(&entry) {
                continue;
            }
            if command_allows(cmd, GuardId::HomeRoot) && super::stated_reason(cmd) {
                continue;
            }
            let text = format!(
                "Refused: this would make a new entry in the home folder: {entry}\nCommand: {}\n\n\
Why: the home folder is the person's own space. New folders and files there\n\
outlive the session that made them, nobody owns them afterwards, and they\n\
fill the disk (cargo build folders are gigabytes each).\n\n\
Instead: {}.\n\n\
If it must go there, run it again with the reason stated:\n  \
FOREMAIN_ALLOW=home-root FOREMAIN_REASON='<why>' <command>",
                shown(cmd),
                made.instead()
            );
            return Some(Refusal {
                guard: GuardId::HomeRoot,
                what: format!("new entry in the home folder: {entry}"),
                text,
            });
        }
    }
    None
}
