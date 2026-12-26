//! `foremain scratch clean`, and the keeper's own run of it.

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command as Process, Stdio};
use std::time::{Duration, Instant};

use clap::{Arg, ArgAction, ArgMatches, Command};
use foremain_core::peripheral_resources::{DISK_FULL_DAY_SECS, Disk, Resources, bytes};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::find::{self, Candidate, Places};
use super::in_use::InUse;
use super::{Config, Item, Kind, Run, config, docker, log_path};
use crate::sessions::ctx::Ctx;
use crate::tools::common::free_bytes;

const KINDS: &[(&str, Kind)] = &[
    ("leftover", Kind::Leftover),
    ("named", Kind::Named),
    ("log", Kind::Log),
    ("docker-cache", Kind::DockerCache),
    ("image", Kind::Image),
    ("package", Kind::Package),
    ("target", Kind::Target),
    ("session", Kind::Session),
    ("volume", Kind::Volume),
];
/// The keeper's runs are at least this far apart.
const EVERY_SECS: i64 = 600;
/// And this far when the last one could not free enough.
const EVERY_STUCK_SECS: i64 = 3600;
/// On a disk over 95 % full, a target folder unchanged this long may go.
const HASTY_SECS: i64 = 6 * 3600;
/// Rows shown per kind without `--all`.
const SHOWN: usize = 5;

pub fn command() -> Command {
    Command::new("clean")
        .about("List this computer's garbage and what is kept and why; with --apply remove the garbage (design 30.10)")
        .arg(
            Arg::new("apply")
                .long("apply")
                .action(ArgAction::SetTrue)
                .help("Remove it; each removal is checked again and logged"),
        )
        .arg(
            Arg::new("kind")
                .long("kind")
                .value_name("KIND")
                .action(ArgAction::Append)
                .value_parser(KINDS.iter().map(|k| k.0).collect::<Vec<_>>())
                .help("Only this kind; may be given more than once"),
        )
        .arg(
            Arg::new("all")
                .long("all")
                .action(ArgAction::SetTrue)
                .help("Show every row, not the largest of each kind"),
        )
        .arg(
            Arg::new("minutes")
                .long("minutes")
                .value_name("N")
                .default_value("5")
                .value_parser(clap::value_parser!(u64).range(1..=600))
                .help("Look through folders for at most this long"),
        )
        .arg(
            Arg::new("auto")
                .long("auto")
                .action(ArgAction::SetTrue)
                .hide(true)
                .conflicts_with_all(["apply", "kind", "all"]),
        )
        .arg(crate::output::json_flag())
}

pub fn run(m: &ArgMatches, ctx: &crate::repo::Ctx, io: &mut crate::repo::Io<'_>) -> u8 {
    match clean(m, ctx, io) {
        Ok(failed) => u8::from(failed),
        Err(e) => {
            crate::say!(io.err, "foremain scratch clean: {e}\nnothing was removed");
            2
        }
    }
}

fn clean(
    m: &ArgMatches,
    ctx: &crate::repo::Ctx,
    io: &mut crate::repo::Io<'_>,
) -> Result<bool, String> {
    let home = PathBuf::from(ctx.vars.get("HOME").ok_or("HOME is unset")?);
    let config = config(&ctx.user_config().required()?, &home)?;
    // Nobody waits for the keeper's run.
    let minutes = match m.get_one::<u64>("minutes") {
        Some(n) if !m.get_flag("auto") => *n,
        _ => 30,
    };
    let run = Run {
        places: Places::new(&home, ctx.vars.get("TMPDIR"), &config),
        now: foremain_sys::clock::unix_secs(),
        until: Instant::now() + Duration::from_secs(60 * minutes),
        state: ctx.vars.paths().state().map_err(|e| e.to_string())?,
        config,
    };
    if m.get_flag("auto") {
        auto(&run, ctx, io);
        return Ok(false);
    }
    let kinds: Vec<Kind> = m
        .get_many::<String>("kind")
        .into_iter()
        .flatten()
        .filter_map(|n| KINDS.iter().find(|k| k.0 == n.as_str()).map(|k| k.1))
        .collect();
    let wanted = |k: Kind| kinds.is_empty() || kinds.contains(&k);
    let mut used = InUse::read(&home)?;
    let with_docker = kinds.is_empty() || kinds.iter().any(|k| k.docker());
    let (folders, dockers) = std::thread::scope(|s| {
        let d = s.spawn(|| with_docker.then(|| docker::find(run.now)));
        (run.folders(&used, wanted), d.join())
    });
    let mut errors = Vec::new();
    if Instant::now() >= run.until {
        errors.push("everything: the time was up; --minutes gives it more".to_owned());
    }
    let mut items: Vec<Item> = match dockers {
        Ok(Some(Ok(v))) => v,
        Ok(Some(Err(e))) => {
            errors.push(e);
            Vec::new()
        }
        Ok(None) => Vec::new(),
        Err(_) => return Err("looking at docker failed".into()),
    };
    if wanted(Kind::Journal) {
        items.extend(super::journal());
    }
    items.retain(|i| wanted(i.kind));
    let apply = m.get_flag("apply");
    if apply {
        for i in items.iter_mut().filter(|i| i.kept.is_none()) {
            if let Err(e) = run.remove_docker(i) {
                i.kept = Some(e);
            }
        }
    }
    for (c, mut i) in folders {
        if apply && i.kept.is_none() {
            match run.remove_folder(&c, &mut used) {
                Ok(done) => i = done,
                Err(e) => i.kept = Some(e),
            }
        }
        items.push(i);
    }
    items.sort_by_key(|i| (i.kind, std::cmp::Reverse(i.bytes)));
    if m.get_flag("json") {
        let (recent, old): (Vec<&Item>, Vec<&Item>) = items.iter().partition(|i| i.recent);
        let (kept, garbage): (Vec<&Item>, Vec<&Item>) =
            old.into_iter().partition(|i| i.kept.is_some());
        crate::say!(
            io.out,
            "{}",
            serde_json::to_string_pretty(&crate::output::stamped(
                foremain_core::schema::Output::ScratchClean,
                &json!({
                    "applied": apply,
                    "bytes": garbage.iter().map(|i| i.bytes).sum::<u64>(),
                    "garbage": garbage,
                    "kept": kept,
                    "recent": recent,
                    "errors": errors,
                })
            ))
            .unwrap_or_default()
        );
    } else {
        crate::say!(io.out, "{}", render(&items, apply, m.get_flag("all")));
        if apply {
            crate::say!(io.out, "log: {}", log_path(&run.state).display());
        }
        for e in &errors {
            crate::say!(io.err, "not looked at: {e}");
        }
    }
    Ok(!errors.is_empty())
}

pub(super) fn days(secs: i64) -> String {
    match secs / 3600 {
        h if h < 48 => format!("{h} h"),
        h => format!("{} days", h / 24),
    }
}

fn render(items: &[Item], applied: bool, all: bool) -> String {
    let mut by: BTreeMap<Kind, Vec<&Item>> = BTreeMap::new();
    for i in items.iter().filter(|i| i.kept.is_none()) {
        by.entry(i.kind).or_default().push(i);
    }
    let sum = |v: &[&Item]| v.iter().map(|i| i.bytes).sum::<u64>();
    let shown = if all { usize::MAX } else { SHOWN };
    let more = |n: usize| {
        (n > shown).then(|| format!("\n           and {} more (--all shows them)", n - shown))
    };
    let mut s = format!(
        "{} {}",
        if applied { "removed" } else { "would remove" },
        bytes(by.values().map(|v| sum(v)).sum())
    );
    if !applied && !by.is_empty() {
        s.push_str(" (--apply removes it)");
    }
    for (k, v) in &by {
        s.push_str(&format!(
            "\n{:>7}  {}: {}",
            bytes(sum(v)),
            k.label(),
            v.len()
        ));
        for i in v.iter().take(shown) {
            s.push_str(&format!("\n  {:>9}  {}", bytes(i.bytes), i.what));
            if i.idle_secs > 0 {
                s.push_str(&format!("  unchanged {}", days(i.idle_secs)));
            }
        }
        s.extend(more(v.len()));
    }
    let mut recent: Vec<&Item> = items.iter().filter(|i| i.recent).collect();
    recent.sort_by_key(|i| std::cmp::Reverse(i.bytes));
    if !recent.is_empty() {
        s.push_str(&format!(
            "\nused too lately to remove: {}, {}",
            recent.len(),
            bytes(sum(&recent))
        ));
        for i in recent.iter().take(shown) {
            s.push_str(&format!(
                "\n  {:>9}  {}  changed {} ago, {}",
                bytes(i.bytes),
                i.what,
                days(i.idle_secs),
                i.kept.as_deref().unwrap_or("")
            ));
        }
        s.extend(more(recent.len()));
    }
    let mut kept: Vec<&Item> = items
        .iter()
        .filter(|i| i.kept.is_some() && !i.recent)
        .collect();
    kept.sort_by_key(|i| std::cmp::Reverse(i.bytes));
    if !kept.is_empty() {
        s.push_str(&format!(
            "\nkept for you to decide: {}, {}",
            kept.len(),
            bytes(sum(&kept))
        ));
        let shown = if all { usize::MAX } else { 4 * SHOWN };
        for i in kept.iter().take(shown) {
            s.push_str(&format!(
                "\n  {:>9}  {}  {}",
                bytes(i.bytes),
                i.what,
                i.kept.as_deref().unwrap_or("")
            ));
        }
        if kept.len() > shown {
            s.push_str(&format!(
                "\n           and {} more (--all shows them)",
                kept.len() - shown
            ));
        }
    }
    s
}

// ── the keeper's run ──

/// A disk that runs low, and how many bytes free would be enough.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Low {
    pub mount: String,
    pub enough: u64,
    pub total: u64,
}

/// The disks with too little free, or full within a day at the last hour's
/// rate. Enough is `free_to`, and room for a day at that rate.
pub fn low(r: &Resources, c: &Config) -> Vec<Low> {
    r.disks
        .iter()
        .filter(|d| d.total > 0)
        .filter_map(|d: &Disk| {
            let filling = d.full_in_secs.filter(|s| *s <= DISK_FULL_DAY_SECS);
            let short = d.available < d.total / 100 * c.free_below;
            if !short && filling.is_none() {
                return None;
            }
            let day = filling.map_or(0, |s| {
                let s = u64::try_from(s.max(1)).unwrap_or(1);
                d.available / s * DISK_FULL_DAY_SECS.unsigned_abs()
            });
            Some(Low {
                mount: d.mount.clone(),
                total: d.total,
                enough: (d.total / 100 * c.free_to).max(day).min(d.total),
            })
        })
        .collect()
}

/// What the last run by the keeper did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Last {
    at: i64,
    freed: u64,
    removed: usize,
    still_low: Vec<String>,
}

fn last_path(state: &Path) -> PathBuf {
    state.join("disk/last.json")
}

fn last(state: &Path) -> Option<Last> {
    serde_json::from_slice(&fs::read(last_path(state)).ok()?).ok()
}

/// One keeper pass: with `disk.clean` on and a disk low, start the cleaning
/// as its own process. Returns a line for the keeper's log.
pub fn keeper_pass(ctx: &Ctx) -> Option<String> {
    let c = match ctx
        .user_config()
        .required()
        .and_then(|u| config(&u, &ctx.home))
    {
        Ok(c) => c,
        Err(e) => return Some(format!("disk care: {e}; nothing is cleaned")),
    };
    if !c.clean.0 {
        return None;
    }
    let low = low(
        &crate::peripheral::resources::sample(&ctx.state, ctx.now),
        &c,
    );
    if low.is_empty() {
        return None;
    }
    if let Some(l) = last(&ctx.state) {
        let every = if l.still_low.is_empty() {
            EVERY_SECS
        } else {
            EVERY_STUCK_SECS
        };
        if ctx.now - l.at < every {
            return None;
        }
    }
    let mounts: Vec<&str> = low.iter().map(|l| l.mount.as_str()).collect();
    match start(ctx) {
        Ok(pid) => Some(format!(
            "disk care: {} low; cleaning (pid {pid})",
            mounts.join(", ")
        )),
        Err(e) => Some(format!("disk care did not start: {e}")),
    }
}

fn start(ctx: &Ctx) -> Result<u32, String> {
    let io = |e: std::io::Error| e.to_string();
    let exe = std::env::current_exe().map_err(io)?;
    let file = crate::hook::state::open_log(&ctx.state.join("disk-care.log")).map_err(io)?;
    let mut cmd = Process::new(exe);
    cmd.args(["scratch", "clean", "--auto"])
        .stdin(Stdio::null())
        .stdout(file.try_clone().map_err(io)?)
        .stderr(file);
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    let mut child = cmd.spawn().map_err(io)?;
    let pid = child.id();
    // Reaped on its own thread so the keeper leaves no zombie.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(pid)
}

/// Clean the low disks, gentlest kind first, until each has enough.
fn auto(run: &Run, ctx: &crate::repo::Ctx, io: &mut crate::repo::Io<'_>) {
    let ctx = match Ctx::from_repo(ctx) {
        Ok(c) => c,
        Err(e) => {
            crate::say!(io.err, "disk care: {e}");
            return;
        }
    };
    let lock = run.state.join("disk/lock");
    let held = fs::create_dir_all(run.state.join("disk"))
        .and_then(|()| fs::File::create(&lock))
        .map_err(|e| e.to_string())
        .and_then(|f| f.try_lock().map(|()| f).map_err(|e| e.to_string()));
    let _held = match held {
        Ok(f) => f,
        Err(e) => {
            crate::say!(io.err, "disk care: {}: {e}", lock.display());
            return;
        }
    };
    let low = low(
        &crate::peripheral::resources::sample(&run.state, run.now),
        &run.config,
    );
    let mut done = Last {
        at: run.now,
        ..Last::default()
    };
    match free_up(run, &low, io) {
        Ok(items) => {
            done.freed = items.iter().map(|i| i.bytes).sum();
            done.removed = items.len();
        }
        Err(e) => crate::say!(io.err, "disk care: {e}; nothing was removed"),
    }
    done.still_low = low
        .iter()
        .filter(|l| !enough(l))
        .map(|l| l.mount.clone())
        .collect();
    if let Ok(b) = serde_json::to_vec(&done) {
        let _ = crate::hook::state::write_private(&last_path(&run.state), &b);
    }
    if low.is_empty() {
        return;
    }
    let mut line = format!(
        "disk care on {}: removed {} of garbage ({} item(s)); log {}",
        ctx.machine,
        bytes(done.freed),
        done.removed,
        log_path(&run.state).display()
    );
    if !done.still_low.is_empty() {
        line.push_str(&format!(
            ". Still low: {}. `foremain scratch clean` lists what is left to decide",
            done.still_low.join(", ")
        ));
    }
    crate::say!(io.out, "{line}");
    crate::peripheral::resources::post_to_sessions(&ctx, &line);
}

/// Under a twentieth free.
fn full(l: &Low) -> bool {
    free_bytes(Path::new(&l.mount)).is_some_and(|f| f < l.total / 20)
}

fn enough(l: &Low) -> bool {
    free_bytes(Path::new(&l.mount)).is_some_and(|f| f >= l.enough)
}

fn free_up(run: &Run, low: &[Low], io: &mut crate::repo::Io<'_>) -> Result<Vec<Item>, String> {
    let dev = |p: &Path| fs::metadata(p).ok().map(|m| MetadataExt::dev(&m));
    let mut used = InUse::read(&run.places.home)?;
    let mut out = Vec::new();
    let mut dockers: Option<Vec<Item>> = None;
    // Last, on a disk all but full: target folders unused for hours, not days.
    let hasty = std::iter::once(("target", Kind::Target, true));
    let steps = KINDS.iter().map(|(n, k)| (*n, *k, false)).chain(hasty);
    for (name, kind, hasty) in steps {
        let short: Vec<u64> = low
            .iter()
            .filter(|l| !enough(l) && (!hasty || full(l)))
            .filter_map(|l| dev(Path::new(&l.mount)))
            .collect();
        if short.is_empty() {
            break;
        }
        if kind.docker() {
            // Docker's data may be on a disk with room, or in a virtual
            // machine: cleaning it would free nothing here.
            let here =
                || docker::root().is_some_and(|r| dev(&r).is_some_and(|d| short.contains(&d)));
            let items = dockers.get_or_insert_with(|| {
                if !here() {
                    return Vec::new();
                }
                docker::find(run.now).unwrap_or_else(|e| {
                    crate::say!(io.err, "disk care: {name}: {e}");
                    Vec::new()
                })
            });
            for i in items.iter().filter(|i| i.kind == kind && i.kept.is_none()) {
                match run.remove_docker(i) {
                    Ok(i) => out.push(i),
                    Err(e) => crate::say!(io.err, "disk care: kept {}: {e}", i.what),
                }
            }
            continue;
        }
        // Found when its turn comes: gentler kinds may free enough first.
        let mut found: Vec<(Candidate, Item)> =
            find::candidates(&run.places, &run.config, &|k| k == kind, run.until)
                .iter()
                .filter(|c| dev(&c.path).is_some_and(|d| short.contains(&d)))
                .map(|c| {
                    let mut c = c.clone();
                    if hasty {
                        c.idle = HASTY_SECS;
                    }
                    let i = run.judge(&c, &used);
                    (c, i)
                })
                .filter(|(_, i)| i.kept.is_none())
                .collect();
        found.sort_by_key(|(_, i)| std::cmp::Reverse(i.bytes));
        for (c, _) in found {
            let d = dev(&c.path);
            if low
                .iter()
                .all(|l| enough(l) || dev(Path::new(&l.mount)) != d)
            {
                continue;
            }
            match run.remove_folder(&c, &mut used) {
                Ok(i) => out.push(i),
                Err(e) => crate::say!(io.err, "disk care: kept {}: {e}", c.path.display()),
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn disk(available: u64, full_in_secs: Option<i64>) -> Resources {
        Resources {
            disks: vec![Disk {
                mount: "/".into(),
                total: 1_000_000,
                available,
                full_in_secs,
            }],
            ..Resources::default()
        }
    }

    #[test]
    fn low_is_little_room_or_little_time() {
        let c = Config::default();
        let enough = |r| low(&r, &c).first().map(|l| l.enough);
        assert_eq!(enough(disk(160_000, None)), None);
        assert_eq!(enough(disk(149_999, None)), Some(250_000));
        assert_eq!(enough(disk(500_000, Some(2 * 86_400))), None);
        // Losing 11 bytes a second: a day needs 950 400.
        assert_eq!(enough(disk(500_000, Some(43_200))), Some(950_400));
        assert_eq!(enough(disk(500_000, Some(60))), Some(1_000_000));
    }
}
