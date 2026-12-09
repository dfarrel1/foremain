//! `foremain pr overlap [<branch>]`: open pull requests that conflict with
//! trunk, overlap a branch, or share files with each other.

use clap::{Arg, ArgAction, ArgMatches, Command};
use foremain_core::overlap::{self, PrFacts};

use super::common::{Repo, git, git_t, net_timeout, refuse_to};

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
        .arg(crate::output::json_flag().help("Print the findings as JSON"))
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
fn open_prs(
    forge: &dyn foremain_forge::Forge,
    io: &mut crate::repo::Io<'_>,
) -> Result<Vec<(u64, String)>, u8> {
    let cmd = "pr overlap";
    if forge.kind() == foremain_forge::Kind::Git {
        return Err(refuse_to(
            io.err,
            cmd,
            &format!(
                "{} is plain git: there are no open pull requests to compare",
                forge.target()
            ),
            "overlap over pushed branches is designed, not built (design 5.2)",
            "declare the forge in .foremain.yaml (`forge: {kind: github|forgejo|gitea}`) if the remote has one",
        ));
    }
    let prs = forge
        .pr_list(&foremain_forge::PrQuery::new(foremain_forge::StateFilter::Open).limit(200))
        .map_err(|e| {
            if e.kind == foremain_forge::ErrorKind::NotInstalled {
                refuse_to(
                    io.err,
                    cmd,
                    &e.what,
                    "open pull requests are listed through the GitHub CLI",
                    "install the GitHub CLI and run gh auth login",
                )
            } else {
                refuse_to(
                    io.err,
                    cmd,
                    "could not list pull requests",
                    &format!("{}: {}", e.what, e.why),
                    &e.fix,
                )
            }
        })?;
    Ok(prs.into_iter().map(|p| (p.number, p.head)).collect())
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
pub fn run(m: &ArgMatches, sys: &crate::repo::Ctx, io: &mut crate::repo::Io<'_>) -> u8 {
    let cmd = "pr overlap";
    let repo = match Repo::here_in(cmd, &sys.cwd, io.err) {
        Ok(r) => r,
        Err(code) => return code,
    };
    let Some(remote) = repo.remotes().into_iter().next() else {
        return refuse_to(
            io.err,
            cmd,
            "no remote",
            "open pull requests live on a remote",
            "git remote add origin <url>",
        );
    };
    let detected = match crate::forge_cmd::detect_for(&repo.main, &remote, &repo.config, &sys.vars)
    {
        Ok(d) => d,
        Err(e) => return refuse_to(io.err, cmd, &e.what, &e.why, &e.fix),
    };
    if let Err(e) = git_t(
        &repo.main,
        &["fetch", "--quiet", &remote],
        net_timeout(&sys.vars),
    ) {
        return refuse_to(
            io.err,
            cmd,
            "fetch failed",
            &e,
            &format!("check access to {remote}; a stale answer is not given"),
        );
    }
    let prs = match open_prs(detected.forge.as_ref(), io) {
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
                    return refuse_to(
                        io.err,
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
        crate::say!(
            io.out,
            "{}",
            serde_json::to_string_pretty(&findings).unwrap_or_default()
        );
    } else if findings.is_empty() {
        crate::say!(
            io.out,
            "no conflicts with {base} and no shared files across {} open pull request(s)",
            facts.len()
        );
    } else {
        for f in &findings {
            crate::say!(io.out, "{}", f.line());
        }
    }
    0
}
