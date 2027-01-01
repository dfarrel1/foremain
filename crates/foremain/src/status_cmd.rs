//! `foremain status`, and the keeper pass that posts it to the bus only
//! when it changes (design 25.5). Coordinators read the post, or run the
//! command once; no session runs status turns on a timer.

use std::collections::{BTreeMap, BTreeSet};
use std::io::IsTerminal;
use std::path::Path;
use std::time::{Duration, Instant};

use clap::{ArgMatches, Command};
use foremain_core::session_view::{self, Row};
use foremain_core::stalled;
use foremain_core::status_board::{self, PrLine};
use foremain_forge::{Check, CheckState, Op, PrQuery, StateFilter, Support};

use crate::hook::state;
use crate::sessions::ctx::Ctx;

/// How often the keeper computes the status (seconds).
pub const KEEPER_EVERY_SECS: u64 = 180;

/// `foremain status`.
pub fn command() -> Command {
    Command::new("status")
        .about("Job runners' slots, jobs the inchworm check holds, stalled sessions and open pull requests' checks, one line each; the keeper posts it to the bus when a line changes")
        .args_conflicts_with_subcommands(true)
        .arg(
            crate::output::json_flag()
                .help("The lines and the pull requests as JSON"),
        )
        .subcommand(crate::status_efforts::command())
}

/// Where a pull request's checks stand, from the checks on its head.
pub fn checks_word(checks: &[Check]) -> &'static str {
    let required: Vec<&Check> = checks.iter().filter(|c| c.required).collect();
    let set: Vec<&Check> = if required.is_empty() {
        checks.iter().collect()
    } else {
        required
    };
    if set.is_empty() {
        "no checks"
    } else if set
        .iter()
        .any(|c| matches!(c.state, CheckState::Failure | CheckState::Error))
    {
        "fail"
    } else if set
        .iter()
        .any(|c| matches!(c.state, CheckState::Pending | CheckState::Missing))
    {
        "pending"
    } else {
        "pass"
    }
}

/// Every row `top` would show: this computer's and those of
/// `sessions.machines`, with waits on jobs settled.
pub(crate) fn rows(ctx: &Ctx) -> Vec<Row> {
    rows_of(ctx, &ctx.config.machines)
}

/// [`rows`] without asking any computer over SSH: this computer's and the
/// published ones.
pub(crate) fn rows_at_hand(ctx: &Ctx) -> Vec<Row> {
    rows_of(ctx, &[])
}

fn rows_of(ctx: &Ctx, machines: &[String]) -> Vec<Row> {
    let mut rows = crate::sessions::top::local_rows(ctx, None);
    let config = &ctx.config;
    let now = ctx.now;
    let remote: Vec<Vec<Row>> = std::thread::scope(|sc| {
        let hs: Vec<_> = machines
            .iter()
            .map(|h| {
                sc.spawn(move || {
                    let mut good = None;
                    crate::sessions::remote::rows_of(config, h, &mut good)
                        .and_then(|t| crate::sessions::top::read_remote(h, &t, now))
                        .map_or_else(|_| Vec::new(), |d| d.rows)
                })
            })
            .collect();
        hs.into_iter().filter_map(|h| h.join().ok()).collect()
    });
    rows.extend(remote.into_iter().flatten());
    // Computers not read over SSH, from their published summaries.
    if let Some(bus) = config.bus.as_deref() {
        crate::sessions::recover::add_published(
            &mut rows,
            crate::sessions::recover::published_rows(ctx, bus),
        );
    }
    session_view::settle(&mut rows, ctx.now);
    rows
}

/// The open pull requests of each repository a session that is not done
/// works in (its `repo`, else the repository around its `cwd`), with their
/// checks. A repository whose forge cannot be asked gives one line saying
/// why; one with no remote, or a forge with no pull requests, gives none.
fn prs(rows: &[Row], vars: &foremain_sys::ctx::Vars) -> Vec<PrLine> {
    let mut seen = BTreeSet::new();
    let repos: Vec<crate::tools::common::Repo> = rows
        .iter()
        .filter(|r| !session_view::is_job(r) && !session_view::is_relay(r))
        .filter(|r| session_view::group_of(r) != session_view::Group::Done)
        .filter_map(|r| r.repo.as_deref().or(Some(r.cwd.as_str())))
        .filter(|p| Path::new(p).is_dir())
        .filter_map(|p| crate::tools::common::Repo::discover(Path::new(p)).ok())
        .filter(|r| seen.insert(r.main.clone()))
        .collect();
    let mut out = Vec::new();
    for repo in repos {
        let Some(remote) = repo.remotes().into_iter().next() else {
            continue;
        };
        let d = match crate::forge_cmd::detect_for(&repo.main, &remote, &repo.config, vars) {
            Ok(d) => d,
            Err(e) => {
                out.push(PrLine {
                    repo: repo.main.display().to_string(),
                    number: 0,
                    title: String::new(),
                    checks: format!("forge unread ({})", format!("{:?}", e.kind).to_lowercase()),
                });
                continue;
            }
        };
        if d.forge.support(Op::PrList) != Support::Full {
            continue;
        }
        let name = d.forge.target();
        let protected = d.forge.support(Op::ProtectionGet) == Support::Full;
        match d.forge.pr_list(&PrQuery::new(StateFilter::Open).limit(50)) {
            Ok(list) => {
                // One question per pull request, asked side by side: each
                // worker opens its own client, as a client is not shared
                // between threads.
                let words = side_by_side(
                    &list,
                    CHECKS_AT_ONCE,
                    || crate::forge_cmd::detect_for(&repo.main, &remote, &repo.config, vars).ok(),
                    |forge, p| {
                        let Some(f) = forge else {
                            return "checks unread (forge not detected)".to_owned();
                        };
                        match p.head_sha.as_deref() {
                            None => "no head commit".to_owned(),
                            Some(sha) => match f
                                .forge
                                .checks_list(sha, protected.then_some(p.base.as_str()))
                            {
                                Ok(c) => checks_word(&c).to_owned(),
                                Err(e) => format!(
                                    "checks unread ({})",
                                    format!("{:?}", e.kind).to_lowercase()
                                ),
                            },
                        }
                    },
                );
                for (p, checks) in list.into_iter().zip(words) {
                    out.push(PrLine {
                        repo: name.clone(),
                        number: p.number,
                        title: p.title,
                        checks,
                    });
                }
            }
            Err(e) => out.push(PrLine {
                repo: name,
                number: 0,
                title: String::new(),
                checks: format!(
                    "pull requests unread ({})",
                    format!("{:?}", e.kind).to_lowercase()
                ),
            }),
        }
    }
    out
}

/// How many pull requests' checks are asked for at once. Asked one after
/// another, 23 pull requests took 40 seconds on a real repository.
const CHECKS_AT_ONCE: usize = 8;

/// `f` over `items` on up to `width` threads, the answers in the items'
/// order. Each thread calls `make` once for its own state (a forge client)
/// and hands it to `f` for every item it takes.
fn side_by_side<T, W, R>(
    items: &[T],
    width: usize,
    make: impl Fn() -> W + Sync,
    f: impl Fn(&W, &T) -> R + Sync,
) -> Vec<R>
where
    T: Sync,
    R: Send,
{
    if items.is_empty() {
        return Vec::new();
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let mut done: Vec<(usize, R)> = std::thread::scope(|sc| {
        let workers: Vec<_> = (0..width.clamp(1, items.len()))
            .map(|_| {
                sc.spawn(|| {
                    let w = make();
                    let mut mine = Vec::new();
                    loop {
                        let i = next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        let Some(item) = items.get(i) else { break };
                        mine.push((i, f(&w, item)));
                    }
                    mine
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|h| h.join().unwrap_or_else(|e| std::panic::resume_unwind(e)))
            .collect()
    });
    done.sort_by_key(|(i, _)| *i);
    done.into_iter().map(|(_, r)| r).collect()
}

/// Run `foremain status`.
pub fn run(m: &ArgMatches, sys: &crate::repo::Ctx, io: &mut crate::repo::Io<'_>) -> u8 {
    let ctx = match Ctx::from_repo(sys) {
        Ok(c) => c,
        Err(e) => {
            crate::say!(io.err, "foremain status: {e}");
            return if sys.user_config().broken().is_some() {
                1
            } else {
                2
            };
        }
    };
    if let Some(("efforts", em)) = m.subcommand() {
        return crate::status_efforts::run(em, &ctx, io);
    }
    let rows = rows(&ctx);
    let prs = prs(&rows, ctx.env.vars());
    let lines = status_board::lines(&rows, &prs);
    if m.get_flag("json") {
        let doc = crate::output::stamped(
            foremain_core::schema::Output::Status,
            &serde_json::json!({ "lines": lines, "prs": prs }),
        );
        crate::say!(io.out, "{doc}");
    } else {
        // Stalled bus requests, read from the bus the keeper posts to.
        let mut requests = Vec::new();
        if let Some(bus) = ctx.config.bus.as_deref() {
            let msgs = messages(&ctx, bus).unwrap_or_default();
            requests = stalled::stalls(&rows, &msgs, ctx.now)
                .into_iter()
                .filter(|s| s.key.starts_with("request:"))
                .map(|s| s.what)
                .collect();
        }
        let terminal = std::io::stdout().is_terminal();
        // At a terminal, the effort board comes first when it is configured;
        // piped output keeps the lines alone, which scripts compare.
        if terminal && let Some(cfg) = crate::status_efforts::configured(&ctx) {
            match crate::status_efforts::read(&ctx, &cfg) {
                Ok(b) => {
                    for l in crate::status_efforts::text(&b, ctx.now) {
                        crate::say!(io.out, "{l}");
                    }
                }
                Err(e) => crate::say!(io.err, "foremain status: efforts: {e}"),
            }
            crate::say!(io.out, "");
        }
        for l in text(&lines, &requests, terminal) {
            crate::say!(io.out, "{l}");
        }
    }
    0
}

/// What `foremain status` prints without `--json`: the lines, then each
/// stalled bus request. With nothing to show, a person at a terminal is
/// told what was checked; piped output stays empty, so a script reading it
/// sees no lines.
fn text(lines: &[String], stalled_requests: &[String], terminal: bool) -> Vec<String> {
    let mut out: Vec<String> = lines.to_vec();
    out.extend(stalled_requests.iter().map(|w| format!("stalled {w}")));
    if out.is_empty() && terminal {
        out.push(NOTHING_TO_REPORT.to_owned());
    }
    out
}

/// The line a terminal shows when no status line applies.
const NOTHING_TO_REPORT: &str = "nothing to report: no job runners, jobs held by the inchworm check, stalled sessions, stalled bus requests or open pull requests";

/// The bus messages of `bus` the watch would show (the recent part of each
/// namespace), with answers linked.
pub(crate) fn messages(ctx: &Ctx, bus: &str) -> Result<Vec<foremain_core::bus_view::Msg>, String> {
    let mut r =
        crate::bus_watch::Reader::new(&ctx.env, &[bus.to_owned()]).map_err(|e| format!("{e:#}"))?;
    r.poll();
    Ok(r.messages())
}

/// Post `msg` to `bus` with `topic`, addressed to `to` when given.
pub(crate) fn post(
    ctx: &Ctx,
    bus: &str,
    topic: &str,
    to: Option<&str>,
    msg: String,
) -> Result<(), String> {
    let opened =
        foremain_bus::ops::open(&ctx.env, &ctx.home, Some(bus)).map_err(|e| e.to_string())?;
    let o = foremain_bus::ops::PostOpts {
        level: "info".into(),
        topic: topic.into(),
        to: to.map_or_else(Vec::new, |t| vec![t.to_owned()]),
        msg,
        force: true,
        ..Default::default()
    };
    foremain_bus::ops::post(&opened.bus, &opened.identity, &o).map_err(|e| e.to_string())?;
    Ok(())
}

/// Post the status when a line differs from the last post.
fn status_pass(ctx: &Ctx, bus: &str, rows: &[Row]) -> Result<Option<usize>, String> {
    let lines = status_board::lines(rows, &prs(rows, ctx.env.vars()));
    let path = ctx.keeper_dir().join("status.last");
    let before: Vec<String> = std::fs::read_to_string(&path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    let Some(msg) = status_board::change(&before, &lines) else {
        return Ok(None);
    };
    post(ctx, bus, "status", None, msg)?;
    let text = serde_json::to_vec(&lines).map_err(|e| e.to_string())?;
    state::write_private(&path, &text).map_err(|e| e.to_string())?;
    Ok(Some(lines.len()))
}

/// Send each stalled wait's resolver its notice: once, and once more after
/// [`stalled::REPEAT_SECS`] (design 25.5). Returns how many were sent.
fn stalled_pass(ctx: &Ctx, bus: &str, rows: &[Row]) -> Result<usize, String> {
    let msgs = messages(ctx, bus)?;
    let mut all = stalled::stalls(rows, &msgs, ctx.now);
    // Sessions and jobs that stand still are told of as waits (54.4), as
    // long as somebody does tell of them. A held job is one only when the
    // waits read its queue.
    if let Some(r) = crate::waits_cmd::told(ctx) {
        all.retain(|s| {
            let unread = |job| !r.open.contains_key(&format!("room:{job}"));
            s.key.starts_with("request:") || s.key.strip_prefix("held:").is_some_and(unread)
        });
    }
    let path = ctx.keeper_dir().join("stalled-notified.json");
    let sent: BTreeMap<String, stalled::Sent> = std::fs::read_to_string(&path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    let mut posted = Vec::new();
    for (s, last) in stalled::due(&all, &sent, ctx.now) {
        post(
            ctx,
            bus,
            "stalled",
            s.to.as_deref(),
            stalled::notice(s, last),
        )?;
        posted.push(s.key.as_str());
    }
    let now_sent = stalled::record(&sent, &all, &posted, ctx.now);
    if now_sent != sent {
        let text = serde_json::to_vec(&now_sent).map_err(|e| e.to_string())?;
        state::write_private(&path, &text).map_err(|e| e.to_string())?;
    }
    Ok(posted.len())
}

/// The keeper's pass, every [`KEEPER_EVERY_SECS`] when a bus is configured:
/// post the status when a line changed (topic `status`), and send stalled
/// waits' notices (topic `stalled`). Returns a line for the keeper's log
/// when it posted or failed.
pub fn keeper_pass(ctx: &Ctx, last: &mut Option<Instant>) -> Option<String> {
    let bus = ctx.config.bus.clone()?;
    if last.is_some_and(|t| t.elapsed() < Duration::from_secs(KEEPER_EVERY_SECS)) {
        return None;
    }
    *last = Some(Instant::now());
    let rows = rows(ctx);
    let mut said = Vec::new();
    match status_pass(ctx, &bus, &rows) {
        Ok(Some(n)) => said.push(format!("status: posted a change ({n} lines)")),
        Ok(None) => {}
        Err(e) => said.push(format!("status: {e}")),
    }
    match stalled_pass(ctx, &bus, &rows) {
        Ok(0) => {}
        Ok(n) => said.push(format!(
            "stalled: sent {n} notice{}",
            if n == 1 { "" } else { "s" }
        )),
        Err(e) => said.push(format!("stalled: {e}")),
    }
    (!said.is_empty()).then(|| said.join("; "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use foremain_forge::Source;

    fn check(state: CheckState, required: bool) -> Check {
        Check {
            name: "c".into(),
            state,
            required,
            source: Source::Forge,
        }
    }

    #[test]
    fn checks_are_asked_side_by_side_and_keep_their_order() {
        let items: Vec<u64> = (0..8).collect();
        let started = Instant::now();
        let made = std::sync::atomic::AtomicUsize::new(0);
        let out = side_by_side(
            &items,
            4,
            || made.fetch_add(1, std::sync::atomic::Ordering::SeqCst),
            |_, n| {
                std::thread::sleep(Duration::from_millis(200));
                n * 10
            },
        );
        assert_eq!(out, (0..8).map(|n| n * 10).collect::<Vec<_>>());
        // Eight answers of 200 ms each, four at a time: about 400 ms, not 1600.
        assert!(
            started.elapsed() < Duration::from_millis(1000),
            "{:?}",
            started.elapsed()
        );
        // Each worker makes its own client once, never one per item.
        assert!(made.load(std::sync::atomic::Ordering::SeqCst) <= 4);
    }

    #[test]
    fn side_by_side_of_nothing_makes_no_worker() {
        let out: Vec<u8> = side_by_side(
            &[] as &[u8],
            8,
            || panic!("no worker needed"),
            |(): &(), n| *n,
        );
        assert_eq!(out, Vec::<u8>::new());
    }

    #[test]
    fn nothing_to_report_only_on_a_terminal() {
        assert_eq!(text(&[], &[], true), vec![NOTHING_TO_REPORT.to_owned()]);
        assert_eq!(text(&[], &[], false), Vec::<String>::new());
        let lines = vec!["runner m1: 2/4 slots".to_owned()];
        assert_eq!(text(&lines, &[], true), lines);
        assert_eq!(
            text(&[], &["request r1 from a (5 min)".to_owned()], true),
            vec!["stalled request r1 from a (5 min)".to_owned()]
        );
    }

    #[test]
    fn checks_read_as_one_word_from_the_required_ones_when_any() {
        assert_eq!(checks_word(&[]), "no checks");
        assert_eq!(checks_word(&[check(CheckState::Success, false)]), "pass");
        assert_eq!(
            checks_word(&[
                check(CheckState::Success, true),
                check(CheckState::Failure, false)
            ]),
            "pass"
        );
        assert_eq!(
            checks_word(&[
                check(CheckState::Success, true),
                check(CheckState::Missing, true)
            ]),
            "pending"
        );
        assert_eq!(
            checks_word(&[
                check(CheckState::Pending, false),
                check(CheckState::Error, false)
            ]),
            "fail"
        );
    }
}
