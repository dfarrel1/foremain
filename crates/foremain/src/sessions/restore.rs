//! `foremain sessions restore` (design 36.3): bring back every session in
//! the ledger that should be running on this computer and is not.
//!
//! The decisions are `foremain_core::continuity::plan`; the reopening is
//! `sessions open`'s (`recover::plan`, `recover::execute`), with each
//! launcher set to the session's account and started with its preamble.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use foremain_core::continuity::{self, Entry, Facts, Step};
use foremain_core::recover::{self as core_recover, Spec};
use foremain_core::session_view::clip;

use super::collect;
use super::ctx::Ctx;
use super::ledger::{self, git_out};
use super::recover::{self, OpenOpts};
use super::terminal::Terminal;
use crate::hook::state;

const GIT_TIMEOUT: Duration = Duration::from_secs(120);

/// What to restore.
#[derive(Debug, Clone, Default)]
pub struct Opts {
    /// Print the plan, change nothing.
    pub dry_run: bool,
    /// Only this session.
    pub only: Option<String>,
    /// Leave sessions idle longer than this to a person.
    pub max_idle_secs: Option<i64>,
    /// The fleet store was synced and checked just before this restore
    /// (the keeper's retry of deferred sessions); do not sync it again.
    pub fleet_checked: bool,
}

/// This computer, as the plan sees it.
struct Here {
    live: BTreeSet<String>,
    transcripts: BTreeMap<String, PathBuf>,
    now: i64,
}

impl Here {
    fn read(ctx: &Ctx) -> Self {
        let mut live: BTreeSet<String> = collect::claude_live(ctx).into_keys().collect();
        live.extend(ctx.resumed_ids());
        let mut transcripts = collect::claude_transcripts(ctx);
        for (k, v) in collect::codex_transcripts(ctx) {
            transcripts.entry(k).or_insert(v);
        }
        Self {
            live,
            transcripts,
            now: ctx.now,
        }
    }
}

impl Facts for Here {
    fn exists(&self, path: &str) -> bool {
        Path::new(path).is_dir()
    }
    fn running(&self, session_id: &str) -> bool {
        self.live.contains(session_id)
    }
    fn idle_secs(&self, session_id: &str) -> Option<i64> {
        let m = fs::metadata(self.transcripts.get(session_id)?)
            .ok()?
            .modified()
            .ok()?;
        let t = i64::try_from(m.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs()).ok()?;
        Some((self.now - t).max(0))
    }
}

fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    match foremain_git::git(args, Some(dir), GIT_TIMEOUT) {
        foremain_git::Outcome::Success(o) => Ok(o.stdout),
        other => Err(crate::tools::common::describe(
            &format!("git {}", args.join(" ")),
            &other,
        )),
    }
}

/// Recreate a worktree at `path` on `branch` in `repo`: the local branch
/// when the repository still has it (its unpushed commits survive in the
/// main checkout), else the pushed one. Then take back the session's
/// checkpoint when it was made on the same commit. Returns what happened.
pub fn recreate_worktree(
    repo: &Path,
    path: &Path,
    branch: &str,
    wip_ref: &str,
) -> Result<String, String> {
    let _ = git(repo, &["worktree", "prune"]);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create {}: {e}", parent.display()))?;
    }
    let p = path.display().to_string();
    let local = git_out(
        repo,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("refs/heads/{branch}"),
        ],
    )
    .is_some();
    if local {
        git(repo, &["worktree", "add", &p, branch])?;
    } else {
        git(repo, &["fetch", "origin", branch])?;
        let upstream = format!("origin/{branch}");
        git(
            repo,
            &["worktree", "add", "--track", "-b", branch, &p, &upstream],
        )?;
    }
    let mut said = format!(
        "recreated {p} on {branch} ({})",
        if local {
            "local branch"
        } else {
            "pushed branch"
        }
    );
    let have = git(repo, &["fetch", "origin", &format!("+{wip_ref}:{wip_ref}")]).is_ok()
        || git_out(repo, &["rev-parse", "--verify", "--quiet", wip_ref]).is_some();
    if have {
        let parent = git_out(repo, &["rev-parse", &format!("{wip_ref}^")]);
        if parent.is_some() && parent == git_out(path, &["rev-parse", "HEAD"]) {
            git(path, &["checkout", wip_ref, "--", "."])?;
            git(path, &["reset", "-q"])?;
            said.push_str(&format!(
                "; checkpoint {wip_ref} taken back as uncommitted changes"
            ));
        } else {
            said.push_str(&format!(
                "; checkpoint {wip_ref} was made on another commit: left for the session"
            ));
        }
    }
    Ok(said)
}

/// The tab name a restored session gets: its recorded name, else its id.
fn tab_name(e: &Entry) -> String {
    e.name
        .clone()
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| clip(&e.session_id, 8).to_owned())
}

/// Restore. Returns the lines to print and how many sessions failed.
pub fn restore(
    ctx: &Ctx,
    o: &Opts,
    term: Option<&dyn Terminal>,
) -> Result<(Vec<String>, usize), String> {
    let mut ledger = ledger::ledger_with_bus(ctx, None);
    if let Some(only) = &o.only {
        ledger
            .entries
            .retain(|(_, sid), _| sid == only || sid.starts_with(only.as_str()));
    }
    let here = Here::read(ctx);
    let steps = continuity::plan(&ledger, &ctx.machine, &here, o.max_idle_secs);
    let mut lines = Vec::new();
    let mut failed = 0;
    let mut lost: BTreeSet<String> = BTreeSet::new();
    let mut resume: Vec<Entry> = Vec::new();
    for st in steps {
        match st {
            Step::Skip { session_id, why } => {
                lines.push(format!("skip {}: {why}", clip(&session_id, 8)));
            }
            Step::Worktree {
                session_id,
                repo,
                path,
                branch,
                wip_ref,
            } => {
                if o.dry_run {
                    lines.push(format!("worktree {path}: would recreate on {branch}"));
                    continue;
                }
                match recreate_worktree(Path::new(&repo), Path::new(&path), &branch, &wip_ref) {
                    Ok(said) => lines.push(format!("worktree {said}")),
                    Err(e) => {
                        failed += 1;
                        lines.push(format!(
                            "FAILED {}: worktree {path}: {e}",
                            clip(&session_id, 8)
                        ));
                        lost.insert(session_id);
                    }
                }
            }
            Step::Resume(e) if !lost.contains(&e.session_id) => resume.push(*e),
            Step::Resume(_) => {}
        }
    }
    fleet_filter(ctx, o, &mut resume, &mut lines);
    if resume.is_empty() {
        lines.push("nothing to resume".into());
        return Ok((lines, failed));
    }
    resume_entries(ctx, o, term, &resume, &mut lines)?;
    Ok((lines, failed))
}

/// Drop from `resume` the sessions of lanes this machine stood down from
/// or another machine holds, and defer those of lanes held here whose
/// lease the clone shows expired until the lease is checked (design 45.6).
fn fleet_filter(ctx: &Ctx, o: &Opts, resume: &mut Vec<Entry>, lines: &mut Vec<String>) {
    // Lanes another machine took while this one was away are skipped. A
    // lane held here whose lease the clone shows expired waits for the
    // lease check: restore runs at boot, before the keeper's first sync,
    // so when the store cannot be synced now its sessions are deferred and
    // the keeper restores them once a sync and check succeed (design 45.6).
    if let Some((store, _)) = crate::fleet_cmd::store_for_top(ctx) {
        // A dry run changes nothing: no sync, no stand-down, no deferral.
        let checked = if o.dry_run {
            false
        } else {
            o.fleet_checked || crate::fleet_return::check_now(ctx, &store)
        };
        let down = store.stood_down();
        let lanes_dir = crate::fleet_failover::lanes_dir(&store);
        let mut deferred = store.deferred();
        if checked {
            match &o.only {
                Some(id) => {
                    deferred.remove(id);
                }
                None => deferred.clear(),
            }
        }
        resume.retain(|e| {
            let lane = Path::new(&e.cwd)
                .strip_prefix(&lanes_dir)
                .ok()
                .and_then(|r| r.components().next())
                .map_or_else(|| tab_name(e), |c| c.as_os_str().to_string_lossy().into_owned());
            let lease = store.read_lease(&lane).ok().flatten();
            if down.contains(&lane) || lease.as_ref().is_some_and(|l| l.owner != store.machine) {
                lines.push(format!(
                    "skip {}: lane {lane} moved to another machine (foremain lane list)",
                    clip(&e.session_id, 8)
                ));
                return false;
            }
            if !checked && lease.as_ref().is_some_and(|l| l.expired(ctx.now)) {
                if o.dry_run {
                    lines.push(format!(
                        "would wait {}: lane {lane}'s lease is expired here; a restore checks it first",
                        clip(&e.session_id, 8)
                    ));
                    return false;
                }
                deferred.insert(e.session_id.clone());
                lines.push(format!(
                    "wait {}: lane {lane}'s lease is checked first; restored after the fleet store syncs",
                    clip(&e.session_id, 8)
                ));
                return false;
            }
            true
        });
        if !o.dry_run
            && let Err(e) = store.set_deferred(&deferred)
        {
            lines.push(format!("fleet: {e}"));
        }
    }
}

/// Reopen `resume` through `sessions open`, each launcher set to its
/// account and started with its preamble.
fn resume_entries(
    ctx: &Ctx,
    o: &Opts,
    term: Option<&dyn Terminal>,
    resume: &[Entry],
    lines: &mut Vec<String>,
) -> Result<(), String> {
    let specs: Vec<Spec> = resume
        .iter()
        .map(|e| Spec {
            harness: Some(e.harness.clone()),
            session_id: e.session_id.clone(),
            name: tab_name(e),
            kick: true,
        })
        .collect();
    let opts = OpenOpts {
        skip_permissions: false,
        kick: true,
        prompt_file: Some(ctx.launch_dir().join("kickoff.txt")),
    };
    let mut notes = Vec::new();
    let mut planned = recover::plan(ctx, &specs, &opts, &mut notes);
    lines.extend(notes);
    let by_id: BTreeMap<&str, &Entry> = resume.iter().map(|e| (e.session_id.as_str(), e)).collect();
    let stamp = foremain_core::session::rfc3339(ctx.now);
    let token = op_token_file(ctx, lines);
    for p in &mut planned {
        let Some(e) = by_id.get(p.session_id.as_str()) else {
            continue;
        };
        let preamble = ctx
            .launch_dir()
            .join(format!("restore-{}.txt", p.session_id));
        if !o.dry_run {
            state::write_private(&preamble, continuity::preamble(e, &stamp).as_bytes())
                .map_err(|err| format!("write {}: {err}", preamble.display()))?;
        }
        let pf = preamble.display().to_string();
        p.text = core_recover::launcher_script(&p.cwd, &p.argv, Some(&pf), e.config_dir.as_deref());
        if let Some(t) = &token {
            p.text = core_recover::with_op_token(&p.text, t);
        }
        lines.push(format!(
            "resume {} {:<11} {:<10} {}",
            clip(&p.session_id, 8),
            e.role.name(),
            e.account.as_deref().unwrap_or("default"),
            p.cwd
        ));
    }
    if o.dry_run || planned.is_empty() {
        return Ok(());
    }
    let Some(term) = term else {
        return Err("no terminal to open the sessions in".into());
    };
    recover::execute(ctx, &planned, &opts, term)?;
    lines.push(format!(
        "resumed {} session(s) in {}",
        planned.len(),
        term.name()
    ));
    Ok(())
}

/// The 1Password service-account token file for resumed sessions (design
/// 36.5): `${XDG_CONFIG_HOME}/foremain/op-service-account.token`, used only
/// when no one but its owner can read it.
pub fn op_token_file(ctx: &Ctx, notes: &mut Vec<String>) -> Option<String> {
    let base = ctx
        .env
        .first(&["XDG_CONFIG_HOME"])
        .filter(|s| s.starts_with('/'))
        .map_or_else(|| ctx.home.join(".config"), PathBuf::from);
    usable_token(&base.join("foremain/op-service-account.token"), notes)
}

/// `f` when it exists and no one but its owner can read it.
fn usable_token(f: &Path, notes: &mut Vec<String>) -> Option<String> {
    let meta = fs::metadata(f).ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o077 != 0 {
            notes.push(format!(
                "{} can be read by others, so it is not used\nfix: chmod 600 {}",
                f.display(),
                f.display()
            ));
            return None;
        }
    }
    let _ = meta;
    Some(f.display().to_string())
}

/// The keeper's pass (design 36.3): with `sessions.restore_at_boot`, run
/// restore once after each boot. The boot is told apart by its start time,
/// kept in the keeper's folder.
pub fn keeper_pass(ctx: &Ctx, term: &dyn Terminal) -> Option<Vec<String>> {
    if let Some(lines) = retry_deferred(ctx, term) {
        return Some(lines);
    }
    if !ctx.config.restore_at_boot {
        return None;
    }
    let booted = ctx.probe.booted_ms()?;
    let marker = ctx.keeper_dir().join("restored-boot");
    let last: Option<i64> = fs::read_to_string(&marker)
        .ok()
        .and_then(|t| t.trim().parse().ok());
    // The boot time is computed from the uptime, so it moves by a few
    // milliseconds between reads: two minutes apart is another boot.
    if last.is_some_and(|l| (l - booted).abs() < 120_000) {
        return None;
    }
    let _ = state::write_private(&marker, booted.to_string().as_bytes());
    let o = Opts {
        max_idle_secs: Some(72 * 3600),
        ..Opts::default()
    };
    Some(match restore(ctx, &o, Some(term)) {
        Ok((lines, _)) => lines.into_iter().map(|l| format!("restore: {l}")).collect(),
        Err(e) => vec![format!("restore: {e}")],
    })
}

/// Restore the sessions deferred for the lease check, at most once a
/// minute, each once a sync and check succeed (design 45.6).
fn retry_deferred(ctx: &Ctx, term: &dyn Terminal) -> Option<Vec<String>> {
    let (store, _) = crate::fleet_cmd::store_for_top(ctx)?;
    let ids = store.deferred();
    if ids.is_empty() {
        return None;
    }
    let mark = ctx.keeper_dir().join("fleet-deferred-tried");
    let recent = fs::metadata(&mark)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age < Duration::from_secs(60));
    if recent {
        return None;
    }
    let _ = state::write_private(&mark, b"");
    // One sync and check for every deferred session; while the store is
    // unreachable, nothing is restored.
    if !crate::fleet_return::check_now(ctx, &store) {
        return None;
    }
    let mut lines = Vec::new();
    for id in ids {
        let o = Opts {
            only: Some(id.clone()),
            max_idle_secs: Some(72 * 3600),
            fleet_checked: true,
            ..Opts::default()
        };
        match restore(ctx, &o, Some(term)) {
            Ok((l, _)) => lines.extend(l.into_iter().map(|l| format!("restore: {l}"))),
            Err(e) => lines.push(format!("restore {}: {e}", clip(&id, 8))),
        }
    }
    Some(lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git_ok(dir: &Path, args: &[&str]) {
        let o = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .output()
            .unwrap();
        assert!(
            o.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_token_file_is_used_only_when_its_owner_alone_can_read_it() {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir().unwrap();
        let f = t.path().join("op-service-account.token");
        let mut notes = Vec::new();
        assert_eq!(usable_token(&f, &mut notes), None);
        fs::write(&f, "ops_x").unwrap();
        fs::set_permissions(&f, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(usable_token(&f, &mut notes), None);
        assert!(notes[0].contains("fix: chmod 600"), "{notes:?}");
        fs::set_permissions(&f, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(usable_token(&f, &mut notes).as_deref(), f.to_str());
    }

    #[test]
    fn a_lost_worktree_comes_back_on_its_local_branch_with_its_checkpoint() {
        let t = tempfile::tempdir().unwrap();
        let repo = t.path().join("repo");
        fs::create_dir_all(&repo).unwrap();
        git_ok(&repo, &["init", "-q", "-b", "main"]);
        fs::write(repo.join("a"), "1").unwrap();
        git_ok(&repo, &["add", "a"]);
        git_ok(&repo, &["commit", "-qm", "one"]);
        let wt = t.path().join("gone/wt");
        git_ok(
            &repo,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "track/x",
                wt.to_str().unwrap(),
            ],
        );
        fs::write(wt.join("a"), "2").unwrap();
        fs::write(wt.join("new"), "n").unwrap();
        // A checkpoint of the working tree on HEAD, as the keeper makes it.
        let idx = t.path().join("idx");
        let run = |args: &[&str]| {
            let o = std::process::Command::new("git")
                .args(args)
                .current_dir(&wt)
                .env("GIT_INDEX_FILE", &idx)
                .env("GIT_AUTHOR_NAME", "t")
                .env("GIT_AUTHOR_EMAIL", "t@example.com")
                .env("GIT_COMMITTER_NAME", "t")
                .env("GIT_COMMITTER_EMAIL", "t@example.com")
                .output()
                .unwrap();
            String::from_utf8_lossy(&o.stdout).trim().to_owned()
        };
        run(&["read-tree", "HEAD"]);
        run(&["add", "-A"]);
        let tree = run(&["write-tree"]);
        let commit = run(&["commit-tree", &tree, "-p", "HEAD", "-m", "wip"]);
        git_ok(&repo, &["update-ref", "refs/foremain/wip/s1", &commit]);
        // The restart: the folder is gone.
        fs::remove_dir_all(t.path().join("gone")).unwrap();
        let said = recreate_worktree(&repo, &wt, "track/x", "refs/foremain/wip/s1").unwrap();
        assert!(said.contains("local branch"), "{said}");
        assert!(said.contains("taken back"), "{said}");
        assert_eq!(fs::read_to_string(wt.join("a")).unwrap(), "2");
        assert_eq!(fs::read_to_string(wt.join("new")).unwrap(), "n");
        assert_eq!(
            git_out(&wt, &["rev-parse", "--abbrev-ref", "HEAD"]).as_deref(),
            Some("track/x")
        );
    }
}
