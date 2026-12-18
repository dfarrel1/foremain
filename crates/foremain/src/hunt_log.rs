//! The hunt log, the trend and the cause proposals (design 49.5, 49.6).
//!
//! Every dry run logs each finding the first time it sees it, to
//! `${XDG_STATE_HOME}/foremain/hunt/log.jsonl` and, with `fleet.repo`, to
//! `registers/hunts/<machine>.jsonl` of the fleet store, so `hunt log` and
//! `hunt trend` cover the whole fleet. A cause that recurs becomes one ask
//! in the needs-you queue, raised by one machine, once a week.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use clap::{Arg, ArgMatches, Command};
use foremain_core::ask::AskStatus;
use foremain_core::fleet::FleetConfig;
use foremain_core::hunt::{self, Finding, HuntConfig, LogLine, Recurring, Week};
use foremain_core::time::{Timestamp, utc_seconds};
use serde::{Deserialize, Serialize};

use crate::fleet_cmd::Store;
use crate::repo::{Ctx, Io};
use crate::say;
use crate::sessions::ctx::Ctx as SCtx;

/// The log is kept near this size: past it the older half is dropped.
const LOG_CAP: u64 = 8 << 20;
/// A cause is proposed again after this long while it still recurs.
const PROPOSE_EVERY: i64 = 7 * 86_400;
/// The answer that acts on a proposal.
pub const REPLACE: &str = "replace it with a script, job or check";
/// The answer that leaves things as they are.
const LEAVE: &str = "leave it";
/// Findings named in a proposal's ask.
const ASK_FINDINGS: usize = 10;

fn hunt_dir(state: &Path) -> PathBuf {
    state.join("hunt")
}

/// This machine's own log.
pub fn log_path(state: &Path) -> PathBuf {
    hunt_dir(state).join("log.jsonl")
}

fn seen_path(state: &Path) -> PathBuf {
    hunt_dir(state).join("seen.json")
}

fn proposals_path(state: &Path) -> PathBuf {
    hunt_dir(state).join("proposals.json")
}

/// The fleet register folder, when the store's clone exists.
fn register_dir(store: &Store) -> Option<PathBuf> {
    store
        .dir
        .join(".git")
        .exists()
        .then(|| store.dir.join("registers").join("hunts"))
}

/// The fleet store, when `fleet.repo` is set; a config that does not
/// parse is named in `unread`.
pub fn store_of(sctx: &SCtx, unread: &mut Vec<String>) -> Option<Store> {
    let r = sctx
        .user_config()
        .or_default()
        .parse_section::<FleetConfig>("fleet")
        .and_then(|f| Store::from_config(&f.unwrap_or_default(), sctx.env.vars(), &sctx.machine));
    match r {
        Ok(s) => s,
        Err(e) => {
            unread.push(format!("the fleet store: {e}"));
            None
        }
    }
}

// ------------------------------------------------------------ writing

/// One proposal raised by this machine: `hunt/proposals.json`, by cause.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Raised {
    /// The ask's id.
    pub ask: String,
    /// When it was raised (Unix seconds).
    pub at: i64,
    /// The answer, once one was given (or the reason it was dismissed).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
    /// When it was answered or dismissed (Unix seconds).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered_at: Option<i64>,
}

/// Where a proposal stands (49.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Standing {
    /// Its ask waits for an answer.
    Open,
    /// It was acted on and its cause still recurs since.
    ActedOn,
    /// It was acted on and its cause has not been seen since.
    Resolved,
    /// It was left as it is, or dismissed.
    Left,
}

impl Standing {
    fn word(self) -> &'static str {
        match self {
            Standing::Open => "open",
            Standing::ActedOn => "acted on",
            Standing::Resolved => "resolved",
            Standing::Left => "left",
        }
    }
}

/// A proposal as `hunt` and `hunt trend` show it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Proposal {
    /// The cause.
    pub cause: String,
    /// Its ask.
    pub ask: String,
    /// When it was raised (Unix seconds).
    pub raised: i64,
    /// Where it stands.
    pub standing: Standing,
}

/// What logging one dry run did.
#[derive(Debug, Default)]
pub struct Recorded {
    /// Findings logged for the first time.
    pub logged: usize,
    /// Asks raised this pass, by cause.
    pub raised: Vec<String>,
    /// What could not be read or written.
    pub problems: Vec<String>,
}

/// Log a dry run's findings (49.6), then raise a proposal for each cause
/// that recurs and that this machine raises (49.5).
pub fn record(sctx: &SCtx, cfg: &HuntConfig, found: &[Finding]) -> Recorded {
    let mut out = Recorded::default();
    let dir = hunt_dir(&sctx.state);
    if let Err(e) = foremain_sys::fsx::ensure_private_dir(&dir) {
        out.problems.push(format!("{}: {e}", dir.display()));
        return out;
    }
    let seen_file = seen_path(&sctx.state);
    let mut seen: BTreeMap<String, i64> = std::fs::read_to_string(&seen_file)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    let new = hunt::to_log(found, &mut seen, sctx.now);
    let store = store_of(sctx, &mut out.problems);
    let mut targets = vec![log_path(&sctx.state)];
    if let Some(d) = store.as_ref().and_then(register_dir) {
        targets.push(d.join(format!("{}.jsonl", sctx.machine)));
    }
    for l in &new {
        let Ok(text) = serde_json::to_string(l) else {
            continue;
        };
        for t in &targets {
            if let Err(e) = foremain_sys::fsx::append_line(t, &text, LOG_CAP) {
                out.problems.push(format!("{}: {e}", t.display()));
            }
        }
    }
    out.logged = new.len();
    let written = serde_json::to_vec(&seen).map_err(|e| e.to_string()).and_then(|b| {
        crate::hook::state::write_private(&seen_file, &b)
            .map_err(|e| format!("{}: {e}", seen_file.display()))
    });
    if let Err(e) = written {
        out.problems.push(e);
    }
    let (lines, unread) = read_lines(sctx, store.as_ref());
    out.problems.extend(unread);
    let mut raised = refresh(sctx);
    for r in hunt::recurring(&lines, cfg.recur_count, cfg.recur_days, sctx.now) {
        if hunt::proposer(&r) != Some(sctx.machine.as_str())
            || raised
                .get(&r.cause)
                .is_some_and(|p| sctx.now - p.at < PROPOSE_EVERY)
        {
            continue;
        }
        match raise(sctx, cfg, &r) {
            Ok(id) => {
                raised.insert(
                    r.cause.clone(),
                    Raised {
                        ask: id,
                        at: sctx.now,
                        answer: None,
                        answered_at: None,
                    },
                );
                out.raised.push(r.cause);
            }
            Err(e) => out.problems.push(format!("the ask for {}: {e}", r.cause)),
        }
    }
    if let Err(e) = save_raised(&sctx.state, &raised) {
        out.problems.push(e);
    }
    out
}

/// Raise the ask for a recurring cause; returns its id.
fn raise(sctx: &SCtx, cfg: &HuntConfig, r: &Recurring) -> Result<String, String> {
    let slug: String = r
        .cause
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect::<String>()
        .split('-')
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let first = &r.findings[0].finding;
    let machines: BTreeSet<&str> = r.findings.iter().map(|l| l.finding.machine.as_str()).collect();
    let mut why = vec![format!(
        "{} findings of {} from {} in {} days, on {}:",
        r.findings.len(),
        first.kind.name(),
        first.source,
        cfg.recur_days,
        machines.into_iter().collect::<Vec<_>>().join(", ")
    )];
    for l in r.findings.iter().rev().take(ASK_FINDINGS) {
        why.push(format!(
            "- {}  {}  {}: {}",
            utc_seconds(l.at),
            l.finding.machine,
            l.finding.subject,
            l.finding.evidence.first().map_or("", String::as_str)
        ));
    }
    why.push(format!(
        "What starts {} could be a script, a scheduled job or a check that ends what it starts (design 49.5).",
        first.source
    ));
    let ask = foremain_core::ask::Raise {
        harness: "foremain".into(),
        session_id: format!("hunt-{slug}"),
        session: "zombie hunter".into(),
        machine: sctx.machine.clone(),
        repo: None,
        title: format!("Replace what keeps causing {}?", r.cause),
        why: why.join("\n"),
        options: vec![format!("*{REPLACE}"), LEAVE.into()],
        if_silent: "nothing changes; it is proposed again in a week while it recurs".into(),
        attribution: foremain_core::team::Attribution::default(),
        route: "self".into(),
    };
    crate::sessions::asks::raise(&sctx.asks(), &ask, sctx.now * 1000).map(|a| a.id)
}

fn load_raised(state: &Path) -> BTreeMap<String, Raised> {
    std::fs::read_to_string(proposals_path(state))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn save_raised(state: &Path, raised: &BTreeMap<String, Raised>) -> Result<(), String> {
    let path = proposals_path(state);
    let mut text = serde_json::to_vec_pretty(raised).map_err(|e| e.to_string())?;
    text.push(b'\n');
    crate::hook::state::write_private(&path, &text).map_err(|e| format!("{}: {e}", path.display()))
}

/// The proposals this machine raised, with any answer given since copied
/// from its ask, so it outlives the ask's file.
fn refresh(sctx: &SCtx) -> BTreeMap<String, Raised> {
    let mut raised = load_raised(&sctx.state);
    let mut skipped = Vec::new();
    let asks: BTreeMap<String, foremain_core::ask::Ask> =
        crate::sessions::asks::load_dir(&sctx.asks(), &mut skipped)
            .into_iter()
            .map(|l| (l.ask.id.clone(), l.ask))
            .collect();
    for p in raised.values_mut() {
        let Some(a) = asks.get(&p.ask) else { continue };
        if p.answer.is_none() && matches!(a.status, AskStatus::Answered | AskStatus::Dismissed) {
            p.answer = Some(a.answer.clone().unwrap_or_default());
            p.answered_at = a
                .answered_at
                .as_deref()
                .and_then(Timestamp::parse)
                .map(|t| t.unix);
        }
    }
    raised
}

/// Where each proposal stands, newest first.
pub fn proposals(raised: &BTreeMap<String, Raised>, lines: &[LogLine]) -> Vec<Proposal> {
    let mut out: Vec<Proposal> = raised
        .iter()
        .map(|(cause, p)| {
            let standing = match (&p.answer, p.answered_at) {
                (None, _) => Standing::Open,
                (Some(a), Some(at)) if a == REPLACE => {
                    if lines.iter().any(|l| &l.cause == cause && l.at > at) {
                        Standing::ActedOn
                    } else {
                        Standing::Resolved
                    }
                }
                _ => Standing::Left,
            };
            Proposal {
                cause: cause.clone(),
                ask: p.ask.clone(),
                raised: p.at,
                standing,
            }
        })
        .collect();
    out.sort_by(|a, b| b.raised.cmp(&a.raised).then_with(|| a.cause.cmp(&b.cause)));
    out
}

// ------------------------------------------------------------ reading

/// Every log line this machine can see: its own log and, with a fleet
/// store, every machine's register; a line in both counts once. Oldest
/// first. A file or line that does not parse is named in the second list.
pub fn read_lines(sctx: &SCtx, store: Option<&Store>) -> (Vec<LogLine>, Vec<String>) {
    let mut files = vec![log_path(&sctx.state)];
    if let Some(d) = store.and_then(register_dir)
        && let Ok(rd) = std::fs::read_dir(&d)
    {
        let mut more: Vec<PathBuf> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "jsonl"))
            .collect();
        more.sort();
        files.extend(more);
    }
    let mut lines = Vec::new();
    let mut unread = Vec::new();
    let mut have = BTreeSet::new();
    for f in files {
        let text = match std::fs::read_to_string(&f) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => {
                unread.push(format!("{}: {e}", f.display()));
                continue;
            }
        };
        let (got, bad) = hunt::parse_log(&text);
        if !bad.is_empty() {
            unread.push(format!(
                "{}: line(s) {} do not parse as hunt-finding.v1",
                f.display(),
                bad.iter().map(ToString::to_string).collect::<Vec<_>>().join(", ")
            ));
        }
        for l in got {
            if have.insert((l.at, l.finding.key())) {
                lines.push(l);
            }
        }
    }
    lines.sort_by(|a, b| a.at.cmp(&b.at).then_with(|| a.finding.key().cmp(&b.finding.key())));
    (lines, unread)
}

/// When each node of every `dag.graphs` program was done; `None` when no
/// program is configured.
fn done_times(sctx: &SCtx, unread: &mut Vec<String>) -> Option<Vec<i64>> {
    let graphs = match crate::dag::load_config(sctx) {
        Ok(c) => c.graphs,
        Err(e) => {
            unread.push(e);
            return None;
        }
    };
    if graphs.is_empty() {
        return None;
    }
    let mut out = Vec::new();
    for g in &graphs {
        let program = match crate::dag::load_graph(Path::new(g)) {
            Ok(l) => l.graph.program,
            Err(e) => {
                unread.push(format!("{g}: {}", e.join("; ")));
                continue;
            }
        };
        let path = crate::dag::state_dir(&sctx.state, &program).join("state.json");
        let state = std::fs::read_to_string(&path)
            .map_err(|e| e.to_string())
            .and_then(|t| {
                serde_json::from_str::<foremain_workgraph::reconcile::State>(&t)
                    .map_err(|e| e.to_string())
            });
        match state {
            Ok(s) => out.extend(s.nodes.values().filter_map(|n| n.done_at)),
            Err(e) => unread.push(format!("{program}: {}: {e}", path.display())),
        }
    }
    Some(out)
}

// ------------------------------------------------------------ commands

/// `foremain hunt log`.
pub fn log_command() -> Command {
    Command::new("log")
        .about("The findings logged, newest first")
        .arg(crate::output::json_flag())
        .arg(
            Arg::new("since")
                .long("since")
                .value_name("TIME")
                .help("Only findings since this time (2026-12-01, 2026-12-01T09:00:00Z) or this long ago (2h, 7d)"),
        )
}

/// `foremain hunt trend`.
pub fn trend_command() -> Command {
    Command::new("trend")
        .about("Findings per week, overall and by cause, beside done work, and the proposals")
        .arg(crate::output::json_flag())
        .arg(
            Arg::new("weeks")
                .long("weeks")
                .value_name("N")
                .value_parser(clap::value_parser!(u32).range(1..=104))
                .default_value("8")
                .help("How many weeks, up to this one"),
        )
}

/// The time `--since` names: a time, or a duration back from `now`.
fn since_of(s: &str, now: i64) -> Result<i64, String> {
    if let Some(t) = Timestamp::parse(s.trim()) {
        return Ok(t.unix);
    }
    let t = s.trim();
    let back = match t.strip_suffix('d') {
        Some(d) => d.parse::<i64>().ok().filter(|n| *n > 0).map(|n| n * 86_400),
        None => foremain_core::track_rules::parse_duration(t).filter(|n| *n > 0),
    };
    back.map(|b| now - b).ok_or_else(|| {
        format!("--since {s:?} is not a time (2026-12-01T09:00:00Z) or a duration (2h, 7d)")
    })
}

/// Run `foremain hunt log`.
pub fn log(m: &ArgMatches, ctx: &Ctx, io: &mut Io<'_>) -> Result<(), String> {
    let sctx = SCtx::from_repo(ctx)?;
    let since = m
        .get_one::<String>("since")
        .map(|s| since_of(s, sctx.now))
        .transpose()?;
    let mut unread = Vec::new();
    let store = store_of(&sctx, &mut unread);
    let (mut lines, more) = read_lines(&sctx, store.as_ref());
    unread.extend(more);
    lines.retain(|l| since.is_none_or(|s| l.at >= s));
    lines.reverse();
    if m.get_flag("json") {
        crate::output::write_json(
            io.out,
            &crate::output::stamped(
                foremain_core::schema::Output::HuntLog,
                &serde_json::json!({ "lines": lines, "not_read": unread }),
            ),
        );
        return Ok(());
    }
    for l in log_lines(&lines, &unread) {
        say!(io.out, "{l}");
    }
    Ok(())
}

/// The text of `hunt log`.
fn log_lines(lines: &[LogLine], unread: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    if lines.is_empty() {
        out.push("no findings logged".to_owned());
    }
    for l in lines {
        out.push(format!(
            "{}  {}  {}  {}  ({}){}",
            utc_seconds(l.at),
            l.finding.machine,
            l.finding.kind.name(),
            l.finding.subject,
            l.finding.source,
            if l.dry_run { "" } else { "  cleaned" }
        ));
    }
    not_read(&mut out, unread);
    out
}

fn not_read(out: &mut Vec<String>, unread: &[String]) {
    if !unread.is_empty() {
        out.push(String::new());
        out.push("not read:".to_owned());
        out.extend(unread.iter().map(|u| format!("  - {u}")));
    }
}

/// Run `foremain hunt trend`.
pub fn trend(m: &ArgMatches, ctx: &Ctx, io: &mut Io<'_>) -> Result<(), String> {
    let sctx = SCtx::from_repo(ctx)?;
    let weeks = m.get_one::<u32>("weeks").copied().unwrap_or(8);
    let mut unread = Vec::new();
    let store = store_of(&sctx, &mut unread);
    let (lines, more) = read_lines(&sctx, store.as_ref());
    unread.extend(more);
    let done = done_times(&sctx, &mut unread);
    let w = hunt::trend(&lines, done.as_deref(), sctx.now, weeks);
    let props = proposals(&refresh(&sctx), &lines);
    if m.get_flag("json") {
        crate::output::write_json(
            io.out,
            &crate::output::stamped(
                foremain_core::schema::Output::HuntTrend,
                &serde_json::json!({ "weeks": w, "proposals": props, "not_read": unread }),
            ),
        );
        return Ok(());
    }
    for l in trend_lines(&w, &props, &unread) {
        say!(io.out, "{l}");
    }
    Ok(())
}

/// The text of `hunt trend`: a table of weeks, a line per cause, and the
/// proposals.
fn trend_lines(weeks: &[Week], props: &[Proposal], unread: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let done = weeks.iter().any(|w| w.done_nodes.is_some());
    out.push(if done {
        "week of     findings  done nodes".to_owned()
    } else {
        "week of     findings".to_owned()
    });
    for w in weeks {
        let day = &utc_seconds(w.start)[..10];
        out.push(match w.done_nodes {
            Some(n) if done => format!("{day}  {:>8}  {n:>10}", w.findings),
            _ => format!("{day}  {:>8}", w.findings),
        });
    }
    let causes: BTreeSet<&str> = weeks
        .iter()
        .flat_map(|w| w.by_cause.keys().map(String::as_str))
        .collect();
    if !causes.is_empty() {
        out.push(String::new());
        out.push("by cause, one count per week, oldest first:".to_owned());
        let width = causes.iter().map(|c| c.chars().count()).max().unwrap_or(0);
        for c in causes {
            let counts: Vec<String> = weeks
                .iter()
                .map(|w| format!("{:>3}", w.by_cause.get(c).copied().unwrap_or(0)))
                .collect();
            out.push(format!("  {c:<width$} {}", counts.join("")));
        }
    }
    let shown: Vec<&Proposal> = props
        .iter()
        .filter(|p| matches!(p.standing, Standing::Open | Standing::Resolved))
        .collect();
    if !shown.is_empty() {
        out.push(String::new());
        out.push("proposals:".to_owned());
        out.extend(shown.iter().map(|p| proposal_line(p)));
    }
    not_read(&mut out, unread);
    out
}

/// One proposal as a line.
pub fn proposal_line(p: &Proposal) -> String {
    format!(
        "  {:<8}  {}  (ask {}, raised {})",
        p.standing.word(),
        p.cause,
        p.ask,
        &utc_seconds(p.raised)[..10]
    )
}

/// The open proposals this machine raised, for `foremain hunt`.
pub fn open_proposals(sctx: &SCtx) -> Vec<Proposal> {
    proposals(&refresh(sctx), &[])
        .into_iter()
        .filter(|p| p.standing == Standing::Open)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use foremain_core::hunt::Kind;

    const NOW: i64 = 1_800_000_000;

    fn line(cause_source: &str, at: i64) -> LogLine {
        let f = Finding {
            kind: Kind::OrphanProcess,
            subject: format!("pid {at}"),
            machine: "m1".into(),
            evidence: vec!["its session ended".into()],
            source: cause_source.into(),
            clean: "stop it".into(),
            reset: None,
        };
        hunt::to_log(&[f], &mut BTreeMap::new(), at).remove(0)
    }

    fn raised(answer: Option<&str>, answered_at: Option<i64>) -> BTreeMap<String, Raised> {
        BTreeMap::from([(
            "orphan-process · review".to_owned(),
            Raised {
                ask: "a1".into(),
                at: NOW - 100,
                answer: answer.map(str::to_owned),
                answered_at,
            },
        )])
    }

    #[test]
    fn a_proposal_acted_on_is_resolved_until_its_cause_is_seen_again() {
        let before = [line("review", NOW - 200)];
        let p = |r, l: &[LogLine]| proposals(&r, l)[0].standing;
        assert_eq!(p(raised(None, None), &before), Standing::Open);
        assert_eq!(p(raised(Some(REPLACE), Some(NOW)), &before), Standing::Resolved);
        let after = [line("review", NOW + 50)];
        assert_eq!(p(raised(Some(REPLACE), Some(NOW)), &after), Standing::ActedOn);
        assert_eq!(p(raised(Some(LEAVE), Some(NOW)), &before), Standing::Left);
    }

    #[test]
    fn since_takes_a_time_or_a_duration() {
        assert_eq!(since_of("2h", NOW), Ok(NOW - 7200));
        assert_eq!(since_of("7d", NOW), Ok(NOW - 7 * 86_400));
        assert_eq!(
            since_of("2026-12-01T09:00:00Z", NOW),
            Ok(foremain_core::time::parse_utc_seconds("2026-12-01T09:00:00Z").unwrap())
        );
        assert!(since_of("soon", NOW).is_err());
    }

    #[test]
    fn the_trend_text_has_a_row_per_week_a_line_per_cause_and_the_open_proposals() {
        let lines = vec![line("review", NOW)];
        let w = hunt::trend(&lines, Some(&[NOW]), NOW, 2);
        let props = proposals(&raised(None, None), &lines);
        let t = trend_lines(&w, &props, &[]);
        assert_eq!(t[0], "week of     findings  done nodes");
        assert_eq!(t.len(), 3 + 3 + 3, "{t:#?}");
        assert!(t[2].ends_with("       1           1"), "{t:#?}");
        assert_eq!(t[5], "  orphan-process · review   0  1");
        assert!(t[8].starts_with("  open      orphan-process · review  (ask a1, raised "));
        let l = log_lines(&lines, &[]);
        assert!(l[0].ends_with("  m1  orphan-process  pid 1800000000  (review)"), "{l:?}");
    }
}
