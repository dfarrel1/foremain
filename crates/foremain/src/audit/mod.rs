//! `foremain audit` (design 35): a receipt of the time and money agents
//! spent on waste a foremAIn feature removes, read from the session logs on
//! this computer. Read-only; opens no network connection.

#![allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_possible_wrap
)]

pub mod findings;
pub mod fmt;
pub mod habits;
pub mod image;
pub mod model;
pub mod prices;
pub mod readers;
pub mod render;
pub mod rules;
pub mod share;

use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};

use clap::{Arg, ArgAction, ArgMatches, Command};
use serde_json::{Value, json};

use model::Session;
use readers::{Format, Homes, Store};
use render::{Previous, Read, Receipt, Skipped, Style, Totals, Window};

/// The clap command.
pub fn command() -> Command {
    Command::new("audit")
        .about("The biggest measured sources of agent waste on this computer's logs, each with its fix (design 35)")
        .arg(Arg::new("since").long("since").value_name("7d|30d|YYYY-MM-DD").default_value("7d").help("Window start: a number of days back, or a date"))
        .arg(crate::output::json_flag().help("Print the result as JSON (audit.v2)"))
        .arg(Arg::new("no-save").long("no-save").action(ArgAction::SetTrue).help("Do not append this receipt's numbers to the local history file"))
        .arg(Arg::new("explain").long("explain").action(ArgAction::SetTrue).help("Print how each finding and category is measured and what removes it"))
        .arg(Arg::new("image").long("image").value_name("FILE.png").help("Also write the share image to this file (SVG when the name ends in .svg)"))
        .arg(Arg::new("size").long("size").value_name("landscape|portrait").default_value("landscape").help("The image's shape: landscape 1200x630 (X, LinkedIn) or portrait 1080x1350 (phones)"))
        .arg(
            Arg::new("character")
                .long("character")
                .value_name("NAME")
                .default_value("sunny")
                .value_parser(clap::builder::PossibleValuesParser::new(
                    image::CHARACTERS.iter().map(|c| {
                        image::OLD_NAMES
                            .iter()
                            .filter(|(_, new)| new == c)
                            .fold(clap::builder::PossibleValue::new(*c), |v, (old, _)| {
                                v.alias(*old)
                            })
                    }),
                ))
                .help("Who sits in the share image's scene: sunny, fresh, patience, steady or zenthrax"),
        )
        .arg(Arg::new("share").long("share").action(ArgAction::SetTrue).help("Write both images, copy one to the clipboard and open a prefilled post; foremAIn uploads nothing"))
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
    /// Show a progress line on standard error.
    pub progress: bool,
    /// The XDG state base (`${XDG_STATE_HOME:-$HOME/.local/state}`), by
    /// the `foremain_sys::paths` rule; `None` when there is none.
    pub state_home: Option<PathBuf>,
}

fn parse_since(s: &str, now: i64) -> Option<i64> {
    if let Some(d) = s.strip_suffix('d') {
        let d: i64 = d.parse().ok()?;
        return (d > 0 && d <= 366).then_some(now - d * 86_400);
    }
    foremain_core::time::Timestamp::parse(&format!("{s}T00:00:00Z"))
        .map(|t| t.unix)
        .filter(|t| *t < now)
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
pub fn gather(
    stores: &[Store],
    not_before: i64,
    progress: bool,
) -> (Vec<Session>, Vec<(&'static str, u64, u64)>) {
    let files: Vec<(&'static str, &PathBuf, Format)> = stores
        .iter()
        .flat_map(|s| s.files.iter().map(move |(p, f)| (s.harness, p, *f)))
        .collect();
    // Largest first from a shared queue, so one big file does not hold up
    // a thread that was handed several.
    let mut files: Vec<(&'static str, &PathBuf, Format, u64)> = files
        .into_iter()
        .map(|(h, p, f)| (h, p, f, std::fs::metadata(p).map_or(0, |m| m.len())))
        .collect();
    files.sort_by_key(|f| std::cmp::Reverse(f.3));
    let next = std::sync::atomic::AtomicUsize::new(0);
    let done = std::sync::atomic::AtomicBool::new(false);
    let bytes: u64 = files.iter().map(|f| f.3).sum();
    let threads = std::thread::available_parallelism()
        .map_or(4, std::num::NonZero::get)
        .min(32);
    let mut read: Vec<(&'static str, Session)> = std::thread::scope(|sc| {
        if progress && !files.is_empty() {
            sc.spawn(|| {
                let total = files.len();
                let gb = bytes as f64 / 1e9;
                while !done.load(std::sync::atomic::Ordering::Relaxed) {
                    let n = next.load(std::sync::atomic::Ordering::Relaxed).min(total);
                    eprint!(
                        "\r  Reading {} of {} agent session files ({gb:.1} GB) on this computer...",
                        fmt::count(n as u64),
                        fmt::count(total as u64)
                    );
                    std::thread::sleep(std::time::Duration::from_millis(200));
                }
                eprint!("\r{}\r", " ".repeat(78));
            });
        }
        let handles: Vec<_> = (0..threads)
            .map(|_| {
                sc.spawn(|| {
                    let mut out = Vec::new();
                    loop {
                        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some((h, p, f, _)) = files.get(i) else {
                            break;
                        };
                        if let Ok(s) = readers::read(p, *f, not_before) {
                            out.push((*h, s));
                        }
                    }
                    out
                })
            })
            .collect();
        let all = handles
            .into_iter()
            .flat_map(|h| h.join().unwrap_or_default())
            .collect();
        done.store(true, std::sync::atomic::Ordering::Relaxed);
        all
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
    let has =
        |p: PathBuf, needle: &str| std::fs::read_to_string(p).is_ok_and(|t| t.contains(needle));
    h.claude.join(".credentials.json").exists()
        || has(h.home.join(".claude.json"), "\"oauthAccount\"")
        || has(h.codex.join("auth.json"), "\"tokens\"")
}

/// The history file, under the state base.
const HISTORY: &str = "foremain/audit/history.jsonl";

fn history_path(o: &Opts) -> Option<PathBuf> {
    o.state_home.as_ref().map(|s| s.join(HISTORY))
}

fn from_history(path: &Path, before: i64) -> Option<(Totals, Option<f64>)> {
    let text = std::fs::read_to_string(path).ok()?;
    text.lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .rfind(|v| {
            v.get("until_unix")
                .and_then(Value::as_i64)
                .is_some_and(|u| u <= before)
        })
        .map(|v| {
            (
                Totals {
                    seconds: v
                        .pointer("/wasted/seconds")
                        .and_then(Value::as_i64)
                        .unwrap_or(0),
                    usd: v
                        .pointer("/wasted/usd")
                        .and_then(Value::as_f64)
                        .unwrap_or(0.0),
                },
                v.get("work_share").and_then(Value::as_f64),
            )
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
        "schema": "audit-history.v2",
        "until_unix": until,
        "window": r.window,
        "wasted": r.wasted,
        "spend_usd": r.spend_usd,
        "categories": r.categories.iter().map(|l| json!({"key": l.key, "count": l.count, "seconds": l.seconds, "usd": l.usd})).collect::<Vec<_>>(),
        "work_share": r.tokens.work,
        "findings": r.findings.iter().map(|f| json!({"key": f.key, "share": f.share, "amount": f.amount, "usd": f.usd})).collect::<Vec<_>>(),
        "code_lines": r.code.as_ref().map_or(0, |c| c.lines),
        "habits": r.habits.iter().map(|h| json!({"key": h.key, "count": h.count})).collect::<Vec<_>>(),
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
    let stores = readers::discover(&o.homes, o.since - len - rules::IDLE_MAX);
    // Lines from before the earlier window are read back as far as a counted
    // wait can reach, so a wait across a window's start is seen whatever the
    // window (rules::IDLE_MAX).
    let (sessions, counts) = gather(&stores, o.since - len - rules::IDLE_MAX, o.progress);
    let current = clipped(&sessions, o.since, o.now);
    let m = rules::measure(&current, o.offset);
    let roles = o
        .state_home
        .as_deref()
        .map(crate::sessions::budget::recorded_roles_in)
        .unwrap_or_default();
    let over_budget_by_role =
        crate::sessions::budget::by_role(&current, &roles, rules::CONTEXT_BUDGET)
            .into_iter()
            .filter(|r| r.calls_over > 0)
            .collect();
    let reaches_back = sessions
        .iter()
        .any(|s| s.calls.first().is_some_and(|c| c.ts < o.since - len / 2));
    let previous = if reaches_back {
        let p = rules::measure(&clipped(&sessions, o.since - len, o.since - 1), o.offset);
        let sp = render::split(&p);
        Some(Previous {
            totals: render::totals(&p),
            from: "logs",
            work_share: (sp.weighted > 0.0).then_some(sp.work),
        })
    } else {
        history_path(o)
            .and_then(|p| from_history(&p, o.since + 3600))
            .map(|(t, w)| Previous {
                totals: t,
                from: "history",
                work_share: w,
            })
    };
    let harnesses = counts
        .iter()
        .map(|(name, files, _)| Read {
            name,
            files: *files,
            sessions: m
                .sessions
                .iter()
                .find(|(h, _)| h == name)
                .map_or(0, |x| x.1),
        })
        .collect();
    let skipped = stores
        .iter()
        .filter_map(|s| {
            s.skipped.as_ref().map(|r| Skipped {
                name: s.harness,
                reason: r.clone(),
            })
        })
        .collect();
    Receipt {
        schema: "audit.v2",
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
        billing: if subscription(&o.homes) {
            "api-equivalent"
        } else {
            "api"
        },
        prices_read_on: prices::READ_ON,
        tokens: render::split(&m),
        findings: findings::findings(&m),
        code: findings::code(&m, o.offset),
        habits: findings::habits(&m),
        categories: render::lines(&m),
        wasted: render::totals(&m),
        previous,
        over_budget_by_role,
    }
}

/// `--explain`.
pub fn explain() -> String {
    let mut o = String::from(
        "FINDINGS (ranked by share; each weighted token is counted in one finding at most)\n\n",
    );
    let rows = [
        (
            "Long sessions",
            "Model calls whose context (input + cache write + cache read) is over 200,000 tokens: the part of each call's weighted input past 200k.",
            "End the session at each task boundary; carry a handoff note, not the transcript.",
        ),
        (
            "Waiting and polling",
            "Model calls whose tool was a wait or a CI poll (sleep, until, Monitor, gh pr checks, gh run, --watch): their weighted tokens.",
            "Wait in one shell command that returns when the thing is done.",
        ),
        (
            "Git and PR upkeep",
            "Model calls whose tool was git or gh housekeeping: their weighted tokens.",
            "Script the routine sequence; merge with gh pr merge --auto.",
        ),
        (
            "Status and messaging",
            "Model calls with no work tool (replies, summaries, to-do updates) or that message other agents: their weighted tokens.",
            "Ask for one report when the task ends.",
        ),
        (
            "Context cached again",
            "A call after a pause of over 5 minutes that writes 50,000 tokens or more to the cache: the write over a cache hit.",
            "Answer within 5 minutes or end the session first.",
        ),
        (
            "Slow commands run again",
            "A shell command of 60 s or more run again unchanged in the same session within 30 minutes: agent time of the repeats, as a share of active agent time.",
            "Probe the one question in seconds (the inchworm skill).",
        ),
        (
            "Failing commands run again",
            "A failed shell command run again with no edit in between: agent time of the repeats.",
            "Read the error and change something first.",
        ),
        (
            "Code the agents wrote",
            "Lines added by edit tools per session (new lines of each edit, every line of a written file, + lines of a patch); the largest sessions by size and date.",
            "Size the ask; plan and expected diff size first; read before merging; delete more than you add when simplifying.",
        ),
    ];
    for (name, rule, fix) in rows {
        o.push_str(&format!(
            "{name}\n  measured: {rule}\n  fix:      {fix}\n\n"
        ));
    }
    o.push_str("HABITS (counted)\n\n");
    for h in findings::HABITS {
        o.push_str(&format!(
            "{}\n  fix:      {}\n  change:   {}\n\n",
            h.title, h.fix, h.action
        ));
    }
    o.push_str("Weighted tokens = input + cache write x 1.25 + cache read x 0.1 + output x 5.\nWork = edit, read, build-test calls; overhead = wait, ci-poll, git-pr, messaging, status, tooling; other = the rest.\n\nCATEGORIES (in the JSON and THE REST)\n\n");
    let rules = [
        "A shell command fails, and the identical command runs again in the same session with nothing in between that could change a file.",
        "A shell command runs 60 seconds or more and the identical command runs again in the same session within 30 minutes.",
        "Tool calls that poll CI (gh pr checks, gh run, --watch) or wait (sleep, Monitor), and the model calls that asked for them.",
        "From a usage-limit notice to the session's next model call.",
        "From the end of an agent's turn to your next prompt, for gaps from 1 minute to 4 hours.",
        "A model call after a pause of over 5 minutes that writes 50,000 tokens or more to the cache: the write price over a cache hit.",
        "Model calls whose context is over 200,000 tokens: the input cost of the part past 200k.",
        "Shell commands foremAIn's guards refuse (force push, hard reset, branch -D, clean -f, ...), counted once per session.",
    ];
    for (i, meta) in rules::META.iter().enumerate() {
        o.push_str(&format!("{}\n  rule: {}\n\n", meta.label, rules[i]));
    }
    o.push_str("Every number is read from the agent logs on this computer. Nothing leaves it.\n");
    o
}

fn terminal_width(vars: &foremain_sys::ctx::Vars) -> usize {
    vars.raw("COLUMNS")
        .and_then(|c| c.parse().ok())
        .or_else(|| {
            ratatui::crossterm::terminal::size()
                .ok()
                .map(|(w, _)| usize::from(w))
        })
        .unwrap_or(80)
}

/// `--image` and `--share`: write the receipt as a picture, and open a post.
fn image_and_share(m: &ArgMatches, r: &Receipt, io: &mut crate::repo::Io<'_>) -> Result<(), u8> {
    let size_s = m
        .get_one::<String>("size")
        .map_or("landscape", String::as_str);
    let Some(size) = image::Size::parse(size_s) else {
        crate::say!(
            io.err,
            "foremain audit: --size {size_s}: give landscape or portrait"
        );
        return Err(2);
    };
    let character = m
        .get_one::<String>("character")
        .map_or("sunny", String::as_str);
    // An old name, kept as an alias for one release, draws the renamed character.
    let character = image::OLD_NAMES
        .iter()
        .find(|(old, _)| *old == character)
        .map_or(character, |(_, new)| *new);
    if let Some(file) = m.get_one::<String>("image") {
        let svg = image::svg(r, size, character);
        let bytes = if Path::new(file)
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("svg"))
        {
            Ok(svg.into_bytes())
        } else {
            image::png(&svg)
        };
        match bytes.and_then(|b| std::fs::write(file, b).map_err(|e| e.to_string())) {
            Ok(()) => crate::say!(io.err, "  Image written: {file}"),
            Err(e) => {
                crate::say!(
                    io.err,
                    "foremain audit: could not write the image to {file}: {e}"
                );
                return Err(1);
            }
        }
    }
    if m.get_flag("share")
        && let Err(e) = share::share(r, size, character, io.err)
    {
        crate::say!(io.err, "foremain audit: --share: {e}");
        return Err(1);
    }
    Ok(())
}

/// Run `foremain audit`.
pub fn run(m: &ArgMatches, ctx: &crate::repo::Ctx, io: &mut crate::repo::Io<'_>) -> u8 {
    if m.get_flag("explain") {
        let _ = write!(io.out, "{}", explain());
        return 0;
    }
    let now = match m.get_one::<String>("now") {
        Some(s) => {
            let Some(t) = foremain_core::time::Timestamp::parse(s) else {
                crate::say!(io.err, "foremain audit: --now {s} is not an RFC 3339 time");
                return 2;
            };
            t.unix
        }
        None => ctx.now.unix,
    };
    let since_s = m.get_one::<String>("since").map_or("7d", String::as_str);
    let Some(since) = parse_since(since_s, now) else {
        crate::say!(
            io.err,
            "foremain audit: --since {since_s}: give a number of days (7d, 30d) up to 366, or a past date (2026-11-01)"
        );
        return 2;
    };
    let Some(homes) = m
        .get_one::<String>("home")
        .map(|h| Homes::at(Path::new(h)))
        .or_else(|| Homes::from_vars(&ctx.vars))
    else {
        crate::say!(io.err, "foremain audit: HOME is not set");
        return 2;
    };
    // `--home` stands in for HOME, as it does for the stores.
    let mut vars = ctx.vars.clone();
    if let Some(h) = m.get_one::<String>("home") {
        vars.set("HOME", h);
    }
    let state_home = vars
        .paths()
        .base(foremain_sys::paths::Base::State)
        .map(Path::to_path_buf);
    let offset = m
        .get_one::<String>("tz-offset")
        .and_then(|s| s.parse().ok())
        .unwrap_or_else(local_offset);
    let progress = !m.get_flag("json") && std::io::stderr().is_terminal();
    let o = Opts {
        homes,
        now,
        since,
        offset,
        progress,
        state_home: state_home.clone().ok(),
    };
    let r = audit(&o);
    if m.get_flag("json") {
        crate::output::write_json(io.out, &r);
    } else {
        let tty = std::io::stdout().is_terminal();
        let color = tty && ctx.vars.get("NO_COLOR").is_none();
        let width = m
            .get_one::<String>("width")
            .and_then(|w| w.parse().ok())
            .unwrap_or_else(|| terminal_width(&ctx.vars));
        let _ = write!(io.out, "{}", render::terminal(&r, width, Style::new(color)));
    }
    if let Err(code) = image_and_share(m, &r, io) {
        return code;
    }
    if !m.get_flag("no-save")
        && let Err(e) = state_home
            .map_err(|e| e.to_string())
            .and_then(|s| save_history(&s.join(HISTORY), &r, now).map_err(|e| e.to_string()))
    {
        crate::say!(
            io.err,
            "foremain audit: could not save the history line: {e}"
        );
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn since_forms() {
        let now = foremain_core::time::Timestamp::parse("2026-12-04T12:00:00Z")
            .unwrap()
            .unix;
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
