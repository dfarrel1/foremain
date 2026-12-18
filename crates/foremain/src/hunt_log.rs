//! The hunt log, the trend and the cause proposals (design 49.5, 49.6).
//!
//! Every dry run logs each finding the first time it sees it, records the
//! sessions foremAIn started that it saw this week, and raises one ask in
//! the needs-you queue for a cause that recurs. The files are in
//! `${XDG_STATE_HOME}/foremain/hunt/`; with `fleet.repo` the same lines go
//! to `registers/hunts/` of the fleet store, so `hunt log` and `hunt trend`
//! cover the whole fleet and one machine raises each cause's ask.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use clap::{Arg, ArgMatches, Command};
use foremain_core::ask::AskStatus;
use foremain_core::fleet::FleetConfig;
use foremain_core::hunt::{Finding, HuntConfig};
use foremain_core::hunt_log::{self as rules, LogLine, Recurring, SessionLine, Week};
use foremain_core::time::{Timestamp, utc_seconds};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::fleet_cmd::Store;
use crate::repo::{Ctx, Io};
use crate::say;
use crate::sessions::ctx::Ctx as SCtx;

/// This machine's log is kept near this size: past it the older half is
/// dropped.
const LOG_CAP: u64 = 8 << 20;
/// The same for its copy in the fleet store, which git keeps whole at each
/// commit.
const REGISTER_CAP: u64 = 1 << 20;
/// A cause is proposed again after this long while it still recurs.
const PROPOSE_EVERY: i64 = 7 * 86_400;
/// The answer that acts on a proposal.
pub const REPLACE: &str = "replace it with a script, job or check";
/// The answer that leaves things as they are.
const LEAVE: &str = "leave it";
/// Findings named in a proposal's ask.
const ASK_FINDINGS: usize = 10;

/// One of the hunt's records: its file here, and its folder in the fleet
/// store's `registers/hunts/`, with one file per machine.
#[derive(Debug, Clone, Copy)]
enum Record {
    /// The findings, `hunt-finding.v1`.
    Findings,
    /// The sessions seen each week, `hunt-session.v1`.
    Sessions,
    /// The proposals raised, by cause.
    Proposals,
}

impl Record {
    fn local(self, state: &Path) -> PathBuf {
        state.join("hunt").join(match self {
            Record::Findings => "log.jsonl",
            Record::Sessions => "sessions.jsonl",
            Record::Proposals => "proposals.json",
        })
    }

    /// The register's folder and its files' extension.
    fn register(self, store: &Store) -> (PathBuf, &'static str) {
        let d = store.dir.join("registers").join("hunts");
        match self {
            Record::Findings => (d, "jsonl"),
            Record::Sessions => (d.join("sessions"), "jsonl"),
            Record::Proposals => (d.join("proposals"), "json"),
        }
    }

    /// The files to write: this machine's own and, when the store's clone
    /// exists, its copy there.
    fn targets(self, sctx: &SCtx, store: Option<&Store>) -> Vec<(PathBuf, u64)> {
        let mut out = vec![(self.local(&sctx.state), LOG_CAP)];
        if let Some(s) = store.filter(|s| s.dir.join(".git").exists()) {
            let (d, ext) = self.register(s);
            out.push((d.join(format!("{}.{ext}", sctx.machine)), REGISTER_CAP));
        }
        out
    }

    /// Every file to read: this machine's own and every machine's register.
    fn sources(self, sctx: &SCtx, store: Option<&Store>) -> Vec<PathBuf> {
        let mut out = vec![self.local(&sctx.state)];
        if let Some(s) = store {
            let (d, ext) = self.register(s);
            let mut more: Vec<PathBuf> = std::fs::read_dir(&d)
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|x| x == ext))
                .collect();
            more.sort();
            out.extend(more);
        }
        out
    }
}

fn seen_path(state: &Path) -> PathBuf {
    state.join("hunt").join("seen.json")
}

/// A file's text; `None` when there is none, or when it cannot be read,
/// which `unread` then names.
fn text_of(path: &Path, unread: &mut Vec<String>) -> Option<String> {
    match std::fs::read_to_string(path) {
        Ok(t) => Some(t),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => {
            unread.push(format!("{}: {e}", path.display()));
            None
        }
    }
}

/// A JSON file's value, or its default when there is none; one that does
/// not parse is named in `unread`.
fn json_of<T: DeserializeOwned + Default>(path: &Path, unread: &mut Vec<String>) -> T {
    let Some(t) = text_of(path, unread) else {
        return T::default();
    };
    serde_json::from_str(&t).unwrap_or_else(|e| {
        unread.push(format!("{}: {e}", path.display()));
        T::default()
    })
}

fn write_json<T: Serialize>(path: &Path, v: &T) -> Result<(), String> {
    let mut text = serde_json::to_vec_pretty(v).map_err(|e| e.to_string())?;
    text.push(b'\n');
    crate::hook::state::write_private(path, &text).map_err(|e| format!("{}: {e}", path.display()))
}

/// Append lines to each target; what failed, by file.
fn append<T: Serialize>(targets: &[(PathBuf, u64)], lines: &[T], problems: &mut Vec<String>) {
    for (path, cap) in targets {
        for l in lines {
            let done = serde_json::to_string(l)
                .map_err(|e| e.to_string())
                .and_then(|t| {
                    foremain_sys::fsx::append_line(path, &t, *cap).map_err(|e| e.to_string())
                });
            if let Err(e) = done {
                problems.push(format!("{}: {e}", path.display()));
                break;
            }
        }
    }
}

/// The fleet store, when `fleet.repo` is set; a config that does not
/// parse is named in `unread`.
fn store_of(sctx: &SCtx, unread: &mut Vec<String>) -> Option<Store> {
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

/// The proposals one machine raised, by cause: `hunt/proposals.json`.
type Proposed = BTreeMap<String, Raised>;

/// One proposal raised.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Raised {
    /// The ask's id.
    ask: String,
    /// When it was raised (Unix seconds).
    at: i64,
    /// The answer, once one was given (or the reason it was dismissed).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    answer: Option<String>,
    /// When it was answered or dismissed (Unix seconds).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    answered_at: Option<i64>,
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

/// Log a dry run (49.6): its new findings, the sessions foremAIn started
/// that it saw this week (`started`), and an ask for each cause that
/// recurs and that this machine raises (49.5). Returns what could not be
/// read or written; the dry run itself is shown either way.
pub fn record(sctx: &SCtx, cfg: &HuntConfig, found: &[Finding], started: &[String]) -> Vec<String> {
    let mut problems = Vec::new();
    let store = store_of(sctx, &mut problems);
    let store = store.as_ref();

    let seen_file = seen_path(&sctx.state);
    let mut seen: BTreeMap<String, i64> = json_of(&seen_file, &mut problems);
    let new = rules::to_log(found, &mut seen, sctx.now);
    append(&Record::Findings.targets(sctx, store), &new, &mut problems);
    if let Err(e) = write_json(&seen_file, &seen) {
        problems.push(e);
    }

    let have: Vec<SessionLine> = read(Record::Sessions, sctx, None, &mut problems);
    let new = rules::new_sessions(started, &have, &sctx.machine, sctx.now);
    append(&Record::Sessions.targets(sctx, store), &new, &mut problems);

    propose(sctx, cfg, store, &mut problems);
    problems
}

/// Raise the ask of each recurring cause that is this machine's to raise
/// and that no machine proposed in the last week.
fn propose(sctx: &SCtx, cfg: &HuntConfig, store: Option<&Store>, problems: &mut Vec<String>) {
    let lines = findings(sctx, store, problems);
    let before: Proposed = json_of(&Record::Proposals.local(&sctx.state), problems);
    let mut own = refresh(sctx, before.clone());
    let fleet = fleet_proposals(sctx, store, problems);
    for r in rules::recurring(&lines, cfg.recur_count, cfg.recur_days, sctx.now) {
        let lately = own
            .get(&r.cause)
            .into_iter()
            .chain(fleet.iter().filter(|(c, _)| *c == r.cause).map(|(_, p)| p))
            .any(|p| sctx.now - p.at < PROPOSE_EVERY);
        if lately || rules::proposer(&r) != Some(sctx.machine.as_str()) {
            continue;
        }
        match raise(sctx, cfg, &r) {
            Ok(ask) => {
                own.insert(
                    r.cause,
                    Raised {
                        ask,
                        at: sctx.now,
                        answer: None,
                        answered_at: None,
                    },
                );
            }
            Err(e) => problems.push(format!("the ask for {}: {e}", r.cause)),
        }
    }
    if own == before {
        return;
    }
    for (path, _) in Record::Proposals.targets(sctx, store) {
        if let Err(e) = write_json(&path, &own) {
            problems.push(e);
        }
    }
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
    let machines: BTreeSet<&str> = r
        .findings
        .iter()
        .map(|l| l.finding.machine.as_str())
        .collect();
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

/// This machine's proposals, with any answer given since copied from its
/// ask, so it outlives the ask's file.
fn refresh(sctx: &SCtx, mut raised: Proposed) -> Proposed {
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

/// The proposals other machines raised, from the fleet store.
fn fleet_proposals(
    sctx: &SCtx,
    store: Option<&Store>,
    unread: &mut Vec<String>,
) -> Vec<(String, Raised)> {
    Record::Proposals
        .sources(sctx, store)
        .into_iter()
        .skip(1)
        .filter(|p| p.file_stem().is_none_or(|s| s != sctx.machine.as_str()))
        .flat_map(|p| json_of::<Proposed>(&p, unread))
        .collect()
}

/// Every proposal known here: this machine's, then the other machines'.
fn all_proposals(
    sctx: &SCtx,
    store: Option<&Store>,
    unread: &mut Vec<String>,
) -> Vec<(String, Raised)> {
    let own: Proposed = json_of(&Record::Proposals.local(&sctx.state), unread);
    let mut out: Vec<(String, Raised)> = refresh(sctx, own).into_iter().collect();
    out.extend(fleet_proposals(sctx, store, unread));
    out
}

/// Where each proposal stands, newest first.
fn proposals(raised: &[(String, Raised)], lines: &[LogLine]) -> Vec<Proposal> {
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

/// Every line of a record that this machine can see. A line or file that
/// does not parse is named in `unread`. With a fleet store, this machine's
/// own lines come twice: once from its file and once from its register.
fn read<T: DeserializeOwned>(
    record: Record,
    sctx: &SCtx,
    store: Option<&Store>,
    unread: &mut Vec<String>,
) -> Vec<T> {
    let mut lines = Vec::new();
    for f in record.sources(sctx, store) {
        let Some(text) = text_of(&f, unread) else {
            continue;
        };
        let (got, bad) = rules::parse_lines::<T>(&text);
        if !bad.is_empty() {
            let at: Vec<String> = bad.iter().map(ToString::to_string).collect();
            unread.push(format!(
                "{}: line(s) {} do not parse",
                f.display(),
                at.join(", ")
            ));
        }
        lines.extend(got);
    }
    lines
}

/// Every finding logged, each once, oldest first.
fn findings(sctx: &SCtx, store: Option<&Store>, unread: &mut Vec<String>) -> Vec<LogLine> {
    let mut lines: Vec<LogLine> = read(Record::Findings, sctx, store, unread);
    lines.sort_by_cached_key(|l| (l.at, l.finding.key()));
    lines.dedup_by(|a, b| a.at == b.at && a.finding.key() == b.finding.key());
    lines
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
    let mut lines = findings(&sctx, store.as_ref(), &mut unread);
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
    let store = store.as_ref();
    let lines = findings(&sctx, store, &mut unread);
    let sessions: Vec<SessionLine> = read(Record::Sessions, &sctx, store, &mut unread);
    let done = done_times(&sctx, &mut unread);
    let w = rules::trend(&lines, &sessions, done.as_deref(), sctx.now, weeks);
    let props = proposals(&all_proposals(&sctx, store, &mut unread), &lines);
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

/// A rate as the trend shows it; `-` for a week with no session seen.
fn rate(w: &Week, n: u32) -> String {
    w.rate(n).map_or_else(|| "-".into(), |r| format!("{r:.1}"))
}

/// The text of `hunt trend`: a table of weeks, a line of rates per cause,
/// and the proposals.
fn trend_lines(weeks: &[Week], props: &[Proposal], unread: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let done = weeks.iter().any(|w| w.done_nodes.is_some());
    out.push(format!(
        "week of     sessions  findings  per 100{}",
        if done { "  done nodes" } else { "" }
    ));
    for w in weeks {
        let day = &utc_seconds(w.start)[..10];
        let mut line = format!(
            "{day}  {:>8}  {:>8}  {:>7}",
            w.sessions,
            w.findings,
            rate(w, w.findings)
        );
        if let Some(n) = w.done_nodes {
            line.push_str(&format!("  {n:>10}"));
        }
        out.push(line);
    }
    let causes: BTreeSet<&str> = weeks
        .iter()
        .flat_map(|w| w.by_cause.keys().map(String::as_str))
        .collect();
    if !causes.is_empty() {
        out.push(String::new());
        out.push("by cause, findings per 100 sessions each week, oldest first:".to_owned());
        let width = causes.iter().map(|c| c.chars().count()).max().unwrap_or(0);
        for c in causes {
            let rates: Vec<String> = weeks
                .iter()
                .map(|w| format!("{:>7}", rate(w, w.by_cause.get(c).copied().unwrap_or(0))))
                .collect();
            out.push(format!("  {c:<width$}{}", rates.concat()));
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

/// The open proposals, for `foremain hunt`.
pub fn open_proposals(sctx: &SCtx, unread: &mut Vec<String>) -> Vec<Proposal> {
    // `record` has just named what it could not read of the store.
    let store = store_of(sctx, &mut Vec::new());
    proposals(&all_proposals(sctx, store.as_ref(), unread), &[])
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
        rules::to_log(&[f], &mut BTreeMap::new(), at).remove(0)
    }

    fn raised(answer: Option<&str>, answered_at: Option<i64>) -> Vec<(String, Raised)> {
        vec![(
            "orphan-process · review".to_owned(),
            Raised {
                ask: "a1".into(),
                at: NOW - 100,
                answer: answer.map(str::to_owned),
                answered_at,
            },
        )]
    }

    #[test]
    fn a_proposal_acted_on_is_resolved_until_its_cause_is_seen_again() {
        let before = [line("review", NOW - 200)];
        let p = |r, l: &[LogLine]| proposals(&r, l)[0].standing;
        assert_eq!(p(raised(None, None), &before), Standing::Open);
        assert_eq!(
            p(raised(Some(REPLACE), Some(NOW)), &before),
            Standing::Resolved
        );
        let after = [line("review", NOW + 50)];
        assert_eq!(
            p(raised(Some(REPLACE), Some(NOW)), &after),
            Standing::ActedOn
        );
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
    fn the_trend_text_has_a_row_per_week_a_rate_per_cause_and_the_open_proposals() {
        let lines = vec![line("review", NOW)];
        let ids: Vec<String> = (0..8).map(|i| format!("s{i}")).collect();
        let sessions = rules::new_sessions(&ids, &[], "m1", NOW);
        let w = rules::trend(&lines, &sessions, Some(&[NOW]), NOW, 2);
        let props = proposals(&raised(None, None), &lines);
        let t = trend_lines(&w, &props, &[]);
        assert_eq!(t[0], "week of     sessions  findings  per 100  done nodes");
        assert!(
            t[1].ends_with("         0         0        -           0"),
            "{t:#?}"
        );
        assert!(
            t[2].ends_with("         8         1     12.5           1"),
            "{t:#?}"
        );
        assert_eq!(t[5], "  orphan-process · review      -   12.5");
        assert!(t[8].starts_with("  open      orphan-process · review  (ask a1, raised "));
        assert_eq!(t.len(), 9, "{t:#?}");
        let l = log_lines(&lines, &[]);
        assert!(
            l[0].ends_with("  m1  orphan-process  pid 1800000000  (review)"),
            "{l:?}"
        );
    }
}
