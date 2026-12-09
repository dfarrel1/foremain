//! `foremain next-id [adr|finding]`: the next free record number across
//! every remote-tracking ref and every local branch.

use std::process::ExitCode;

use clap::{Arg, ArgAction, ArgMatches, Command};
use foremain_core::records::{self, Claim, Kind, Layout};

use super::common::{Repo, git, git_t, net_timeout, refuse};

/// The `next-id` command.
pub fn command() -> Command {
    Command::new("next-id")
        .about("Next free record number across every remote branch")
        .arg(
            Arg::new("kind")
                .value_name("KIND")
                .help("adr or finding; print only that kind's next number"),
        )
        .arg(
            Arg::new("collisions")
                .long("collisions")
                .action(ArgAction::SetTrue)
                .help("Print only numbers two different documents claim"),
        )
        .arg(
            Arg::new("fetch")
                .long("fetch")
                .action(ArgAction::SetTrue)
                .help("git fetch --all first (slower, current)"),
        )
        .arg(crate::output::json_flag().help("Print the answer as JSON"))
}

fn layout(repo: &Repo) -> Layout {
    let d = Layout::default();
    let pick = |key: &str, def: &str| {
        repo.config
            .records
            .get(key)
            .map_or(def, String::as_str)
            .trim_end_matches('/')
            .to_owned()
    };
    Layout {
        adr_dir: pick("adr_dir", &d.adr_dir),
        findings_dir: pick("findings_dir", &d.findings_dir),
    }
}

/// Every record file on every ref.
fn claims_on(repo: &Repo, layout: &Layout, refs: &[&str]) -> Vec<Claim> {
    let mut claims = Vec::new();
    for r in refs {
        let short = r.strip_prefix("refs/remotes/").map_or_else(
            || r.strip_prefix("refs/").unwrap_or(r).to_owned(),
            str::to_owned,
        );
        let args = [
            "ls-tree",
            "-r",
            "--name-only",
            r,
            "--",
            &layout.adr_dir,
            &layout.findings_dir,
        ];
        if let Ok(out) = git(&repo.main, &args) {
            claims.extend(
                out.lines()
                    .filter_map(|p| records::parse_path(layout, p, &short)),
            );
        }
    }
    claims
}

/// Run `foremain next-id`.
pub fn run(m: &ArgMatches, sys: &crate::repo::Ctx) -> ExitCode {
    let cmd = "next-id";
    let kind = match m.get_one::<String>("kind") {
        None => None,
        Some(k) => match Kind::parse(k) {
            Some(k) => Some(k),
            None => {
                return refuse(
                    cmd,
                    &format!("unknown record kind {k:?}"),
                    "next-id numbers ADRs and findings",
                    "foremain next-id adr, or foremain next-id finding",
                );
            }
        },
    };
    let repo = match Repo::here(cmd) {
        Ok(r) => r,
        Err(code) => return code,
    };
    if m.get_flag("fetch") {
        eprintln!("fetching all remotes (the slow, current answer)...");
        if let Err(e) = git_t(
            &repo.main,
            &["fetch", "--all", "--quiet"],
            net_timeout(&sys.vars),
        ) {
            return refuse(
                cmd,
                "git fetch --all failed",
                &e,
                "re-run without --fetch for the answer from your last fetch, or fix access to the remote",
            );
        }
    }
    let layout = layout(&repo);
    let refs = match git(
        &repo.main,
        &[
            "for-each-ref",
            "--format=%(refname)",
            "refs/remotes/",
            "refs/heads/",
        ],
    ) {
        Ok(r) => r,
        Err(e) => {
            return refuse(
                cmd,
                "could not list refs",
                &e,
                "run git for-each-ref in the repository and fix what it reports",
            );
        }
    };
    let refs: Vec<&str> = refs
        .lines()
        .filter(|r| !r.is_empty() && !r.ends_with("/HEAD"))
        .collect();
    let mut claims = claims_on(&repo, &layout, &refs);
    claims.sort();
    claims.dedup();
    let report = records::summarize(&claims, refs.len(), &repo.trunk());
    if m.get_flag("json") {
        println!(
            "{}",
            serde_json::to_string_pretty(&crate::output::stamped(
                foremain_core::schema::Output::NextId,
                &report
            ))
            .unwrap_or_default()
        );
    } else if m.get_flag("collisions") {
        let c = records::render_collisions(&report);
        print!(
            "{}",
            if c.is_empty() {
                "no collisions\n".to_owned()
            } else {
                c
            }
        );
    } else if let Some(k) = kind {
        eprint!("{}", records::render_collisions(&report));
        println!("{}", report.kind(k).next);
    } else {
        print!("{}", records::render(&report, &repo.remotes()));
    }
    ExitCode::SUCCESS
}
