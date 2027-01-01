//! The early warning (design 52.9): the keeper of each machine compares its
//! free disk with the largest ask of the last day and says once, early, that
//! the next one will be refused.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use foremain_core::room_warning::{self as core, GIB, Stage, Warning, Watched};
use foremain_core::time::utc_seconds;

use crate::hook::state::{append_log, write_private};
use crate::peripheral::resources;
use crate::sessions::ctx::Ctx;

/// How long the large folders are looked for, once for each warning.
const LOOK: Duration = Duration::from_secs(20);
/// Folders named in a warning.
const NAMED: usize = 3;
/// Asks kept, and how many there may be before the oldest go.
const KEEP: usize = 500;
const MOST: usize = 2 * KEEP;

/// The asks for disk on this machine, one a line.
fn asks_path(state: &Path) -> PathBuf {
    state.join("room/asks")
}

/// What was found on this machine.
pub fn watched_path(state: &Path) -> PathBuf {
    state.join("room/warning.json")
}

/// Remember that somebody asked for `gib` of this machine's disk.
pub fn asked(state: &Path, now: i64, gib: u64) -> std::io::Result<()> {
    append_log(&asks_path(state), &format!("{now} {gib}"))
}

fn asks(state: &Path) -> String {
    let text = fs::read_to_string(asks_path(state)).unwrap_or_default();
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() <= MOST {
        return text;
    }
    let kept = lines[lines.len() - KEEP..].join("\n") + "\n";
    let _ = write_private(&asks_path(state), kept.as_bytes());
    kept
}

/// The free bytes of the file system the home folder is on, oldest first.
fn readings(state: &Path, home: &Path) -> Vec<(i64, u64)> {
    resources::history(state)
        .iter()
        .filter_map(|s| {
            let of_home = s.disks.iter().filter(|(m, _)| home.starts_with(m));
            let (_, free) = of_home.max_by_key(|(m, _)| m.len())?;
            Some((s.at, *free))
        })
        .collect()
}

/// One keeper pass. Returns the warning when it is new or worse; it goes to
/// the sessions on this machine too.
pub fn keeper_pass(ctx: &Ctx) -> Option<String> {
    let line = pass(ctx, &|| folders(ctx))?;
    resources::post_to_sessions(ctx, &line);
    Some(format!("room: {line}"))
}

fn pass(ctx: &Ctx, folders: &dyn Fn() -> Vec<(String, u64)>) -> Option<String> {
    let readings = readings(&ctx.state, &ctx.home);
    let path = watched_path(&ctx.state);
    let before: Watched = fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let mut w = before.clone();
    let need = core::largest_ask(&asks(&ctx.state), &readings, ctx.now).unwrap_or(0);
    let (stage, left) = match need {
        0 => (Stage::Enough, None),
        n => core::stage(&readings, n, ctx.now),
    };
    let worse = w.look(stage, ctx.now);
    if worse {
        w.warning = Some(Warning {
            machine: ctx.machine.clone(),
            at: ctx.now,
            stage,
            free: readings.last().map_or(0, |(_, f)| f / GIB),
            need,
            left: left.unwrap_or(0),
            folders: folders(),
        });
    }
    if w != before {
        let kept = serde_json::to_vec(&w)
            .map_err(std::io::Error::other)
            .and_then(|b| write_private(&path, &b));
        // What is not kept would be said again at every pass.
        if let Err(e) = kept {
            return Some(format!("{}: {e}; no warning is given", path.display()));
        }
    }
    let said = w.warning.filter(|_| worse)?;
    Some(format!("{} ({} UTC)", said.line(), utc_seconds(said.at)))
}

/// The largest folders of this user that no lease covers, largest first.
fn folders(ctx: &Ctx) -> Vec<(String, u64)> {
    let Ok(m) = fs::metadata(&ctx.home) else {
        return Vec::new();
    };
    let (held, _) = super::leases(&super::leases_in(&ctx.state));
    let me = rustix::process::getuid().as_raw();
    let w = super::walk(&ctx.home, &m, 2, LOOK, held);
    let s = w.lock();
    let mut rows: Vec<_> = s
        .rows
        .iter()
        .filter(|r| !r.split && r.lease.is_none() && r.uid == me && r.bytes >= GIB)
        .collect();
    rows.sort_by_key(|r| std::cmp::Reverse(r.bytes));
    rows.iter()
        .take(NAMED)
        .map(|r| {
            let below = r.path.strip_prefix(&ctx.home).unwrap_or(&r.path);
            (format!("~/{}", below.display()), r.bytes / GIB)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(ctx: &mut Ctx, now: i64, free: u64) {
        ctx.now = now;
        let line = format!("{{\"at\":{now},\"disks\":[[\"/\",{}]]}}", free * GIB);
        append_log(&resources::history_path(&ctx.state), &line).unwrap();
    }

    #[test]
    fn a_disk_that_shrinks_towards_an_ask_is_said_once_and_again_when_refused() {
        let home = tempfile::tempdir().unwrap();
        let mut ctx = super::super::test_ctx(home.path(), 0, "");
        asked(&ctx.state, 0, 12).unwrap();
        let big = || vec![("~/scratch/old".to_owned(), 40)];
        let mut said = Vec::new();
        for m in 0..120_i64 {
            // 40 GiB, one less every four minutes.
            at(&mut ctx, m * 60, 40 - m.unsigned_abs() / 4);
            if let Some(l) = pass(&ctx, &big) {
                said.push((m, l));
            }
        }
        assert_eq!(said.len(), 2, "{said:?}");
        assert!((20..60).contains(&said[0].0), "{said:?}");
        assert!(said[0].1.contains("~/scratch/old 40 GiB"), "{said:?}");
        assert_eq!(said[1].0, 116, "{said:?}");
        let kept = fs::read(watched_path(&ctx.state)).unwrap();
        let kept: Watched = serde_json::from_slice(&kept).unwrap();
        assert_eq!(kept.warning.unwrap().stage, Stage::Refused);
    }

    #[test]
    fn nobody_asked_nobody_is_told_and_old_asks_go() {
        let home = tempfile::tempdir().unwrap();
        let mut ctx = super::super::test_ctx(home.path(), 0, "");
        for m in 0..60 {
            at(&mut ctx, m * 60, 60 - m.unsigned_abs());
            assert_eq!(pass(&ctx, &Vec::new), None);
        }
        for _ in 0..=MOST {
            asked(&ctx.state, 1, 2).unwrap();
        }
        assert_eq!(asks(&ctx.state).lines().count(), KEEP);
        assert_eq!(asks(&ctx.state).lines().count(), KEEP);
    }
}
