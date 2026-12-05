//! `foremain retention`: keep nothing older than a set period in any store
//! foremAIn writes (design 39.10). A dry run unless `--apply`; off until a
//! period is set with `--days` or `retention.days` in
//! `${XDG_CONFIG_HOME}/foremain/config.yaml`. Each run that removes writes
//! one `retention.run` line to `audit.jsonl` with the counts per store; the
//! keeper runs it once a day when `retention.days` is set.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Arg, ArgAction, ArgMatches, Command};
use foremain_core::retention;
use foremain_sys::fsx::{self, Durability, Mode};

pub fn command() -> Command {
    Command::new("retention")
        .about("Remove what is older than the retention period from every store foremAIn writes (design 39.10); a dry run until --apply")
        .arg(
            Arg::new("days")
                .long("days")
                .value_name("N")
                .value_parser(clap::value_parser!(u32).range(1..))
                .help("The period in days; default retention.days in the user config"),
        )
        .arg(
            Arg::new("apply")
                .long("apply")
                .action(ArgAction::SetTrue)
                .help("Remove; without it only list what would go"),
        )
        .arg(Arg::new("json").long("json").action(ArgAction::SetTrue))
        .arg(Arg::new("now").long("now").hide(true).value_name("RFC3339"))
}

/// One store's file and what retention does to it.
#[derive(Debug, serde::Serialize)]
struct Item {
    path: String,
    /// `delete` (an archive wholly before the cutoff), `rewrite` (some
    /// lines are older) or `keep`.
    action: &'static str,
    removed_lines: usize,
    untimed_lines: usize,
}

/// The stores under `${XDG_STATE_HOME}`: the agent bus (every bus file and
/// its monthly archives) and foremAIn's own logs, spools and ledgers.
fn store_files(state: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    walk(&state.join("agent-bus/buses"), &mut out, &|n| {
        is_jsonl(n) || retention::archive_month(n).is_some()
    });
    let f = state.join("foremain");
    for name in [
        "audit.jsonl",
        "foremain.log",
        "deliver.log",
        "serve/actions.log",
    ] {
        out.push(f.join(name));
    }
    for dir in ["otel", "usage", "peripheral"] {
        walk(&f.join(dir), &mut out, &is_jsonl);
    }
    walk(&f.join("sessions"), &mut out, &|n| {
        n.ends_with(".events.jsonl")
    });
    out.retain(|p| p.is_file());
    out.sort();
    out.dedup();
    out
}

fn is_jsonl(name: &str) -> bool {
    Path::new(name)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("jsonl"))
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>, want: &dyn Fn(&str) -> bool) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() && !p.is_symlink() {
            walk(&p, out, want);
        } else if p.file_name().and_then(|n| n.to_str()).is_some_and(want) {
            out.push(p);
        }
    }
}

fn period(days: Option<u32>, config: &Path) -> Result<Option<u32>, String> {
    if let Some(d) = days {
        return Ok(Some(d));
    }
    let text = match fs::read_to_string(config) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", config.display())),
    };
    if text.trim().is_empty() {
        return Ok(None);
    }
    let v: serde_norway::Value =
        serde_norway::from_str(&text).map_err(|e| format!("{}: {e}", config.display()))?;
    match v.get("retention").and_then(|r| r.get("days")) {
        None => Ok(None),
        Some(d) => d
            .as_u64()
            .and_then(|d| u32::try_from(d).ok())
            .filter(|d| *d > 0)
            .map(Some)
            .ok_or_else(|| {
                format!(
                    "{}: retention.days must be a whole number of days, 1 or more",
                    config.display()
                )
            }),
    }
}

/// Rewrite `path` without its old lines. A line appended between the read
/// and the rename would be lost, so the size is checked again before the
/// rename and the file read again when it grew.
fn rewrite(path: &Path, cutoff: i64) -> std::io::Result<retention::Kept> {
    for _ in 0..5 {
        let text = fs::read_to_string(path)?;
        let k = retention::keep(&text, cutoff);
        if k.removed == 0 {
            return Ok(k);
        }
        if fs::metadata(path)?.len() != text.len() as u64 {
            continue;
        }
        fsx::write_atomic(path, k.text.as_bytes(), Mode::Private, Durability::Durable)?;
        return Ok(k);
    }
    Err(std::io::Error::other(
        "kept growing while being rewritten; try again",
    ))
}

fn now_of(m: &ArgMatches) -> Result<i64, String> {
    if let Some(s) = m.get_one::<String>("now") {
        return foremain_core::time::Timestamp::parse(s)
            .map(|t| t.unix)
            .ok_or_else(|| format!("--now {s} is not an RFC 3339 time"));
    }
    Ok(std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0)))
}

/// What retention does to each store file at `cutoff`; removes when `apply`.
fn sweep(state: &Path, cutoff: i64, apply: bool) -> (Vec<Item>, bool) {
    let mut items = Vec::new();
    let mut failed = false;
    for p in store_files(state) {
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let whole = retention::archive_month(name)
            .is_some_and(|(y, mo)| retention::month_before(y, mo, cutoff));
        let shown = p.strip_prefix(state).unwrap_or(&p).display().to_string();
        if whole {
            let lines = fs::read_to_string(&p).map_or(0, |t| t.lines().count());
            if apply && let Err(e) = fs::remove_file(&p) {
                eprintln!("foremain retention: {shown}: {e}");
                failed = true;
            }
            items.push(Item {
                path: shown,
                action: "delete",
                removed_lines: lines,
                untimed_lines: 0,
            });
            continue;
        }
        let r = if apply {
            rewrite(&p, cutoff)
        } else {
            fs::read_to_string(&p).map(|t| retention::keep(&t, cutoff))
        };
        match r {
            Ok(k) => items.push(Item {
                path: shown,
                action: if k.removed > 0 { "rewrite" } else { "keep" },
                removed_lines: k.removed,
                untimed_lines: k.untimed,
            }),
            Err(e) => {
                eprintln!("foremain retention: {shown}: {e}");
                failed = true;
            }
        }
    }
    (items, failed)
}

/// Append one `retention.run` line to `<own_state>/audit.jsonl`: the
/// period, the cutoff, and each store file changed with its line count.
fn audit(own_state: &Path, now: i64, days: u32, cutoff: &str, items: &[Item], via: &str) {
    let changed: Vec<&Item> = items.iter().filter(|i| i.action != "keep").collect();
    let line = serde_json::json!({
        "schema_version": 1,
        "at": foremain_core::time::Timestamp::from_unix(now).to_string(),
        "kind": "retention.run",
        "via": via,
        "days": days,
        "cutoff": cutoff,
        "removed_lines": changed.iter().map(|i| i.removed_lines).sum::<usize>(),
        "files": changed,
    });
    if let Err(e) = crate::hook::state::append_log(&own_state.join("audit.jsonl"), &line.to_string()) {
        eprintln!("foremain retention: audit.jsonl: {e}");
    }
}

/// One keeper pass (design 39.10): once a UTC day, when `retention.days`
/// is set in `config_file`, remove what is older than the period from the
/// stores under `state` (`${XDG_STATE_HOME}`) and write the audit line.
/// `own_state` is `${XDG_STATE_HOME}/foremain`. Returns a line for the
/// keeper's log when it ran or could not.
pub fn keeper_pass(state: &Path, own_state: &Path, config_file: &Path, now: i64) -> Option<String> {
    let days = match period(None, config_file) {
        Ok(Some(d)) => d,
        Ok(None) => return None,
        Err(e) => return Some(format!("retention: {e}")),
    };
    let mark = own_state.join("sessions/keeper/retention.last");
    let today = foremain_core::time::Timestamp::from_unix(now).to_string()[..10].to_owned();
    if fs::read_to_string(&mark).is_ok_and(|t| t.trim() == today) {
        return None;
    }
    // Marked first: a failing run is reported once a day, not every pass.
    if let Err(e) = mark
        .parent()
        .map_or(Ok(()), fs::create_dir_all)
        .and_then(|()| fs::write(&mark, &today))
    {
        return Some(format!("retention: {}: {e}", mark.display()));
    }
    let cutoff = now - i64::from(days) * 86_400;
    let (items, failed) = sweep(state, cutoff, true);
    let cutoff_ts = foremain_core::time::Timestamp::from_unix(cutoff).to_string();
    audit(own_state, now, days, &cutoff_ts, &items, "keeper");
    let removed: usize = items.iter().map(|i| i.removed_lines).sum();
    let files = items.iter().filter(|i| i.action != "keep").count();
    Some(format!(
        "retention: {days} days; removed {removed} line(s) from {files} file(s){}",
        if failed { "; some files could not be changed" } else { "" }
    ))
}

pub fn run(m: &ArgMatches) -> ExitCode {
    let paths = foremain_sys::paths::Paths::from_process();
    // Paths::state and ::config name foremAIn's own directories; the bus
    // lives beside foremAIn's state, under the same XDG_STATE_HOME.
    let (Ok(own_state), Ok(own_config)) = (paths.state(), paths.config()) else {
        eprintln!("foremain retention: no state or config directory (HOME unset)");
        return ExitCode::from(2);
    };
    let state = own_state.parent().unwrap_or(&own_state).to_path_buf();
    let config_file = own_config.join("config.yaml");
    let days = match period(m.get_one::<u32>("days").copied(), &config_file) {
        Ok(Some(d)) => d,
        Ok(None) => {
            println!(
                "retention: no period set, nothing removed\n  set one: --days <N>, or retention.days in {}",
                config_file.display()
            );
            return ExitCode::SUCCESS;
        }
        Err(e) => {
            eprintln!("foremain retention: {e}");
            return ExitCode::from(2);
        }
    };
    let now = match now_of(m) {
        Ok(n) => n,
        Err(e) => {
            eprintln!("foremain retention: {e}");
            return ExitCode::from(2);
        }
    };
    let cutoff = now - i64::from(days) * 86_400;
    let apply = m.get_flag("apply");
    let (items, failed) = sweep(&state, cutoff, apply);
    let cutoff_ts = foremain_core::time::Timestamp::from_unix(cutoff).to_string();
    if apply {
        audit(&own_state, now, days, &cutoff_ts, &items, "command");
    }
    if m.get_flag("json") {
        println!(
            "{}",
            serde_json::json!({
                "schema_version": 1, "days": days, "cutoff": cutoff_ts,
                "applied": apply, "files": items,
            })
        );
    } else {
        let verb = if apply { "removed" } else { "would remove" };
        println!(
            "retention: {days} days; {verb} what is older than {cutoff_ts} under {}",
            state.display()
        );
        for i in items.iter().filter(|i| i.action != "keep") {
            println!("  {:7} {} ({} line(s))", i.action, i.path, i.removed_lines);
        }
        let untimed: usize = items.iter().map(|i| i.untimed_lines).sum();
        if untimed > 0 {
            println!("  kept {untimed} line(s) that carry no time");
        }
        if !apply {
            println!("  dry run: add --apply to remove");
        }
    }
    if failed {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = 86_400;

    #[test]
    fn the_keeper_applies_the_period_once_a_day_and_audits_each_run() {
        let t = tempfile::tempdir().unwrap();
        let state = t.path().join("state");
        let own = state.join("foremain");
        let config = t.path().join("config.yaml");
        let now = foremain_core::time::Timestamp::parse("2026-12-05T12:00:00Z").unwrap().unix;
        let old = foremain_core::time::Timestamp::from_unix(now - 40 * DAY).to_string();
        let new = foremain_core::time::Timestamp::from_unix(now - DAY).to_string();
        fs::create_dir_all(&own).unwrap();
        let log = own.join("deliver.log");
        fs::write(&log, format!("{old} OLD\n{new} NEW\n")).unwrap();

        // No period: nothing happens and nothing is logged.
        assert_eq!(keeper_pass(&state, &own, &config, now), None);
        assert!(fs::read_to_string(&log).unwrap().contains("OLD"));

        fs::write(&config, "retention:\n  days: 30\n").unwrap();
        let line = keeper_pass(&state, &own, &config, now).unwrap();
        assert!(line.contains("removed 1 line(s) from 1 file(s)"), "{line}");
        let text = fs::read_to_string(&log).unwrap();
        assert!(!text.contains("OLD") && text.contains("NEW"), "{text}");
        let audit = fs::read_to_string(own.join("audit.jsonl")).unwrap();
        let v: serde_json::Value = serde_json::from_str(audit.lines().last().unwrap()).unwrap();
        assert_eq!(v["kind"], "retention.run");
        assert_eq!(v["via"], "keeper");
        assert_eq!(v["days"], 30);
        assert_eq!(v["removed_lines"], 1);
        assert_eq!(v["files"][0]["path"], "foremain/deliver.log");

        // The same day again: nothing runs.
        fs::write(&log, format!("{old} OLD2\n")).unwrap();
        assert_eq!(keeper_pass(&state, &own, &config, now + 60), None);
        assert!(fs::read_to_string(&log).unwrap().contains("OLD2"));
        // The next day: it runs again.
        assert!(keeper_pass(&state, &own, &config, now + DAY).is_some());
        assert!(!fs::read_to_string(&log).unwrap().contains("OLD2"));
        assert_eq!(fs::read_to_string(own.join("audit.jsonl")).unwrap().lines().count(), 2);
    }
}
