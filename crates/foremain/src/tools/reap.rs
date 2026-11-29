//! `foremain worktree reap [--apply]`: gather the facts, let
//! `foremain_core::reap` decide, and on `--apply` (after a confirmation) do
//! exactly what the plan says.

use std::fs;
use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Arg, ArgAction, ArgMatches, Command};
use foremain_core::git_text::{self, StatusSummary};
use foremain_core::reap::{
    self, Action, BranchDelete, MergeState, PlanRow, ReapOptions, RemoteCopy, WorktreeFacts,
};
use serde_json::json;

use super::common::{Repo, gh, git, git_t, net_timeout, now_secs, refuse};
use super::procs;

/// Walk at most this many entries when measuring idle age.
const IDLE_WALK_LIMIT: usize = 200_000;

/// The `reap` verb.
pub fn command() -> Command {
    Command::new("reap")
        .about("Remove worktrees whose work is proven safe elsewhere; dry run by default")
        .arg(flag("apply", "Do what the plan says, after a confirmation"))
        .arg(flag("yes", "Confirm --apply without a prompt").short('y'))
        .arg(flag(
            "allow-ignored",
            "Gitignored files do not hold a worktree (they are build output)",
        ))
        .arg(
            Arg::new("idle-days")
                .long("idle-days")
                .value_name("N")
                .value_parser(clap::value_parser!(u64))
                .help("Also remove clean worktrees whose unmerged branch is fully pushed, once idle more than N days; the branch is kept"),
        )
        .arg(flag(
            "skip-open-prs",
            "Never touch a worktree whose branch has an open pull request (needs gh)",
        ))
        .arg(flag("keep-branches", "Remove worktrees but keep every local branch"))
        .arg(flag("json", "Print the plan as JSON"))
}

fn flag(name: &'static str, help: &'static str) -> Arg {
    Arg::new(name)
        .long(name)
        .action(ArgAction::SetTrue)
        .help(help)
}

struct Remotes {
    trunk: String,
    names: Vec<String>,
    /// Remotes whose trunk was fetched and has a ref.
    usable: Vec<String>,
    /// Why each other remote cannot be compared against.
    problems: Vec<String>,
    gh: bool,
}

fn gather_remotes(repo: &Repo) -> Remotes {
    let trunk = repo.trunk();
    let names = repo.remotes();
    let mut usable = Vec::new();
    let mut problems = Vec::new();
    for r in &names {
        if let Err(e) = git_t(&repo.main, &["fetch", "--quiet", r, &trunk], net_timeout()) {
            problems.push(format!("fetch of {r}/{trunk} failed ({e})"));
            continue;
        }
        if repo.has_ref(&format!("refs/remotes/{r}/{trunk}")) {
            usable.push(r.clone());
        } else {
            problems.push(format!("no {r}/{trunk} ref"));
        }
    }
    if names.is_empty() {
        problems.push("no remote, so no merge into a trunk can be proven".to_owned());
    }
    let gh = !matches!(
        foremain_git::run(
            "gh",
            ["--version"],
            None,
            std::time::Duration::from_secs(10)
        ),
        foremain_git::Outcome::NotFound
    );
    Remotes {
        trunk,
        names,
        usable,
        problems,
        gh,
    }
}

fn branch_merge(repo: &Repo, rm: &Remotes, branch: &str) -> MergeState {
    let mut best: Option<(usize, String)> = None;
    let mut problems = rm.problems.clone();
    for r in &rm.usable {
        let against = format!("{r}/{}", rm.trunk);
        match git(
            &repo.main,
            &["cherry", &against, &format!("refs/heads/{branch}")],
        ) {
            Ok(out) => {
                let n = git_text::cherry_unmerged(&out);
                if best.as_ref().is_none_or(|(b, _)| n < *b) {
                    best = Some((n, against));
                }
            }
            Err(e) => problems.push(format!("git cherry against {against} failed ({e})")),
        }
    }
    let state = match best {
        Some((0, against)) => {
            return MergeState::Merged {
                how: format!("every commit's patch is in {against}"),
                pr: None,
            };
        }
        Some((commits, against)) => MergeState::Unmerged { commits, against },
        None => MergeState::Unknown {
            why: problems.join("; "),
        },
    };
    // git cherry cannot see a multi-commit branch that was squash-merged.
    // Second proof: a merged pull request whose head is exactly this tip.
    merged_pr(repo, rm, branch).map_or(state, |(n, slug)| MergeState::Merged {
        how: format!("merged into {slug}"),
        pr: Some(n),
    })
}

fn merged_pr(repo: &Repo, rm: &Remotes, branch: &str) -> Option<(u64, String)> {
    if !rm.gh {
        return None;
    }
    let tip = git(&repo.main, &["rev-parse", &format!("refs/heads/{branch}")]).ok()?;
    let tip = tip.trim();
    for r in &rm.names {
        let Some(slug) = repo.slug(r) else { continue };
        let Ok(Some(out)) = gh(
            &repo.main,
            &[
                "pr",
                "list",
                "--repo",
                &slug,
                "--state",
                "merged",
                "--head",
                branch,
                "--json",
                "number,headRefOid",
            ],
        ) else {
            continue;
        };
        let Ok(serde_json::Value::Array(prs)) = serde_json::from_str(&out) else {
            continue;
        };
        for p in prs {
            if p["headRefOid"].as_str() == Some(tip)
                && let Some(n) = p["number"].as_u64()
            {
                return Some((n, slug));
            }
        }
    }
    None
}

fn open_pr(repo: &Repo, rm: &Remotes, branch: &str) -> Option<u64> {
    if !rm.gh {
        return None;
    }
    for r in &rm.names {
        let Some(slug) = repo.slug(r) else { continue };
        if let Ok(Some(out)) = gh(
            &repo.main,
            &[
                "pr", "list", "--repo", &slug, "--state", "open", "--head", branch, "--json",
                "number",
            ],
        ) && let Ok(serde_json::Value::Array(prs)) = serde_json::from_str(&out)
            && let Some(n) = prs.first().and_then(|p| p["number"].as_u64())
        {
            return Some(n);
        }
    }
    None
}

fn detached_merge(repo: &Repo, rm: &Remotes, head: &str) -> MergeState {
    let mut problems = rm.problems.clone();
    let mut compared = Vec::new();
    for r in &rm.usable {
        let against = format!("{r}/{}", rm.trunk);
        match foremain_git::git(
            ["merge-base", "--is-ancestor", head, &against],
            Some(&repo.main),
            super::common::GIT_TIMEOUT,
        ) {
            foremain_git::Outcome::Success(_) => {
                return MergeState::Merged {
                    how: against,
                    pr: None,
                };
            }
            foremain_git::Outcome::Failed(o) if o.code == Some(1) => compared.push(against),
            other => problems.push(super::common::describe("git merge-base", &other)),
        }
    }
    if compared.is_empty() {
        MergeState::Unknown {
            why: problems.join("; "),
        }
    } else {
        MergeState::Unmerged {
            commits: 0,
            against: compared.join(", "),
        }
    }
}

fn remote_copy(repo: &Repo, rm: &Remotes, branch: &str) -> Option<RemoteCopy> {
    let mut best: Option<RemoteCopy> = None;
    for r in &rm.names {
        let rr = format!("{r}/{branch}");
        if !repo.has_ref(&format!("refs/remotes/{rr}")) {
            continue;
        }
        let Ok(n) = git(
            &repo.main,
            &["rev-list", "--count", &format!("{rr}..refs/heads/{branch}")],
        ) else {
            continue;
        };
        let ahead = n.trim().parse().unwrap_or(usize::MAX);
        if best.as_ref().is_none_or(|b| ahead < b.ahead) {
            best = Some(RemoteCopy {
                remote_ref: rr,
                ahead,
            });
        }
    }
    best
}

/// Whole days since the newest file or directory under `dir` changed.
fn idle_days(dir: &Path, now: u64) -> Option<u64> {
    let mut newest = 0u64;
    let mut seen = 0usize;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let rd = fs::read_dir(&d).ok()?;
        for e in rd.flatten() {
            seen += 1;
            if seen > IDLE_WALK_LIMIT {
                return None;
            }
            let Ok(m) = fs::symlink_metadata(e.path()) else {
                continue;
            };
            if let Some(t) = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            {
                newest = newest.max(t.as_secs());
            }
            if m.is_dir() {
                stack.push(e.path());
            }
        }
    }
    (newest > 0).then(|| now.saturating_sub(newest) / 86_400)
}

/// What every worktree's facts are gathered against.
struct Ctx<'a> {
    repo: &'a Repo,
    rm: &'a Remotes,
    cwd: &'a Path,
    skip_open_prs: bool,
    /// Every process's current directory, read once.
    cwds: Result<Vec<git_text::ProcCwd>, String>,
}

fn facts(ctx: &Ctx<'_>, e: &git_text::WorktreeEntry) -> WorktreeFacts {
    let (repo, rm, cwd, skip_open_prs, cwds) =
        (ctx.repo, ctx.rm, ctx.cwd, ctx.skip_open_prs, &ctx.cwds);
    let path = PathBuf::from(&e.path);
    let exists = path.is_dir();
    let real = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
    let mut f = WorktreeFacts {
        path: e.path.clone(),
        branch: e.branch.clone(),
        head: e.head.clone(),
        contains_cwd: exists && cwd.starts_with(&real),
        exists,
        locked: e.locked.clone(),
        processes: Ok(Vec::new()),
        status: Ok(StatusSummary::default()),
        merge: MergeState::Unknown {
            why: "not examined".to_owned(),
        },
        open_pr: None,
        remote_copy: None,
        idle_days: None,
    };
    if !exists || f.contains_cwd || f.locked.is_some() {
        return f;
    }
    f.processes = cwds
        .as_ref()
        .map(|t| git_text::cwds_under(t, &real.display().to_string()))
        .map_err(Clone::clone);
    f.status = git(&path, &["status", "--porcelain", "--ignored", "-z"])
        .map(|s| git_text::parse_status_z(&s));
    f.idle_days = idle_days(&path, now_secs());
    match (&e.branch, &e.head) {
        (Some(b), _) => {
            f.merge = branch_merge(repo, rm, b);
            f.remote_copy = remote_copy(repo, rm, b);
            if skip_open_prs {
                f.open_pr = open_pr(repo, rm, b);
            }
        }
        (None, Some(h)) => f.merge = detached_merge(repo, rm, h),
        (None, None) => {}
    }
    f
}

fn render(rows: &[PlanRow]) -> String {
    let mut s = format!("\n{:<8} {:<40} {}\n", "ACTION", "BRANCH", "REASON");
    for r in rows {
        s.push_str(&format!(
            "{:<8} {:<40} {}\n",
            r.action.label(),
            r.label,
            r.reason
        ));
        s.push_str(&format!("{:<8} {:<40} {}\n", "", "", r.path));
    }
    s
}

fn confirm() -> Result<bool, ()> {
    if !std::io::stdin().is_terminal() {
        return Err(());
    }
    print!("\nProceed with --apply? [y/N] ");
    let _ = std::io::stdout().flush();
    let mut ans = String::new();
    let _ = std::io::stdin().lock().read_line(&mut ans);
    Ok(matches!(ans.trim(), "y" | "Y" | "yes" | "YES"))
}

/// Write a local bundle of `branch` under the common git directory.
fn snapshot(repo: &Repo, branch: &str) -> Result<PathBuf, String> {
    let dir = repo.common.join("foremain").join("reap-snapshots");
    fs::create_dir_all(&dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    let file = dir.join(reap::snapshot_name(
        branch,
        &git_text::utc_stamp(now_secs()),
    ));
    let f = file.display().to_string();
    git(
        &repo.main,
        &["bundle", "create", &f, &format!("refs/heads/{branch}")],
    )?;
    Ok(file)
}

/// Apply one row; `false` when something failed (reported).
fn apply_row(repo: &Repo, r: &PlanRow, keep_branches: bool) -> bool {
    let delete = if keep_branches {
        BranchDelete::None
    } else {
        r.branch_delete
    };
    let branch = r
        .branch
        .as_deref()
        .filter(|b| repo.has_ref(&format!("refs/heads/{b}")));
    let snap = match (delete, branch) {
        (BranchDelete::None, _) | (_, None) => None,
        (_, Some(b)) => match snapshot(repo, b) {
            Ok(p) => Some(p),
            Err(e) => {
                println!(
                    "SKIP     {}: could not write the snapshot bundle ({e}); worktree and branch left in place",
                    r.label
                );
                return false;
            }
        },
    };
    if r.dir_gone {
        if let Err(e) = git(&repo.main, &["worktree", "prune"]) {
            println!("FAILED   {}: {e}; branch kept", r.label);
            return false;
        }
        println!("PRUNED   {} (directory was already gone)", r.label);
    } else {
        // No --force: git itself refuses a worktree that gained changes since
        // the plan was made. A refusal is reported; nothing is forced.
        if let Err(e) = git(&repo.main, &["worktree", "remove", &r.path]) {
            println!(
                "FAILED   {}: {e}; nothing else was done for it (no forced removal)",
                r.label
            );
            return false;
        }
        println!(
            "{}  {}",
            if r.action == Action::Reclaim {
                "RECLAIMED"
            } else {
                "REAPED  "
            },
            r.label
        );
    }
    let (Some(b), Some(snap)) = (branch, snap) else {
        return true;
    };
    let snap = snap.display();
    match delete {
        BranchDelete::None => {}
        BranchDelete::Safe => {
            if git(&repo.main, &["branch", "-d", b]).is_ok() {
                println!("         deleted branch {b} (snapshot: {snap})");
            } else {
                println!(
                    "         kept branch {b}: git does not see it merged into the current branch or its upstream.\n         If you are sure its work is elsewhere: git branch -D {b} (snapshot: {snap})"
                );
            }
        }
        BranchDelete::Force { pr } => match git(&repo.main, &["branch", "-D", b]) {
            Ok(_) => println!(
                "         deleted branch {b}: merged pull request #{pr} has its tip (snapshot: {snap})"
            ),
            Err(e) => println!("         kept branch {b}: {e}"),
        },
    }
    true
}

/// Run `foremain worktree reap`.
pub fn run(m: &ArgMatches) -> ExitCode {
    let cmd = "worktree reap";
    let cwd = std::env::current_dir().unwrap_or_default();
    let repo = match Repo::here(cmd) {
        Ok(r) => r,
        Err(code) => return code,
    };
    let cwd = fs::canonicalize(&cwd).unwrap_or(cwd);
    let list = match git(&repo.main, &["worktree", "list", "--porcelain"]) {
        Ok(l) => l,
        Err(e) => {
            return refuse(
                cmd,
                "could not list worktrees",
                &e,
                "run git worktree list in the repository and fix what it reports",
            );
        }
    };
    let rm = gather_remotes(&repo);
    let opts = ReapOptions {
        allow_ignored: m.get_flag("allow-ignored")
            || std::env::var("FOREMAIN_REAP_ALLOW_IGNORED").is_ok_and(|v| v == "1"),
        idle_days: m.get_one::<u64>("idle-days").copied(),
    };
    let ctx = Ctx {
        repo: &repo,
        rm: &rm,
        cwd: &cwd,
        skip_open_prs: m.get_flag("skip-open-prs"),
        cwds: procs::cwd_table(),
    };
    let mut rows: Vec<PlanRow> = git_text::parse_worktree_list(&list)
        .iter()
        .skip(1)
        .filter(|e| !e.bare)
        .map(|e| reap::decide(&facts(&ctx, e), opts))
        .collect();
    rows.sort_by(|a, b| a.action.cmp(&b.action).then_with(|| a.label.cmp(&b.label)));

    if m.get_flag("json") {
        let doc = json!({
            "schema_version": 1,
            "trunk": rm.trunk,
            "remote_problems": rm.problems,
            "rows": rows,
        });
        println!("{}", serde_json::to_string_pretty(&doc).unwrap_or_default());
    } else {
        for p in &rm.problems {
            eprintln!("warning: {p}; worktrees that depend on it are held");
        }
        print!("{}", render(&rows));
        println!("\nsummary: {}", reap::summary(&rows));
    }
    let actionable: Vec<&PlanRow> = rows
        .iter()
        .filter(|r| matches!(r.action, Action::Reap | Action::Reclaim))
        .collect();
    if !m.get_flag("apply") {
        if !m.get_flag("json") {
            println!(
                "\n(dry run: nothing changed; foremain worktree reap --apply does the REAP and RECLAIM rows)"
            );
        }
        return ExitCode::SUCCESS;
    }
    if actionable.is_empty() {
        println!("nothing to remove.");
        return ExitCode::SUCCESS;
    }
    if !m.get_flag("yes") {
        match confirm() {
            Ok(true) => {}
            Ok(false) => {
                println!("aborted; nothing changed.");
                return ExitCode::SUCCESS;
            }
            Err(()) => {
                return refuse(
                    cmd,
                    "--apply needs a confirmation and standard input is not a terminal",
                    "a removal nobody confirmed is not a removal anybody chose",
                    "read the plan above, then re-run with --apply --yes",
                );
            }
        }
    }
    let mut ok = true;
    for r in actionable {
        ok &= apply_row(&repo, r, m.get_flag("keep-branches"));
    }
    println!("\nremaining worktrees:");
    print!(
        "{}",
        git(&repo.main, &["worktree", "list"]).unwrap_or_default()
    );
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
