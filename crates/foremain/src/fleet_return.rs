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

    /// The lanes this machine held at its last sync, with their
    /// generations (kept outside the clone).
    pub fn held(&self) -> BTreeMap<String, u64> {
        std::fs::read(self.beside_clone("fleet-held.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    /// Record the lanes this machine holds.
    pub fn set_held(&self, held: &BTreeMap<String, u64>) -> Result<(), String> {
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

    fn add_stood_down(&self, lane: &str) -> Result<(), String> {
        let mut s = self.stood_down();
        if s.insert(lane.to_owned()) {
            let text = serde_json::to_vec_pretty(&s).map_err(|e| e.to_string())?;
            crate::hook::state::write_private(&self.beside_clone("fleet-stood-down.json"), &text)
                .map_err(|e| e.to_string())?;
        }
        Ok(())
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
        std::fs::write(self.folded_path(lane), text).map_err(|e| e.to_string())?;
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

/// Rescue one checkout: its commits and uncommitted work beyond the
/// remote, pushed to `branch`. `None` when there is nothing to rescue.
fn rescue_checkout(
    dir: &Path,
    machine: &str,
    lane_branch: Option<&str>,
    branch: &str,
) -> Result<Option<Rescued>, String> {
    let head = git(dir, &["rev-parse", "HEAD"], &[])?;
    let uncommitted: Vec<String> = git(
        dir,
        &["status", "--porcelain", "--untracked-files=all"],
        &[],
    )?
    .lines()
    .filter_map(|l| l.get(3..))
    .map(str::to_owned)
    .collect();
    let name = format!("user.name={machine}");
    let email = format!("user.email={machine}@fleet.foremain.invalid");
    let sha = if uncommitted.is_empty() {
        head.clone()
    } else {
        // Snapshot the work tree into a commit without touching the
        // checkout's own index or files.
        let git_dir = PathBuf::from(git(dir, &["rev-parse", "--absolute-git-dir"], &[])?);
        let index = git_dir.join("foremain-rescue-index");
        let env = [("GIT_INDEX_FILE", index.as_path())];
        git(dir, &["read-tree", "HEAD"], &env)?;
        git(dir, &["add", "-A"], &env)?;
        let tree = git(dir, &["write-tree"], &env)?;
        let _ = std::fs::remove_file(&index);
        let msg = format!("rescue: uncommitted work on {machine}");
        git(
            dir,
            &[
                "-c",
                &name,
                "-c",
                &email,
                "commit-tree",
                &tree,
                "-p",
                &head,
                "-m",
                &msg,
            ],
            &[],
        )?
    };
    let _ = crate::tools::common::git_t(dir, &["fetch", "-q", "origin"], PUSH_TIMEOUT);
    let base = lane_branch
        .map(|b| format!("origin/{b}"))
        .filter(|b| git(dir, &["rev-parse", "-q", "--verify", b], &[]).is_ok());
    let range: Vec<String> = match &base {
        Some(b) => vec![format!("{b}..{sha}")],
        None => vec![sha.clone(), "--not".into(), "--remotes=origin".into()],
    };
    let mut args = vec!["log", "--format=%h %s"];
    args.extend(range.iter().map(String::as_str));
    let commits: Vec<String> = git(dir, &args, &[])?.lines().map(str::to_owned).collect();
    if commits.is_empty() {
        return Ok(None);
    }
    let dest = format!("{sha}:refs/heads/{branch}");
    crate::tools::common::git_t(dir, &["push", "-q", "-f", "origin", &dest], PUSH_TIMEOUT)?;
    Ok(Some(Rescued {
        branch: branch.to_owned(),
        sha,
        base,
        commits,
        uncommitted,
    }))
}

/// True when `r` carries `lane`.
fn row_of_lane(r: &Row, lane: &str) -> bool {
    r.tab.as_deref() == Some(lane) || r.label == lane
}

/// Stand down from `lane` (design 45.6): end its session here, push its
/// unpushed work to rescue branches, and record the rescue. `Ok(None)`
/// when there was nothing to rescue.
fn stand_down_lane(
    store: &Store,
    lane: &str,
    rows: &[Row],
    now: i64,
) -> Result<Option<Rescue>, String> {
    store.add_stood_down(lane)?;
    for r in rows.iter().filter(|r| row_of_lane(r, lane)) {
        if let Some(pid) = r.pid {
            let _ = Command::new("kill")
                .arg("-TERM")
                .arg(pid.to_string())
                .status();
        }
    }
    let lease = store.read_lease(lane)?;
    let lane_branch = lease.as_ref().and_then(|l| l.branches.first().cloned());
    let mut dirs: Vec<PathBuf> = Vec::new();
    let candidates = std::iter::once(crate::fleet_failover::checkout_dir(store, lane)).chain(
        rows.iter()
            .filter(|r| row_of_lane(r, lane))
            .map(|r| PathBuf::from(&r.cwd)),
    );
    for d in candidates {
        if let Some(top) = toplevel(&d).filter(|t| !dirs.contains(t)) {
            dirs.push(top);
        }
    }
    let mut branches = Vec::new();
    for d in &dirs {
        let name = fleet::rescue_branch(&store.machine, lane, branches.len());
        if let Some(r) = rescue_checkout(d, &store.machine, lane_branch.as_deref(), &name)? {
            branches.push(r);
        }
    }
    if branches.is_empty() {
        return Ok(None);
    }
    let r = Rescue {
        schema_version: fleet::RESCUE_SCHEMA_VERSION,
        machine: store.machine.clone(),
        lane: lane.to_owned(),
        new_owner: lease.as_ref().map_or_else(String::new, |l| l.owner.clone()),
        generation: lease.as_ref().map_or(0, |l| l.generation),
        at: foremain_core::time::utc_seconds(now),
        branches,
    };
    store.write_rescue(&r)?;
    Ok(Some(r))
}

/// The lanes this machine holds as its record and its clone say, before
/// a sync (design 45.6).
pub fn held_before_sync(store: &Store) -> BTreeMap<String, u64> {
    let mut before = store.held();
    for l in store.leases() {
        if l.owner == store.machine {
            before.entry(l.lane.clone()).or_insert(l.generation);
        }
    }
    before
}

/// The return check after a sync (design 45.6): stand down from each lane
/// of `before` another machine holds now, and record the lanes held now.
/// Returns a line per lane stood down. A lane whose rescue fails stays on
/// the record and is tried again on the next sync.
pub fn check_after_sync(
    store: &Store,
    before: &BTreeMap<String, u64>,
    rows: &[Row],
    now: i64,
) -> Result<Vec<String>, String> {
    let leases = store.leases();
    let mut lines = Vec::new();
    let mut pending: BTreeMap<String, u64> = BTreeMap::new();
    for lane in fleet::stand_down(&store.machine, before, &leases) {
        match stand_down_lane(store, &lane, rows, now) {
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
                pending.insert(lane.clone(), before[&lane]);
            }
        }
    }
    let mut held: BTreeMap<String, u64> = leases
        .iter()
        .filter(|l| l.owner == store.machine)
        .map(|l| (l.lane.clone(), l.generation))
        .collect();
    held.extend(pending);
    store.set_held(&held)?;
    if !lines.is_empty() {
        store.sync()?;
    }
    Ok(lines)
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
