//! `foremain retention`: keep nothing older than a set period in any store
//! foremAIn writes (design 39.10). A dry run unless `--apply`; off until a
//! period is set with `--days`, `retention.days` in
//! `${XDG_CONFIG_HOME}/foremain/config.yaml`, or `retention.days` in the
//! team directory this machine applied (the shorter of the two). Every
//! applied run writes one line to `audit.jsonl`; the keeper runs it once a
//! day while a period is set.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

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
                .help("The period in days; default the shorter of retention.days in the user config and in the applied team directory"),
        )
        .arg(
            Arg::new("apply")
                .long("apply")
                .action(ArgAction::SetTrue)
                .help("Remove; without it only list what would go"),
        )
        .arg(crate::output::json_flag())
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
        "hunger/goldilocks.jsonl",
        "hunger/acted.jsonl",
        "dag/coupling/events.jsonl",
    ] {
        out.push(f.join(name));
    }
    for dir in ["otel", "usage", "peripheral", "disk"] {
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

/// The period in force: `flag`, else the shorter of `retention.days` in
/// the user config and in the applied team directory, both under
/// `config` (`${XDG_CONFIG_HOME}/foremain`).
pub(crate) fn period(
    flag: Option<u32>,
    user_config: &crate::user_config::Loaded,
    config: &Path,
) -> Result<Option<(u32, retention::Source)>, String> {
    if let Some(d) = flag {
        return Ok(Some((d, retention::Source::Flag)));
    }
    let file = config.join("config.yaml");
    let user = retention::user_days_in(&user_config.required()?)
        .map_err(|e| format!("{}: {e}", file.display()))?;
    let team = fs::read_to_string(config.join("converged/team/directory.json"))
        .ok()
        .and_then(|t| retention::team_days(&t));
    Ok(retention::in_force(user, team))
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
    Ok(foremain_sys::clock::unix_secs())
}

/// What retention does to each store file at `cutoff`; removes when `apply`.
fn sweep(state: &Path, cutoff: i64, apply: bool, err: &mut dyn Write) -> (Vec<Item>, bool) {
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
                crate::say!(err, "foremain retention: {shown}: {e}");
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
                crate::say!(err, "foremain retention: {shown}: {e}");
                failed = true;
            }
        }
    }
    (items, failed)
}

/// One line in `audit.jsonl` for an applied run: the period, where it
/// came from, and the lines removed from each store file that changed.
fn audit(
    own_state: &Path,
    days: u32,
    source: retention::Source,
    now: i64,
    items: &[Item],
    failed: bool,
    err: &mut dyn Write,
) {
    let changed: Vec<&Item> = items.iter().filter(|i| i.action != "keep").collect();
    let line = serde_json::json!({
        "schema_version": 1,
        "at": foremain_core::time::Timestamp::from_unix(now).to_string(),
        "kind": "retention.run",
        "days": days,
        "source": source.as_str(),
        "cutoff": foremain_core::time::Timestamp::from_unix(now - i64::from(days) * 86_400).to_string(),
        "removed_lines": changed.iter().map(|i| i.removed_lines).sum::<usize>(),
        "stores": changed.iter().map(|i| serde_json::json!({"path": i.path, "action": i.action, "removed_lines": i.removed_lines})).collect::<Vec<_>>(),
        "failed": failed,
    });
    if let Err(e) =
        crate::hook::state::append_log(&own_state.join("audit.jsonl"), &line.to_string())
    {
        crate::say!(err, "foremain retention: audit.jsonl: {e}");
    }
}

/// The keeper's daily run (design 39.10): once a day while a period is set
/// in the user config or the applied team directory, remove what is older
/// and write the audit line. Returns the line for the keeper's log.
pub fn keeper_pass(ctx: &crate::sessions::ctx::Ctx) -> Option<String> {
    // No config directory: no period can be set, so nothing to do.
    let Ok(config) = ctx.env.paths().config() else {
        return None;
    };
    let found = period(None, ctx.user_config(), &config);
    if matches!(found, Ok(None)) {
        return None;
    }
    let mark = ctx.keeper_dir().join("retention.last");
    let today = foremain_core::time::utc_seconds(ctx.now)[..10].to_owned();
    if fs::read_to_string(&mark).is_ok_and(|t| t.trim() == today) {
        return None;
    }
    // Marked first: a run that fails is logged and tried again tomorrow.
    if let Err(e) = fs::create_dir_all(ctx.keeper_dir())
        .and_then(|()| crate::hook::state::write_private(&mark, today.as_bytes()))
    {
        return Some(format!("retention: {}: {e}", mark.display()));
    }
    let (days, source) = match found {
        Ok(Some(p)) => p,
        Ok(None) => return None,
        Err(e) => return Some(format!("retention: {e}")),
    };
    let state = ctx.state.parent().unwrap_or(&ctx.state).to_path_buf();
    let mut err = std::io::stderr();
    let (items, failed) = sweep(&state, ctx.now - i64::from(days) * 86_400, true, &mut err);
    audit(&ctx.state, days, source, ctx.now, &items, failed, &mut err);
    let changed = items.iter().filter(|i| i.action != "keep").count();
    let lines: usize = items.iter().map(|i| i.removed_lines).sum();
    Some(format!(
        "retention: {days} days ({}); removed {lines} line(s) from {changed} file(s){}",
        source.as_str(),
        if failed {
            "; some files failed, see above"
        } else {
            ""
        }
    ))
}

pub fn run(m: &ArgMatches, ctx: &crate::repo::Ctx, io: &mut crate::repo::Io<'_>) -> u8 {
    let paths = ctx.vars.paths();
    // Paths::state and ::config name foremAIn's own directories; the bus
    // lives beside foremAIn's state, under the same XDG_STATE_HOME.
    let (Ok(own_state), Ok(own_config)) = (paths.state(), paths.config()) else {
        crate::say!(
            io.err,
            "foremain retention: no state or config directory (HOME unset)"
        );
        return 2;
    };
    let state = own_state.parent().unwrap_or(&own_state).to_path_buf();
    let config_file = own_config.join("config.yaml");
    let (days, source) = match period(
        m.get_one::<u32>("days").copied(),
        ctx.user_config(),
        &own_config,
    ) {
        Ok(Some(d)) => d,
        Ok(None) => {
            crate::say!(
                io.out,
                "retention: no period set, nothing removed\n  set one: --days <N>, retention.days in {}, or retention.days in the team directory",
                config_file.display()
            );
            return 0;
        }
        Err(e) => {
            crate::say!(io.err, "foremain retention: {e}");
            return if ctx.user_config().broken().is_some() {
                1
            } else {
                2
            };
        }
    };
    let now = match now_of(m) {
        Ok(n) => n,
        Err(e) => {
            crate::say!(io.err, "foremain retention: {e}");
            return 2;
        }
    };
    let cutoff = now - i64::from(days) * 86_400;
    let apply = m.get_flag("apply");
    let (items, failed) = sweep(&state, cutoff, apply, io.err);
    if apply {
        audit(&own_state, days, source, now, &items, failed, io.err);
    }
    let cutoff_ts = foremain_core::time::Timestamp::from_unix(cutoff).to_string();
    if m.get_flag("json") {
        crate::say!(
            io.out,
            "{}",
            serde_json::json!({
                "schema_version": 1, "days": days, "source": source.as_str(), "cutoff": cutoff_ts,
                "applied": apply, "files": items,
            })
        );
    } else {
        let verb = if apply { "removed" } else { "would remove" };
        crate::say!(
            io.out,
            "retention: {days} days ({}); {verb} what is older than {cutoff_ts} under {}",
            source.as_str(),
            state.display()
        );
        for i in items.iter().filter(|i| i.action != "keep") {
            crate::say!(
                io.out,
                "  {:7} {} ({} line(s))",
                i.action,
                i.path,
                i.removed_lines
            );
        }
        let untimed: usize = items.iter().map(|i| i.untimed_lines).sum();
        if untimed > 0 {
            crate::say!(io.out, "  kept {untimed} line(s) that carry no time");
        }
        if !apply {
            crate::say!(io.out, "  dry run: add --apply to remove");
        }
    }
    u8::from(failed)
}
