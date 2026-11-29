//! `foremain pr overlap [<branch>]`: open pull requests that conflict with
//! trunk, overlap a branch, or share files with each other.

use std::process::ExitCode;

use clap::{Arg, ArgAction, ArgMatches, Command};
use foremain_core::overlap::{self, PrFacts};

use super::common::{Repo, gh, git, git_t, net_timeout, refuse};

/// The `overlap` verb.
pub fn command() -> Command {
    Command::new("overlap")
        .about("Predict which open PRs conflict with trunk and each other")
        .arg(
            Arg::new("branch")
                .value_name("BRANCH")
                .help("Report only the PRs that change the same files as this branch"),
        )
        .arg(
            Arg::new("ignore")
                .long("ignore")
                .value_name("PATH")
                .action(ArgAction::Append)
                .help("A file never reported as shared (repeatable) [default: README.md]"),
        )
        .arg(
            Arg::new("json")
                .long("json")
                .action(ArgAction::SetTrue)
                .help("Print the findings as JSON"),
        )
}

fn files(repo: &Repo, base: &str, head: &str) -> Result<Vec<String>, String> {
    git(
        &repo.main,
        &["diff", "--name-only", &format!("{base}...{head}")],
    )
    .map(|o| {
        o.lines()
            .filter(|l| !l.is_empty())
            .map(str::to_owned)
            .collect()
    })
}

fn conflicts(repo: &Repo, base: &str, head: &str) -> Result<bool, String> {
    match foremain_git::git(
        ["merge-tree", "--write-tree", base, head],
        Some(&repo.main),
        super::common::GIT_TIMEOUT,
    ) {
        foremain_git::Outcome::Success(_) => Ok(false),
        foremain_git::Outcome::Failed(o) if o.code == Some(1) => Ok(true),
        other => Err(super::common::describe("git merge-tree", &other)),
    }
}

/// The open pull requests' numbers and head branches, or the refusal.
fn open_prs(repo: &Repo, slug: &str) -> Result<Vec<(u64, String)>, ExitCode> {
    let cmd = "pr overlap";
    let args = [
        "pr",
        "list",
        "--repo",
        slug,
        "--state",
        "open",
        "--limit",
        "200",
        "--json",
        "number,headRefName",
    ];
    let out = match gh(&repo.main, &args) {
        Ok(Some(o)) => o,
        Ok(None) => {
            return Err(refuse(
                cmd,
                "gh not found on PATH",
                "open pull requests are listed through the GitHub CLI",
                "install the GitHub CLI and run gh auth login",
            ));
        }
        Err(e) => {
            return Err(refuse(
                cmd,
                "could not list pull requests",
                &e,
                "run gh auth status and fix what it reports",
            ));
        }
    };
    let prs: Vec<serde_json::Value> = serde_json::from_str(&out).map_err(|e| {
        refuse(
            cmd,
            "gh printed something that is not a JSON list",
            &e.to_string(),
            "run the gh command by hand and check its output",
        )
    })?;
    Ok(prs
        .iter()
        .filter_map(|p| Some((p["number"].as_u64()?, p["headRefName"].as_str()?.to_owned())))
        .collect())
}

fn pr_facts(repo: &Repo, remote: &str, base: &str, number: u64, branch: String) -> PrFacts {
    let head = format!("{remote}/{branch}");
    if repo.has_ref(&format!("refs/remotes/{head}")) {
        PrFacts {
            number,
            files: files(repo, base, &head),
            conflicts: conflicts(repo, base, &head),
            branch,
        }
    } else {
        let why = format!("{head} is not fetched (a pull request from a fork?)");
        PrFacts {
            number,
            branch,
            files: Err(why.clone()),
            conflicts: Err(why),
        }
    }
}

/// Run `foremain pr overlap`.
pub fn run(m: &ArgMatches) -> ExitCode {
    let cmd = "pr overlap";
    let repo = match Repo::here(cmd) {
        Ok(r) => r,
        Err(code) => return code,
    };
    let Some(remote) = repo.remotes().into_iter().next() else {
        return refuse(
            cmd,
            "no remote",
            "open pull requests live on a remote",
            "git remote add origin <url>",
        );
    };
    let Some(slug) = repo.slug(&remote) else {
        return refuse(
            cmd,
            &format!("cannot tell the repository of remote {remote}"),
            "gh needs owner/name",
            "check git remote get-url origin",
        );
    };
    if let Err(e) = git_t(&repo.main, &["fetch", "--quiet", &remote], net_timeout()) {
        return refuse(
            cmd,
            "fetch failed",
            &e,
            &format!("check access to {remote}; a stale answer is not given"),
        );
    }
    let prs = match open_prs(&repo, &slug) {
        Ok(p) => p,
        Err(code) => return code,
    };
    let base = format!("{remote}/{}", repo.trunk());
    let facts: Vec<PrFacts> = prs
        .into_iter()
        .map(|(n, b)| pr_facts(&repo, &remote, &base, n, b))
        .collect();
    let ignore: Vec<String> = m
        .get_many::<String>("ignore")
        .map_or_else(|| vec!["README.md".to_owned()], |v| v.cloned().collect());
    let mine = match m.get_one::<String>("branch") {
        None => None,
        Some(b) => {
            let remote_b = format!("{remote}/{b}");
            let head = if repo.has_ref(&format!("refs/remotes/{remote_b}")) {
                remote_b
            } else {
                b.clone()
            };
            match files(&repo, &base, &head) {
                Ok(f) => Some(f),
                Err(e) => {
                    return refuse(
                        cmd,
                        &format!("cannot diff {b} against {base}"),
                        &e,
                        "name a branch that exists locally or on the remote",
                    );
                }
            }
        }
    };
    let findings = overlap::analyze(&facts, &ignore, mine.as_deref());
    if m.get_flag("json") {
        println!(
            "{}",
            serde_json::to_string_pretty(&findings).unwrap_or_default()
        );
    } else if findings.is_empty() {
        println!(
            "no conflicts with {base} and no shared files across {} open pull request(s)",
            facts.len()
        );
    } else {
        for f in &findings {
            println!("{}", f.line());
        }
    }
    ExitCode::SUCCESS
}
