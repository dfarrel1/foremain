//! `foremain code-claims check` (design 29.5): re-read every code claim in a
//! text at a commit, count failures per claim, and hold the repo when a
//! claim fails a second time. The rules are in [`foremain_core::code_claims`].

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use clap::{Arg, ArgMatches, Command};
use foremain_core::code_claims::{self, Claim, Counts};
use foremain_sys::proc::Outcome;

use crate::hook::{facts, state};
use crate::repo::{Ctx, Io};
use crate::say;

/// Exit code when a claim failed for the second time: re-plan, do not retry.
pub const EXIT_REPLAN: u8 = 3;

/// The `code-claims` command group.
pub fn command() -> Command {
    Command::new("code-claims")
        .about("Check code claims (\"X does Y\", cited as path:line) at a commit (design 29.5)")
        .subcommand_required(true)
        .subcommand(
            Command::new("check")
                .about("Re-read each `code: path:line `quote` what it does` line at a commit")
                .arg(
                    Arg::new("file")
                        .value_name("FILE")
                        .help("The text holding the claims (a reply, PR body, track record); - or nothing for standard input"),
                )
                .arg(
                    Arg::new("rev")
                        .long("rev")
                        .value_name("REV")
                        .default_value("HEAD")
                        .help("The commit the cited files are read at"),
                )
                .arg(
                    crate::output::json_flag()
                        .help("Print the result as JSON"),
                ),
        )
}

/// Where the failure counts of the repo whose main checkout is `main` live.
pub fn counts_path(state_dir: &Path, main: &Path) -> PathBuf {
    let id = foremain_core::converge::sha256_hex(main.display().to_string().as_bytes());
    state_dir
        .join("code-claims")
        .join(format!("{}.json", &id[..16]))
}

/// The repo's failure counts; empty when none are recorded.
pub fn load_counts(path: &Path) -> Counts {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

/// The claims holding the repo whose main checkout is `main`, if any.
pub fn held(main: &Path) -> Vec<String> {
    state::state_dir()
        .map(|d| load_counts(&counts_path(&d, main)))
        .map_or_default(|c| c.held().into_iter().map(str::to_owned).collect())
}

fn file_at(dir: &Path, rev: &str, path: &str) -> Option<String> {
    match foremain_git::git(
        ["show", &format!("{rev}:{path}")],
        Some(dir),
        Duration::from_secs(30),
    ) {
        Outcome::Success(o) => Some(o.stdout),
        _ => None,
    }
}

fn read_input(ctx: &Ctx, file: Option<&str>) -> Result<String, String> {
    match file {
        None | Some("-") => {
            let mut s = String::new();
            std::io::stdin()
                .read_to_string(&mut s)
                .map(|_| s)
                .map_err(|e| format!("reading standard input: {e}"))
        }
        Some(f) => std::fs::read_to_string(crate::repo::resolve(&ctx.cwd, f))
            .map_err(|e| format!("reading {f}: {e}")),
    }
}

/// The text form of a check: each claim, each malformed line, or a note
/// that there were none.
fn say_results(
    io: &mut Io<'_>,
    results: &[(&Claim, Option<String>)],
    malformed: &[code_claims::Malformed],
) {
    for (c, why) in results {
        match why {
            None => say!(io.out, "stands: {}", c.text),
            Some(w) => say!(
                io.out,
                "fails: {}\n  what: {w}\n  why: a claim stands only while the cited lines say what it quotes\n  fix: re-read {} and correct the citation or the claim, then run foremain code-claims check again",
                c.text,
                c.path
            ),
        }
    }
    for b in malformed {
        say!(
            io.out,
            "malformed: {}\n  what: {}\n  fix: write it as code: <path>:<line> `<the code>` <what it does>",
            b.text,
            b.why
        );
    }
    if results.is_empty() && malformed.is_empty() {
        say!(
            io.out,
            "no code claims found (lines starting `code: path:line`)"
        );
    }
}

/// Run `foremain code-claims <verb>`.
pub fn run(m: &ArgMatches, ctx: &Ctx, io: &mut Io<'_>) -> u8 {
    let Some(("check", cm)) = m.subcommand() else {
        return 2;
    };
    let text = match read_input(ctx, cm.get_one::<String>("file").map(String::as_str)) {
        Ok(t) => t,
        Err(e) => {
            say!(
                io.err,
                "foremain code-claims check: {e}\nwhy: the claims are read from that text\nfix: name a readable file, or pipe the text in"
            );
            return 1;
        }
    };
    let rev = cm.get_one::<String>("rev").map_or("HEAD", String::as_str);
    let Some(tree) = facts::tree_of(&ctx.cwd) else {
        say!(
            io.err,
            "foremain code-claims check: this directory is not in a git work tree\nwhy: cited paths are read from the repository at {rev}\nfix: cd into the repository the claims cite"
        );
        return 1;
    };
    let (found, malformed) = code_claims::parse(&text);
    let results: Vec<(&Claim, Option<String>)> = found
        .iter()
        .map(|c| {
            (
                c,
                code_claims::check(c, file_at(&tree.toplevel, rev, &c.path).as_deref()),
            )
        })
        .collect();
    let path = state::state_dir_in(|k| ctx.var(k)).map(|d| counts_path(&d, &tree.main));
    let mut counts = path.as_deref().map_or_default(load_counts);
    let flags: Vec<(&Claim, bool)> = results.iter().map(|(c, why)| (*c, why.is_none())).collect();
    counts.record(&flags);
    if let Some(p) = &path {
        let saved = serde_json::to_vec(&counts)
            .map_err(std::io::Error::other)
            .and_then(|b| state::write_private(p, &b));
        if let Err(e) = saved {
            say!(
                io.err,
                "foremain code-claims check: could not save failure counts to {}: {e}",
                p.display()
            );
        }
    }
    if cm.get_flag("json") {
        let v = serde_json::json!({
            "rev": rev,
            "code_claims": results.iter().map(|(c, why)| serde_json::json!({
                "claim": c.text, "path": c.path, "start": c.start, "end": c.end,
                "stands": why.is_none(), "why": why,
                "fails": counts.fails.get(&c.key()).copied().unwrap_or(0),
            })).collect::<Vec<_>>(),
            "malformed": malformed.iter().map(|b| serde_json::json!({"line": b.text, "why": b.why})).collect::<Vec<_>>(),
            "replan": counts.held(),
        });
        say!(
            io.out,
            "{}",
            crate::output::stamped(foremain_core::schema::Output::CodeClaims, &v)
        );
    } else {
        say_results(io, &results, &malformed);
    }
    // A run in which every claim stands clears the counts, so a hold left
    // here always comes with a failure in this run.
    let held = counts.held();
    if !held.is_empty() {
        for c in held {
            say!(
                io.err,
                "foremain code-claims check: {}",
                code_claims::replan_text(c)
            );
        }
        return EXIT_REPLAN;
    }
    if results.iter().any(|(_, w)| w.is_some()) || !malformed.is_empty() {
        return 1;
    }
    0
}
