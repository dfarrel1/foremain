//! A severed machine's return (design 45.6): on its first sync it reads
//! the leases before anything starts, stands down from each lane another
//! machine took, pushes the work it had not pushed to rescue branches, and
//! records each rescue for the lane's new holder to fold in.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use foremain_core::fleet::{self, Rescue, Rescued};
use foremain_core::session_view::Row;

use crate::fleet_cmd::Store;

const PUSH_TIMEOUT: Duration = Duration::from_secs(120);

impl Store {
    fn beside_clone(&self, name: &str) -> PathBuf {
        self.dir
            .parent()
            .map_or_else(|| self.dir.join(name), |p| p.join(name))
    }

    /// The lanes this machine held at its last sync, with their generation
    /// and session (kept outside the clone).
    pub fn held(&self) -> BTreeMap<String, Held> {
        std::fs::read(self.beside_clone("fleet-held.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    /// The lock a release and each return check (held, sync, check) take,
    /// so neither runs between the other's steps (design 45.6): a check
    /// that read a lane as held before a release removed its lease would
    /// stand down from it and stop its session. Waits for the lock; it is
    /// let go when the file is dropped.
    pub fn return_lock(&self) -> Result<std::fs::File, String> {
        let path = self.beside_clone("fleet-return.lock");
        if let Some(parent) = path.parent() {
            foremain_sys::fsx::ensure_private_dir(parent).map_err(|e| e.to_string())?;
        }
        let f = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        f.lock().map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(f)
    }

    /// Record the lanes this machine holds.
    pub fn set_held(&self, held: &BTreeMap<String, Held>) -> Result<(), String> {
        let text = serde_json::to_vec_pretty(held).map_err(|e| e.to_string())?;
        crate::hook::state::write_private(&self.beside_clone("fleet-held.json"), &text)
            .map_err(|e| e.to_string())
    }

    /// The lanes this machine stood down from: session restore skips them.
    pub fn stood_down(&self) -> BTreeSet<String> {
        std::fs::read(self.beside_clone("fleet-stood-down.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    fn set_stood_down(&self, s: &BTreeSet<String>) -> Result<(), String> {
        let text = serde_json::to_vec_pretty(s).map_err(|e| e.to_string())?;
        crate::hook::state::write_private(&self.beside_clone("fleet-stood-down.json"), &text)
            .map_err(|e| e.to_string())
    }

    fn add_stood_down(&self, lane: &str) -> Result<(), String> {
        let mut s = self.stood_down();
        if s.insert(lane.to_owned()) {
            self.set_stood_down(&s)?;
        }
        Ok(())
    }

    /// Sessions whose restore waits for the lease check (design 45.6).
    pub fn deferred(&self) -> BTreeSet<String> {
        std::fs::read(self.beside_clone("fleet-restore-deferred.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    /// Record the sessions whose restore waits for the lease check.
    pub fn set_deferred(&self, ids: &BTreeSet<String>) -> Result<(), String> {
        let text = serde_json::to_vec_pretty(ids).map_err(|e| e.to_string())?;
        crate::hook::state::write_private(&self.beside_clone("fleet-restore-deferred.json"), &text)
            .map_err(|e| e.to_string())
    }

    /// The rescue record of `lane` from `machine` in this clone.
    fn read_rescue(&self, machine: &str, lane: &str) -> Option<Rescue> {
        std::fs::read_to_string(self.rescue_path(machine, lane))
            .ok()
            .and_then(|t| serde_norway::from_str(&t).ok())
    }

    fn rescue_path(&self, machine: &str, lane: &str) -> PathBuf {
        self.dir
            .join("rescues")
            .join(machine)
            .join(format!("{lane}.yaml"))
    }

    /// Every rescue record in this clone.
    pub fn rescues(&self) -> Vec<Rescue> {
        let mut out = Vec::new();
        let Ok(machines) = std::fs::read_dir(self.dir.join("rescues")) else {
            return out;
        };
        for m in machines.flatten() {
            let Ok(files) = std::fs::read_dir(m.path()) else {
                continue;
            };
            out.extend(
                files
                    .flatten()
                    .filter_map(|f| std::fs::read_to_string(f.path()).ok())
                    .filter_map(|t| serde_norway::from_str::<Rescue>(&t).ok()),
            );
        }
        out.sort_by(|a, b| (&a.lane, &a.machine).cmp(&(&b.lane, &b.machine)));
        out
    }

    fn write_rescue(&self, r: &Rescue) -> Result<(), String> {
        let path = self.rescue_path(&r.machine, &r.lane);
        let text = serde_norway::to_string(r).map_err(|e| e.to_string())?;
        if let Some(d) = path.parent() {
            foremain_sys::fsx::ensure_private_dir(d).map_err(|e| e.to_string())?;
        }
        foremain_sys::fsx::write_atomic(
            &path,
            text.as_bytes(),
            foremain_sys::fsx::Mode::Private,
            foremain_sys::fsx::Durability::Atomic,
        )
        .map_err(|e| format!("{}: {e}", path.display()))
    }

    fn folded_path(&self, lane: &str) -> PathBuf {
        self.lane_dir(lane).join("folded.txt")
    }

    /// The rescue commits the lane's holder folded in, one sha per line.
    pub fn folded(&self, lane: &str) -> BTreeSet<String> {
        std::fs::read_to_string(self.folded_path(lane))
            .unwrap_or_default()
            .lines()
            .map(|l| l.trim().to_owned())
            .filter(|l| !l.is_empty())
            .collect()
    }

    /// Rescue records whose branches the lane's holder has not all folded.
    pub fn unfolded(&self) -> Vec<Rescue> {
        self.rescues()
            .into_iter()
            .filter(|r| {
                let folded = self.folded(&r.lane);
                r.branches.iter().any(|b| !folded.contains(&b.sha))
            })
            .collect()
    }

    /// Mark every rescue of `lane` folded; returns how many branches.
    pub fn fold(&self, lane: &str) -> Result<usize, String> {
        let mut folded = self.folded(lane);
        let mut n = 0;
        for r in self.rescues().into_iter().filter(|r| r.lane == lane) {
            for b in r.branches {
                if folded.insert(b.sha) {
                    n += 1;
                }
            }
        }
        let text = folded.iter().fold(String::new(), |t, s| t + s + "\n");
        foremain_sys::fsx::ensure_private_dir(&self.lane_dir(lane)).map_err(|e| e.to_string())?;
        let path = self.folded_path(lane);
        foremain_sys::fsx::write_atomic(
            &path,
            text.as_bytes(),
            foremain_sys::fsx::Mode::Private,
            foremain_sys::fsx::Durability::Atomic,
        )
        .map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(n)
    }
}

fn git(dir: &Path, args: &[&str], env: &[(&str, &Path)]) -> Result<String, String> {
    let mut c = Command::new("git");
    c.args(args).current_dir(dir);
    for (k, v) in env {
        c.env(k, v);
    }
    let o = c
        .output()
        .map_err(|e| format!("git {}: {e}", args.join(" ")))?;
    if o.status.success() {
        Ok(String::from_utf8_lossy(&o.stdout).trim_end().to_owned())
    } else {
        Err(format!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&o.stderr).trim()
        ))
    }
}

/// The checkout's top directory, when `dir` is inside one.
fn toplevel(dir: &Path) -> Option<PathBuf> {
    git(dir, &["rev-parse", "--show-toplevel"], &[])
        .ok()
        .map(PathBuf::from)
}

/// A lane this machine held at its last sync.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Held {
    /// The lease generation.
    pub generation: u64,
    /// The lease's session (session id or tab name), when it named one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// The lease's branches.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub branches: Vec<String>,
}

/// A snapshot of uncommitted work: the commit, the files it carries and
/// the files left out.
type Snapshot = (String, Vec<String>, Vec<String>);

/// One local branch's work that no remote branch has.
struct Work {
    name: String,
    sha: String,
    commits: Vec<String>,
    uncommitted: Vec<String>,
    left_out: Vec<String>,
}

/// Snapshot the work tree into a commit on `head` without touching the
/// checkout's index or files, leaving out what checkpoint leaves out
/// (36.4). Returns the commit, the files carried and the files left out;
/// `None` when nothing is uncommitted.
fn snapshot(dir: &Path, machine: &str, head: &str) -> Result<Option<Snapshot>, String> {
    let dirty = git(
        dir,
        &["status", "--porcelain", "--untracked-files=all"],
        &[],
    )?;
    if dirty.trim().is_empty() {
        return Ok(None);
    }
    let git_dir = PathBuf::from(git(dir, &["rev-parse", "--absolute-git-dir"], &[])?);
    let index = git_dir.join("foremain-rescue-index");
    let env = [("GIT_INDEX_FILE", index.as_path())];
    let r = (|| {
        git(dir, &["read-tree", head], &env)?;
        git(dir, &["add", "-A"], &env)?;
        let changed: Vec<String> = git(
            dir,
            &["diff", "--cached", "--name-only", "--no-renames", head],
            &env,
        )?
        .lines()
        .map(str::to_owned)
        .collect();
        // Only a file the commit at `head` does not have is left out, as a
        // checkpoint leaves out only untracked files: dropping a tracked
        // one would make the rescue commit delete it.
        let added = git(
            dir,
            &[
                "diff",
                "--cached",
                "--name-only",
                "--no-renames",
                "--diff-filter=A",
                head,
            ],
            &env,
        )?;
        let added: BTreeSet<&str> = added.lines().collect();
        let mut carried = Vec::new();
        let mut left_out = Vec::new();
        for f in changed {
            let size = std::fs::symlink_metadata(dir.join(&f)).map_or(0, |m| m.len());
            if added.contains(f.as_str())
                && (crate::sessions::checkpoint::looks_secret(&f)
                    || size > crate::sessions::checkpoint::MAX_FILE_BYTES)
            {
                git(
                    dir,
                    &["rm", "-q", "--cached", "--ignore-unmatch", "--", &f],
                    &env,
                )?;
                left_out.push(f);
            } else {
                carried.push(f);
            }
        }
        if carried.is_empty() {
            return Ok(None);
        }
        let tree = git(dir, &["write-tree"], &env)?;
        let msg = format!("rescue: uncommitted work on {machine}");
        let name = format!("user.name={machine}");
        let email = format!("user.email={machine}@fleet.foremain.invalid");
        let sha = git(
            dir,
            &[
                "-c",
                &name,
                "-c",
                &email,
                "commit-tree",
                &tree,
                "-p",
                head,
                "-m",
                &msg,
            ],
            &[],
        )?;
        Ok(Some((sha, carried, left_out)))
    })();
    let _ = std::fs::remove_file(&index);
    r
}

/// Every local branch of a checkout with work no remote branch has: its
/// commits, and for the checked-out branch its uncommitted work. Only the
/// lane's branches are taken (those its lease lists, and the branch
/// checked out in a directory that carries the lane): a shared clone's
/// worktree lists every lane's branches.
fn unpushed(dir: &Path, machine: &str, lane_branches: &[String]) -> Result<Vec<Work>, String> {
    let _ = crate::tools::common::git_t(dir, &["fetch", "-q", "origin"], PUSH_TIMEOUT);
    let current = git(dir, &["symbolic-ref", "-q", "--short", "HEAD"], &[]).unwrap_or_default();
    let mut out = Vec::new();
    for local in git(
        dir,
        &["for-each-ref", "--format=%(refname:short)", "refs/heads"],
        &[],
    )?
    .lines()
    .filter(|b| *b == current || lane_branches.iter().any(|l| l == b))
    {
        let tip = git(dir, &["rev-parse", local], &[])?;
        let (sha, uncommitted, left_out) = if local == current {
            match snapshot(dir, machine, &tip)? {
                Some((sha, carried, left)) => (sha, carried, left),
                None => (tip, Vec::new(), Vec::new()),
            }
        } else {
            (tip, Vec::new(), Vec::new())
        };
        let commits: Vec<String> = git(
            dir,
            &["log", "--format=%h %s", &sha, "--not", "--remotes=origin"],
            &[],
        )?
        .lines()
        .map(str::to_owned)
        .collect();
        if !commits.is_empty() {
            out.push(Work {
                name: local.to_owned(),
                sha,
                commits,
                uncommitted,
                left_out,
            });
        }
    }
    Ok(out)
}

/// Push `sha` to the first rescue branch name from `next` on that is free
/// or that `sha` fast-forwards: an earlier rescue is never overwritten.
fn push_rescue(
    dir: &Path,
    machine: &str,
    lane: &str,
    sha: &str,
    next: &mut usize,
) -> Result<String, String> {
    for _ in 0..32 {
        let name = fleet::rescue_branch(machine, lane, *next);
        *next += 1;
        let dest = format!("{sha}:refs/heads/{name}");
        match foremain_git::git(["push", "-q", "origin", &dest], Some(dir), PUSH_TIMEOUT) {
            foremain_git::Outcome::Success(_) => return Ok(name),
            foremain_git::Outcome::Failed(o)
                if o.stderr.contains("rejected")
                    || o.stderr.contains("non-fast-forward")
                    || o.stderr.contains("fetch first") => {}
            other => return Err(crate::tools::common::describe("git push", &other)),
        }
    }
    Err(format!("no free rescue branch name for lane {lane}"))
}

/// True when `r` carries the lane: its tab or label is the lane's name, or
/// it is the session the lease named, as lease renewal matches (45.4).
fn row_of_lane(r: &Row, lane: &str, session: Option<&str>) -> bool {
    r.tab.as_deref() == Some(lane)
        || r.label == lane
        || session.is_some_and(|s| r.session_id == s || r.tab.as_deref() == Some(s))
}

/// Stand down from `lane` (design 45.6): end its session here, push the
/// unpushed work of each of its checkouts to rescue branches, and record
/// the rescue. `Ok(None)` when there was nothing to rescue.
fn stand_down_lane(
    store: &Store,
    lane: &str,
    held: &Held,
    rows: &[Row],
    now: i64,
) -> Result<Option<Rescue>, String> {
    store.add_stood_down(lane)?;
    let session = held.session.as_deref();
    let carrying: Vec<&Row> = rows
        .iter()
        .filter(|r| row_of_lane(r, lane, session))
        .collect();
    for r in &carrying {
        if let Some(pid) = r.pid {
            let _ = Command::new("kill")
                .arg("-TERM")
                .arg(pid.to_string())
                .status();
        }
    }
    let lease = store.read_lease(lane)?;
    let mut dirs: Vec<PathBuf> = Vec::new();
    let candidates = std::iter::once(crate::fleet_failover::checkout_dir(store, lane))
        .chain(carrying.iter().map(|r| PathBuf::from(&r.cwd)));
    for d in candidates {
        if let Some(top) = toplevel(&d).filter(|t| !dirs.contains(t)) {
            dirs.push(top);
        }
    }
    let mut record = store
        .read_rescue(&store.machine, lane)
        .unwrap_or_else(|| Rescue {
            schema_version: fleet::RESCUE_SCHEMA_VERSION,
            machine: store.machine.clone(),
            lane: lane.to_owned(),
            new_owner: String::new(),
            generation: 0,
            at: String::new(),
            branches: Vec::new(),
        });
    let mut next = record.branches.len();
    let mut added = 0;
    for d in &dirs {
        for w in unpushed(d, &store.machine, &held.branches)? {
            let branch = push_rescue(d, &store.machine, lane, &w.sha, &mut next)?;
            record.branches.push(Rescued {
                branch,
                sha: w.sha,
                local: w.name,
                commits: w.commits,
                uncommitted: w.uncommitted,
                left_out: w.left_out,
            });
            added += 1;
        }
    }
    if added == 0 {
        return Ok(None);
    }
    record.new_owner = lease.as_ref().map_or_else(String::new, |l| l.owner.clone());
    record.generation = lease.as_ref().map_or(0, |l| l.generation);
    record.at = foremain_core::time::utc_seconds(now);
    let n = record.branches.len();
    let fresh = Rescue {
        branches: record.branches[n - added..].to_vec(),
        ..record.clone()
    };
    store.write_rescue(&record)?;
    Ok(Some(fresh))
}

/// The lanes this machine holds as its record and its clone say, before
/// a sync (design 45.6).
pub fn held_before_sync(store: &Store) -> BTreeMap<String, Held> {
    let mut before = store.held();
    for l in store.leases() {
        if l.owner == store.machine {
            before.entry(l.lane.clone()).or_insert(Held {
                generation: l.generation,
                session: l.session.clone(),
                branches: l.branches.clone(),
            });
        }
    }
    before
}

/// The return check after a sync (design 45.6): stand down from each lane
/// of `before` that another machine holds now or that has no lease, and
/// record the lanes held now. A lane held here again leaves the stood-down
/// set. Returns a line per lane stood down. A lane whose rescue fails stays
/// on the record and is tried again on the next sync.
pub fn check_after_sync(
    store: &Store,
    before: &BTreeMap<String, Held>,
    rows: &[Row],
    now: i64,
) -> Result<Vec<String>, String> {
    let leases = store.leases();
    let mut lines = Vec::new();
    let mut pending: BTreeMap<String, Held> = BTreeMap::new();
    let names: Vec<String> = before.keys().cloned().collect();
    for lane in fleet::stand_down(&store.machine, &names, &leases) {
        let held = before.get(&lane).cloned().unwrap_or_default();
        match stand_down_lane(store, &lane, &held, rows, now) {
            Ok(Some(r)) => lines.push(format!(
                "lane {lane}: {} holds it now; stood down and rescued {} branch(es): {}",
                if r.new_owner.is_empty() {
                    "no machine"
                } else {
                    r.new_owner.as_str()
                },
                r.branches.len(),
                r.branches
                    .iter()
                    .map(|b| b.branch.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
            Ok(None) => lines.push(format!(
                "lane {lane}: another machine holds it now; stood down, nothing to rescue"
            )),
            Err(e) => {
                lines.push(format!(
                    "lane {lane}: stood down; the rescue failed and is tried again: {e}"
                ));
                pending.insert(lane.clone(), held);
            }
        }
    }
    let mut held: BTreeMap<String, Held> = leases
        .iter()
        .filter(|l| l.owner == store.machine)
        .map(|l| {
            (
                l.lane.clone(),
                Held {
                    generation: l.generation,
                    session: l.session.clone(),
                    branches: l.branches.clone(),
                },
            )
        })
        .collect();
    let mut down = store.stood_down();
    if down.iter().any(|l| held.contains_key(l)) {
        down.retain(|l| !held.contains_key(l));
        store.set_stood_down(&down)?;
    }
    held.extend(pending);
    store.set_held(&held)?;
    if !lines.is_empty() {
        store.sync()?;
    }
    Ok(lines)
}

/// Sync the store and run the return check now (design 45.6); false when
/// the store could not be synced or checked.
pub fn check_now(ctx: &crate::sessions::ctx::Ctx, store: &Store) -> bool {
    let Ok(_lock) = store.return_lock() else {
        return false;
    };
    let before = held_before_sync(store);
    if store.sync().is_err() {
        return false;
    }
    let cache = crate::sessions::accounts::read(ctx);
    let rows = crate::sessions::top::local_rows(ctx, cache.as_ref());
    match check_after_sync(store, &before, &rows, ctx.now) {
        Ok(lines) => {
            for l in lines {
                eprintln!("keeper: fleet: {l}");
            }
            true
        }
        Err(_) => false,
    }
}

/// Tell the sessions carrying lanes held here about rescues not yet folded
/// in, once per rescue commit (design 45.6).
pub fn notify_holders(ctx: &crate::sessions::ctx::Ctx, store: &Store, rows: &[Row]) -> Vec<String> {
    let mut log = Vec::new();
    let marks = ctx.keeper_dir().join("fleet-rescue-told");
    for r in store.unfolded() {
        let Ok(Some(l)) = store.read_lease(&r.lane) else {
            continue;
        };
        if l.owner != store.machine {
            continue;
        }
        let to: Vec<String> = rows
            .iter()
            .filter(|row| crate::fleet_cmd::lane_has_session(&l, std::slice::from_ref(*row)))
            .map(|row| format!("session:{}", row.session_id))
            .collect();
        let folded = store.folded(&r.lane);
        for b in r.branches.iter().filter(|b| !folded.contains(&b.sha)) {
            let mark = marks.join(&b.sha);
            if to.is_empty() || mark.exists() {
                continue;
            }
            let msg = format!(
                "lane {}: {} rescued work it had not pushed to {} ({} commit(s){}). Fold it into the lane's branch, then run foremain lane fold {}.",
                r.lane,
                r.machine,
                b.branch,
                b.commits.len(),
                if b.uncommitted.is_empty() {
                    String::new()
                } else {
                    format!(", {} uncommitted file(s)", b.uncommitted.len())
                },
                r.lane
            );
            if post(ctx, &to, &msg) {
                let _ = foremain_sys::fsx::ensure_private_dir(&marks);
                let _ = std::fs::write(&mark, b"");
                log.push(format!("fleet: told lane {} about {}", r.lane, b.branch));
            }
        }
    }
    log
}

fn post(ctx: &crate::sessions::ctx::Ctx, to: &[String], msg: &str) -> bool {
    let Some(bus) = ctx.config.bus.as_deref() else {
        return false;
    };
    let Ok(opened) = foremain_bus::ops::open(&ctx.env, &ctx.home, Some(bus)) else {
        return false;
    };
    let o = foremain_bus::ops::PostOpts {
        level: "warn".into(),
        topic: "fleet".into(),
        msg: msg.to_owned(),
        to: to.to_vec(),
        ..Default::default()
    };
    foremain_bus::ops::post(&opened.bus, &opened.identity, &o).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(dir: &Path, args: &[&str]) -> String {
        git(dir, args, &[]).unwrap()
    }

    #[test]
    fn a_rescue_carries_tracked_files_named_like_secrets_and_leaves_out_new_ones() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path();
        run(dir, &["init", "-q"]);
        std::fs::create_dir(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/token.rs"), "pub const A: u8 = 1;\n").unwrap();
        std::fs::write(dir.join("src/lib.rs"), "mod token;\n").unwrap();
        run(dir, &["add", "-A"]);
        run(
            dir,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.com",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-q",
                "-m",
                "base",
            ],
        );
        let head = run(dir, &["rev-parse", "HEAD"]);
        std::fs::write(dir.join("src/token.rs"), "pub const A: u8 = 2;\n").unwrap();
        std::fs::write(dir.join("src/lib.rs"), "mod token;\nmod more;\n").unwrap();
        std::fs::write(dir.join("api-token.txt"), "not for a rescue\n").unwrap();

        let (sha, carried, left_out) = snapshot(dir, "host-c", &head).unwrap().unwrap();

        assert_eq!(carried, ["src/lib.rs", "src/token.rs"]);
        assert_eq!(left_out, ["api-token.txt"]);
        let status = run(dir, &["diff", "--name-status", &head, &sha]);
        assert_eq!(status, "M\tsrc/lib.rs\nM\tsrc/token.rs", "{status}");
    }
}
