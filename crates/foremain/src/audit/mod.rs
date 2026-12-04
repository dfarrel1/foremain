//! `foremain audit` (design 35): a receipt of the time and money agents
//! spent on waste a foremAIn feature removes, read from the session logs on
//! this computer. Read-only; opens no network connection.

#![allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_possible_wrap
)]

pub mod model;
pub mod persona;
pub mod prices;
pub mod readers;
pub mod render;
pub mod rules;

use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Arg, ArgAction, ArgMatches, Command};
use serde_json::{Value, json};

use model::Session;
use readers::{Format, Homes, Store};
use render::{OperatorType, Previous, Read, Receipt, Skipped, Style, Totals, Window};

/// The clap command.
pub fn command() -> Command {
    Command::new("audit")
        .about("A receipt of the time and money your agents wasted this week, from the logs on this computer (design 35)")
        .arg(Arg::new("since").long("since").value_name("7d|30d|YYYY-MM-DD").default_value("7d").help("Window start: a number of days back, or a date"))
        .arg(Arg::new("json").long("json").action(ArgAction::SetTrue).help("Print the receipt as JSON (audit.v1)"))
        .arg(Arg::new("no-save").long("no-save").action(ArgAction::SetTrue).help("Do not append this receipt's numbers to the local history file"))
        .arg(Arg::new("explain").long("explain").action(ArgAction::SetTrue).help("Print each category's rule and what removes it"))
        .arg(Arg::new("now").long("now").hide(true).value_name("RFC3339"))
        .arg(Arg::new("home").long("home").hide(true).value_name("DIR"))
        .arg(Arg::new("tz-offset").long("tz-offset").hide(true).value_name("SECONDS"))
        .arg(Arg::new("width").long("width").hide(true).value_name("COLUMNS"))
}

/// What one run reads and how.
#[derive(Debug, Clone)]
pub struct Opts {
    /// Where the stores are.
    pub homes: Homes,
    /// Window end (unix seconds).
    pub now: i64,
    /// Window start.
    pub since: i64,
    /// Local UTC offset in seconds.
    pub offset: i64,
}

fn parse_since(s: &str, now: i64) -> Option<i64> {
    if let Some(d) = s.strip_suffix('d') {
        let d: i64 = d.parse().ok()?;
        return (d > 0 && d <= 366).then_some(now - d * 86_400);
    }
    foremain_core::time::Timestamp::parse(&format!("{s}T00:00:00Z")).map(|t| t.unix).filter(|t| *t < now)
}

/// The local UTC offset, from `date +%z` (`+0100`), so `TZ` is honoured.
fn local_offset() -> i64 {
    let out = std::process::Command::new("date").arg("+%z").output();
    let Ok(out) = out else { return 0 };
    let s = String::from_utf8_lossy(&out.stdout);
    let s = s.trim();
    let (sign, digits) = match s.split_at_checked(1) {
        Some(("-", d)) => (-1, d),
        Some(("+", d)) => (1, d),
        _ => return 0,
    };
    let h: i64 = digits.get(0..2).and_then(|x| x.parse().ok()).unwrap_or(0);
    let m: i64 = digits.get(2..4).and_then(|x| x.parse().ok()).unwrap_or(0);
    sign * (h * 3600 + m * 60)
}

/// Read every file of every store, in parallel, and merge the streams of
/// one session (a main transcript and its subagents) into one.
pub fn gather(stores: &[Store]) -> (Vec<Session>, Vec<(&'static str, u64, u64)>) {
    let files: Vec<(&'static str, &PathBuf, Format)> = stores
        .iter()
        .flat_map(|s| s.files.iter().map(move |(p, f)| (s.harness, p, *f)))
        .collect();
    let threads = std::thread::available_parallelism().map_or(4, std::num::NonZero::get).min(16);
    let chunk = files.len().div_ceil(threads).max(1);
    let mut read: Vec<(&'static str, Session)> = std::thread::scope(|sc| {
        let handles: Vec<_> = files
            .chunks(chunk)
            .map(|part| {
                sc.spawn(move || {
                    part.iter()
                        .filter_map(|(h, p, f)| readers::read(p, *f).ok().map(|s| (*h, s)))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        handles.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
    });
    let mut counts: Vec<(&'static str, u64, u64)> = Vec::new();
    for s in stores.iter().filter(|s| s.skipped.is_none()) {
        counts.push((s.harness, s.files.len() as u64, 0));
    }
    read.sort_by(|a, b| (a.0, &a.1.id).cmp(&(b.0, &b.1.id)));
    let mut merged: Vec<Session> = Vec::new();
    for (_, s) in read {
        match merged.last_mut() {
            Some(last) if last.harness == s.harness && last.id == s.id => {
                let waits = s.waits.clone();
                last.absorb(s);
                last.waits.extend(waits);
            }
            _ => merged.push(s),
        }
    }
    for s in &mut merged {
        s.finish();
    }
    (merged, counts)
}

/// Whether a subscription sign-in is on this computer (design 35.4).
fn subscription(h: &Homes) -> bool {
    let has = |p: PathBuf, needle: &str| std::fs::read_to_string(p).is_ok_and(|t| t.contains(needle));
    h.claude.join(".credentials.json").exists()
        || has(h.home.join(".claude.json"), "\"oauthAccount\"")
        || has(h.codex.join("auth.json"), "\"tokens\"")
}

fn history_path(home: &Path) -> PathBuf {
    let state = std::env::var_os("XDG_STATE_HOME")
        .filter(|v| !v.is_empty())
        .map_or_else(|| home.join(".local/state"), PathBuf::from);
    state.join("foremain/audit/history.jsonl")
}

fn from_history(path: &Path, before: i64) -> Option<Totals> {
    let text = std::fs::read_to_string(path).ok()?;
    text.lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|v| v.get("until_unix").and_then(Value::as_i64).is_some_and(|u| u <= before))
        .last()
        .map(|v| Totals {
            seconds: v.pointer("/wasted/seconds").and_then(Value::as_i64).unwrap_or(0),
            usd: v.pointer("/wasted/usd").and_then(Value::as_f64).unwrap_or(0.0),
        })
}

fn save_history(path: &Path, r: &Receipt, until: i64) -> std::io::Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let mut o = std::fs::OpenOptions::new();
    o.create(true).append(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let mut f = o.open(path)?;
    let line = json!({
        "schema": "audit-history.v1",
        "until_unix": until,
        "window": r.window,
        "wasted": r.wasted,
        "spend_usd": r.spend_usd,
        "categories": r.categories.iter().map(|l| json!({"key": l.key, "count": l.count, "seconds": l.seconds, "usd": l.usd})).collect::<Vec<_>>(),
        "operator_type": r.operator_type.name,
        "version": foremain_core::VERSION,
    });
    writeln!(f, "{line}")
}

fn clipped(sessions: &[Session], since: i64, until: i64) -> Vec<Session> {
    sessions
        .iter()
        .map(|s| {
            let mut c = s.clone();
            rules::clip(&mut c, since, until);
            c
        })
        .filter(|s| !s.is_empty())
        .collect()
}

/// Build the receipt.
pub fn audit(o: &Opts) -> Receipt {
    let len = o.now - o.since;
    let stores = readers::discover(&o.homes, o.since - len);
    let (sessions, counts) = gather(&stores);
    let current = clipped(&sessions, o.since, o.now);
    let m = rules::measure(&current, o.offset);
    let reaches_back = sessions.iter().any(|s| s.calls.first().is_some_and(|c| c.ts < o.since - len / 2));
    let previous = if reaches_back {
        let p = rules::measure(&clipped(&sessions, o.since - len, o.since - 1), o.offset);
        Some(Previous { totals: render::totals(&p), from: "logs" })
    } else {
        from_history(&history_path(&o.homes.home), o.since + 3600).map(|t| Previous { totals: t, from: "history" })
    };
    let harnesses = counts
        .iter()
        .map(|(name, files, _)| Read {
            name,
            files: *files,
            sessions: m.sessions.iter().find(|(h, _)| h == name).map_or(0, |x| x.1),
        })
        .collect();
    let skipped = stores
        .iter()
        .filter_map(|s| s.skipped.as_ref().map(|r| Skipped { name: s.harness, reason: r.clone() }))
        .collect();
    let p = persona::pick(&m);
    Receipt {
        schema: "audit.v1",
        version: foremain_core::VERSION,
        window: Window {
            since: foremain_core::time::utc_seconds(o.since),
            until: foremain_core::time::utc_seconds(o.now),
            days: (len + 43_200) / 86_400,
        },
        harnesses,
        skipped,
        sessions: m.sessions.iter().map(|x| x.1).sum(),
        model_calls: m.calls,
        priced_calls: m.priced_calls,
        spend_usd: m.spend,
        billing: if subscription(&o.homes) { "api-equivalent" } else { "api" },
        prices_read_on: prices::READ_ON,
        categories: render::lines(&m),
        wasted: render::totals(&m),
        previous,
        operator_type: OperatorType { name: p.name, line: p.line },
        closing: persona::closing(&m),
    }
}

/// `--explain`.
pub fn explain() -> String {
    let rules = [
        "A shell command fails, and the identical command runs again in the same session with nothing in between that could change a file (no edit, no build, no other command but reads, waits and messages). Each such run counts while it keeps failing.",
        "A shell command runs 60 seconds or more and the identical command runs again in the same session within 30 minutes.",
        "Tool calls that poll CI (gh pr checks, gh run, --watch) or wait (sleep, Monitor), and the model calls that asked for them.",
        "From a usage-limit notice to the session's next model call.",
        "From the end of an agent's turn to your next prompt, for gaps from 1 minute to 4 hours.",
        "A model call after a pause of over 5 minutes that writes 50,000 tokens or more to the cache: the write price over a cache hit.",
        "Model calls whose context is over 200,000 tokens: the input cost of the part past 200k.",
        "Shell commands foremAIn's guards refuse (force push, hard reset, branch -D, clean -f, ...), counted once per session.",
    ];
    let mut o = String::new();
    for (i, meta) in rules::META.iter().enumerate() {
        o.push_str(&format!("{}\n  rule: {}\n  fix:  {} ({})\n\n", meta.label, rules[i], meta.fix, meta.status));
    }
    o.push_str("Every number is read from the agent logs on this computer. Nothing leaves it.\n");
    o
}

fn terminal_width() -> usize {
    std::env::var("COLUMNS")
        .ok()
        .and_then(|c| c.parse().ok())
        .or_else(|| ratatui::crossterm::terminal::size().ok().map(|(w, _)| usize::from(w)))
        .unwrap_or(80)
}

/// Run `foremain audit`.
pub fn run(m: &ArgMatches) -> ExitCode {
    if m.get_flag("explain") {
        print!("{}", explain());
        return ExitCode::SUCCESS;
    }
    let now = match m.get_one::<String>("now") {
        Some(s) => match foremain_core::time::Timestamp::parse(s) {
            Some(t) => t.unix,
            None => {
                eprintln!("foremain audit: --now {s} is not an RFC 3339 time");
                return ExitCode::from(2);
            }
        },
        None => std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64),
    };
    let since_s = m.get_one::<String>("since").map_or("7d", String::as_str);
    let Some(since) = parse_since(since_s, now) else {
        eprintln!("foremain audit: --since {since_s}: give a number of days (7d, 30d) up to 366, or a past date (2026-11-01)");
        return ExitCode::from(2);
    };
    let homes = match m.get_one::<String>("home") {
        Some(h) => Homes::at(Path::new(h)),
        None => match Homes::from_env() {
            Some(h) => h,
            None => {
                eprintln!("foremain audit: HOME is not set");
                return ExitCode::from(2);
            }
        },
    };
    let offset = m
        .get_one::<String>("tz-offset")
        .and_then(|s| s.parse().ok())
        .unwrap_or_else(local_offset);
    let o = Opts { homes, now, since, offset };
    let r = audit(&o);
    if m.get_flag("json") {
        println!("{}", serde_json::to_string_pretty(&r).unwrap_or_default());
    } else {
        let tty = std::io::stdout().is_terminal();
        let color = tty && std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty());
        let width = m.get_one::<String>("width").and_then(|w| w.parse().ok()).unwrap_or_else(terminal_width);
        print!("{}", render::terminal(&r, width, Style::new(color)));
    }
    if !m.get_flag("no-save")
        && let Err(e) = save_history(&history_path(&o.homes.home), &r, now)
    {
        eprintln!("foremain audit: could not save the history line: {e}");
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn since_forms() {
        let now = foremain_core::time::Timestamp::parse("2026-12-04T12:00:00Z").unwrap().unix;
        assert_eq!(parse_since("7d", now), Some(now - 7 * 86_400));
        assert_eq!(
            parse_since("2026-11-01", now),
            foremain_core::time::Timestamp::parse("2026-11-01T00:00:00Z").map(|t| t.unix)
        );
        assert_eq!(parse_since("0d", now), None);
        assert_eq!(parse_since("2027-01-01", now), None);
        assert_eq!(parse_since("soon", now), None);
    }
}
