//! What `foremain top` shows and in what order (design 8.1, 10): every
//! session of every harness on every computer, grouped by computer, then by
//! project, the ones that need a person first.
//!
//! The rules come from today's `session-top`, kept on purpose:
//!
//! - a session is **working** when its harness says busy, or it wrote to its
//!   transcript in the last 90 seconds *and* spoke (a prompt or a visible
//!   reply) in the last 10 minutes; a touched file alone is not work, hooks
//!   append to idle transcripts;
//! - a harness status of `shell` (a background command still open, often for
//!   days) is not working;
//! - a session whose last reply says it stopped at a usage limit is
//!   **stopped**;
//! - unnamed sessions quiet for 30 minutes and stopped sessions fold into one
//!   line per project; sessions a person named always show;
//! - working, asking and recently spoken sessions take two lines, older idle
//!   ones one line, and space opens a session's detail.
//!
//! No I/O: the CLI gathers rows and renders the lines this module lays out.

use std::collections::{BTreeMap, BTreeSet};

use regex::Regex;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The `top --json` format version.
pub const SCHEMA_VERSION: u32 = 1;

/// A transcript written this recently may count as work (seconds).
pub const RECENT_WRITE_SECS: i64 = 90;
/// ... but only if the session spoke this recently (seconds).
pub const RECENT_SPOKE_SECS: i64 = 600;
/// An unnamed idle session folds after this long without a real exchange.
pub const QUIET_FOLD_SECS: i64 = 30 * 60;
/// An idle session keeps its second line for this long.
pub const SECOND_LINE_SECS: i64 = 3600;
/// The summary digest is marked stale past this age (minutes).
pub const DIGEST_STALE_MIN: i64 = 45;

/// What a session is doing, as `top` groups it.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "kebab-case")]
pub enum View {
    /// Waiting on a question or a permission: needs a person.
    Ask,
    /// The model is working.
    Busy,
    /// Waiting for the person's next message.
    Idle,
    /// Stopped at a usage limit.
    Limit,
}

impl View {
    /// The mark shown before a session.
    pub fn mark(self) -> &'static str {
        match self {
            View::Ask => "◆",
            View::Busy => "●",
            View::Idle => "○",
            View::Limit => "⏸",
        }
    }

    /// The word used in tallies.
    pub fn word(self) -> &'static str {
        match self {
            View::Ask => "need you",
            View::Busy => "working",
            View::Idle => "waiting",
            View::Limit => "stopped",
        }
    }

    /// Every view in display order.
    pub const ALL: [View; 4] = [View::Ask, View::Busy, View::Idle, View::Limit];

    fn rank(self) -> u8 {
        match self {
            View::Ask => 0,
            View::Busy => 1,
            View::Idle => 2,
            View::Limit => 3,
        }
    }
}

/// One session as `top` shows it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Row {
    /// The computer it runs on.
    pub machine: String,
    /// Its harness.
    pub harness: String,
    /// The harness's session id.
    pub session_id: String,
    /// Display name.
    pub label: String,
    /// What it is doing.
    pub state: View,
    /// A person named it (tab name or a user-set name): it never folds.
    pub named: bool,
    /// Working directory.
    pub cwd: String,
    /// The repository's main worktree, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    /// Last file activity (Unix seconds).
    pub active: i64,
    /// Last real exchange: a person's prompt or a visible reply (Unix seconds).
    pub spoke: i64,
    /// The person's last prompt.
    #[serde(default)]
    pub last_prompt: String,
    /// The session's last visible reply.
    #[serde(default)]
    pub last_said: String,
    /// Process id, when local and known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<i64>,
    /// CPU percent.
    #[serde(default)]
    pub cpu: f64,
    /// Resident memory in bytes.
    #[serde(default)]
    pub rss: u64,
    /// What it waits for, when the harness says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting_for: Option<String>,
}

/// The `top --json` document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Snapshot {
    /// Always 1.
    pub schema_version: u32,
    /// The computer that produced it.
    pub machine: String,
    /// Its sessions.
    pub sessions: Vec<Row>,
}

fn limit_re() -> &'static Regex {
    static RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)usage limit|limit reached|rate limit|hit your (weekly |daily |session )?limit|out of (extra )?usage|resets? (at|on) ")
            .expect("static regex")
    })
}

fn derived_name_re() -> &'static Regex {
    static RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[a-z0-9-]+-[0-9a-f]{2}$").expect("static regex"))
}

/// The last `n` characters of `s`.
fn tail_chars(s: &str, n: usize) -> &str {
    let count = s.chars().count();
    if count <= n {
        return s;
    }
    let skip = count - n;
    s.char_indices().nth(skip).map_or(s, |(i, _)| &s[i..])
}

/// The first `n` characters of `s`.
pub fn clip(s: &str, n: usize) -> &str {
    s.char_indices().nth(n).map_or(s, |(i, _)| &s[..i])
}

/// Collapse runs of whitespace into single spaces.
pub fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Classify a session.
///
/// `status` is the harness's own word (`busy`, `waiting`, `idle`, `shell`);
/// `active` the last transcript write, `spoke` the last real exchange (0 when
/// unknown, then `active` stands in).
pub fn classify(status: Option<&str>, now: i64, active: i64, spoke: i64, last_said: &str) -> View {
    let spoke = if spoke > 0 { spoke } else { active };
    let recent_write = now - active < RECENT_WRITE_SECS && now - spoke < RECENT_SPOKE_SECS;
    let st = if status == Some("busy") || recent_write {
        View::Busy
    } else if status == Some("waiting") {
        View::Ask
    } else {
        View::Idle
    };
    if st != View::Busy && limit_re().is_match(tail_chars(last_said, 400)) {
        return View::Limit;
    }
    st
}

/// Inputs to a session's display name.
#[derive(Debug, Clone, Copy, Default)]
pub struct LabelFacts<'a> {
    /// A recorded tab name.
    pub tab_name: Option<&'a str>,
    /// The harness's own name for the session.
    pub name: Option<&'a str>,
    /// The harness says a person set that name.
    pub name_from_user: bool,
    /// Working directory.
    pub cwd: &'a str,
    /// The person's last prompt.
    pub last_prompt: &'a str,
}

/// The worktree name in a `.claude/worktrees/<name>` or
/// `.foremain/worktrees/<name>` path.
pub fn worktree_of(cwd: &str) -> Option<&str> {
    for m in ["/.claude/worktrees/", "/.foremain/worktrees/"] {
        if let Some(i) = cwd.find(m) {
            let rest = &cwd[i + m.len()..];
            let name = rest.split('/').next().unwrap_or("");
            if !name.is_empty() {
                return Some(name);
            }
        }
    }
    None
}

/// The display name, and whether a person chose it: a tab name, then a
/// harness name a person set (or one that is not an automatic
/// `<word>-<2 hex>` name), then the worktree, then the last prompt, then the
/// folder.
pub fn label(f: &LabelFacts) -> (String, bool) {
    if let Some(t) = f.tab_name.filter(|t| !t.is_empty()) {
        return (t.to_owned(), true);
    }
    if let Some(n) = f.name.filter(|n| !n.is_empty())
        && (f.name_from_user || !derived_name_re().is_match(n))
    {
        return (n.to_owned(), f.name_from_user);
    }
    if let Some(w) = worktree_of(f.cwd) {
        return (w.to_owned(), false);
    }
    let p = clip(f.last_prompt, 60);
    if !p.is_empty() {
        return (p.to_owned(), false);
    }
    let base = f.cwd.trim_end_matches('/').rsplit('/').next().unwrap_or("");
    (if base.is_empty() { "?" } else { base }.to_owned(), false)
}

/// The project a session belongs to: the repository's main worktree name
/// when known; else the folder after `<org>` in a `src/<host>/<org>/<repo>`
/// layout, with worktrees folded into their repository; else the folder.
pub fn project(cwd: &str, repo: Option<&str>) -> String {
    if let Some(r) = repo.filter(|r| !r.is_empty()) {
        let b = r.trim_end_matches('/').rsplit('/').next().unwrap_or("");
        if !b.is_empty() {
            return b.to_owned();
        }
    }
    let mut c = cwd;
    for m in ["/.claude/worktrees/", "/.foremain/worktrees/"] {
        if let Some(i) = c.find(m) {
            c = &c[..i];
        }
    }
    let parts: Vec<&str> = c.split('/').collect();
    if let Some(i) = parts.iter().position(|p| *p == "src")
        && let Some(repo) = parts.get(i + 3).filter(|p| !p.is_empty())
    {
        return (*repo).to_owned();
    }
    let b = c.trim_end_matches('/').rsplit('/').next().unwrap_or("");
    if b.is_empty() {
        "?".into()
    } else {
        b.to_owned()
    }
}

/// Time since `t`, as `session-top` prints it: `42s`, `7m`, `3h05`, `2d4h`.
pub fn ago(now: i64, t: i64) -> String {
    let s = (now - t).max(0);
    if s < 60 {
        format!("{s}s")
    } else if s < 3600 {
        format!("{}m", s / 60)
    } else if s < 86_400 {
        format!("{}h{:02}", s / 3600, (s % 3600) / 60)
    } else {
        format!("{}d{}h", s / 86_400, (s % 86_400) / 3600)
    }
}

/// Machines in display order: this computer first, then by name.
pub fn machine_order(machines: impl IntoIterator<Item = String>, me: &str) -> Vec<String> {
    let mut set: BTreeSet<String> = machines.into_iter().collect();
    set.insert(me.to_owned());
    let mut v: Vec<String> = set.into_iter().collect();
    v.sort_by(|a, b| (a != me, a).cmp(&(b != me, b)));
    v
}

/// What the person toggled.
#[derive(Debug, Clone, Default)]
pub struct ViewOpts {
    /// Show folded sessions too.
    pub show_all: bool,
    /// Only this computer.
    pub only: Option<String>,
    /// Sessions whose detail is open, by `machine/session_id`.
    pub opened: BTreeSet<String>,
    /// Show the summary digest.
    pub show_summary: bool,
}

/// A work map's progress for one session (lens `maps/`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Progress {
    /// `▰▰▱ 2/3`.
    pub bar: String,
    /// The current step: its mark and name.
    pub current: Option<String>,
    /// Every mainline step with its mark.
    pub steps: Vec<String>,
    /// ETA and its basis, when known.
    pub eta: Option<String>,
}

/// One laid-out line.
#[derive(Debug, Clone, PartialEq)]
pub enum Line {
    /// A blank line.
    Blank,
    /// The summary header.
    SummaryHead {
        /// Minutes since the digest was written.
        age_min: i64,
        /// Older than [`DIGEST_STALE_MIN`].
        stale: bool,
    },
    /// One digest category.
    Digest {
        /// `needs you`, `moving`, `stuck`, `duplicated`.
        label: &'static str,
        /// Items joined.
        body: String,
    },
    /// An older free-text summary line.
    SummaryText(String),
    /// A computer heading.
    Machine {
        /// Name.
        name: String,
        /// This computer.
        me: bool,
        /// Counts per view.
        tally: Vec<(View, usize)>,
        /// `live`, `12s ago`, `connecting…`, with any error.
        fresh: String,
    },
    /// A project heading.
    Project {
        /// Computer.
        machine: String,
        /// Project name.
        name: String,
        /// Counts per view.
        tally: Vec<(View, usize)>,
        /// Folded sessions.
        quiet: usize,
    },
    /// A session's first line.
    Session {
        /// Index into the rows.
        row: usize,
        /// Position among selectable sessions.
        index: usize,
        /// Progress text from the work map.
        progress: String,
    },
    /// A session's second line or detail line.
    Detail {
        /// Computer the session belongs to.
        machine: String,
        /// Kind of detail.
        kind: DetailKind,
        /// Text.
        text: String,
    },
    /// The note under folded sessions.
    QuietNote,
}

/// Kinds of detail lines, for styling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetailKind {
    /// The dim second line.
    Second,
    /// Work map steps and ETA.
    Steps,
    /// The last prompt.
    Asked,
    /// The last reply.
    Replied,
    /// Directory and id.
    Where,
}

/// The note shown under folded sessions.
pub const QUIET_NOTE: &str = "quiet = an unnamed session with no question or reply for 30 min, or stopped at a usage limit   (a shows them)";

/// The overview digest (lens `overview.json`): one line per category.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Overview {
    /// Written at (Unix milliseconds).
    #[serde(default)]
    pub at: i64,
    /// Older free-text summary.
    #[serde(default)]
    pub summary: Option<String>,
    /// Categories of `{session, what}` items.
    #[serde(default)]
    pub digest: Option<serde_json::Value>,
}

/// Lay out the summary digest: a header with its age and a stale flag, then
/// one line per non-empty category, or the first sentence of each line of an
/// older free-text summary.
pub fn digest_lines(ov: &Overview, now: i64) -> Vec<Line> {
    let has_digest = ov.digest.as_ref().is_some_and(serde_json::Value::is_object);
    let summary = ov.summary.as_deref().unwrap_or("");
    if !has_digest && summary.trim().is_empty() {
        return Vec::new();
    }
    let age_min = (now - ov.at.div_euclid(1000)).div_euclid(60);
    let mut out = vec![Line::SummaryHead {
        age_min,
        stale: age_min > DIGEST_STALE_MIN,
    }];
    if let Some(d) = ov.digest.as_ref().and_then(serde_json::Value::as_object) {
        for (key, label) in [
            ("needs", "needs you"),
            ("moving", "moving"),
            ("stuck", "stuck"),
            ("dupes", "duplicated"),
        ] {
            let items = d.get(key).and_then(serde_json::Value::as_array);
            let Some(items) = items.filter(|i| !i.is_empty()) else {
                continue;
            };
            let body = items
                .iter()
                .map(|i| {
                    let f = |k: &str| i.get(k).and_then(serde_json::Value::as_str).unwrap_or("");
                    format!("{}: {}", f("session"), f("what"))
                })
                .collect::<Vec<_>>()
                .join("  ·  ");
            out.push(Line::Digest { label, body });
        }
    } else {
        for para in summary.lines() {
            let p = para.replace("**", "");
            let p = p.trim().trim_matches(|c| c == ' ' || c == '-').trim();
            if !p.is_empty() {
                out.push(Line::SummaryText(
                    p.split(". ").next().unwrap_or("").to_owned(),
                ));
            }
        }
    }
    out
}

fn key(r: &Row) -> String {
    format!("{}/{}", r.machine, r.session_id)
}

fn spoke_of(r: &Row) -> i64 {
    if r.spoke > 0 { r.spoke } else { r.active }
}

/// True when `r` folds unless the person shows everything.
pub fn folds(r: &Row, now: i64) -> bool {
    let stale = !r.named
        && matches!(r.state, View::Idle | View::Limit)
        && now - spoke_of(r) > QUIET_FOLD_SECS;
    stale || (r.state == View::Limit && !r.named)
}

fn tally<'a>(rows: &(impl Iterator<Item = &'a Row> + Clone)) -> Vec<(View, usize)> {
    View::ALL
        .iter()
        .map(|v| (*v, rows.clone().filter(|r| r.state == *v).count()))
        .filter(|(_, n)| *n > 0)
        .collect()
}

/// Lay out every line of the session list. `fresh` maps a computer to its
/// freshness text; `progress` maps `machine/session_id` to work-map progress.
#[allow(clippy::too_many_lines)]
pub fn layout(
    rows: &[Row],
    me: &str,
    opts: &ViewOpts,
    now: i64,
    fresh: &BTreeMap<String, String>,
    progress: &BTreeMap<String, Progress>,
    width: usize,
) -> Vec<Line> {
    let pool: Vec<usize> = (0..rows.len())
        .filter(|i| opts.only.as_ref().is_none_or(|m| &rows[*i].machine == m))
        .collect();
    let shown = |i: usize| opts.show_all || !folds(&rows[i], now);
    let mut out = Vec::new();
    let mut index = 0;
    let machines = machine_order(pool.iter().map(|i| rows[*i].machine.clone()), me);
    for mach in machines {
        let mine: Vec<usize> = pool
            .iter()
            .copied()
            .filter(|i| rows[*i].machine == mach)
            .collect();
        if mine.is_empty() {
            continue;
        }
        out.push(Line::Blank);
        out.push(Line::Machine {
            name: mach.clone(),
            me: mach == me,
            tally: tally(&mine.iter().map(|i| &rows[*i])),
            fresh: fresh.get(&mach).cloned().unwrap_or_default(),
        });
        let mut projs: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        for i in &mine {
            projs
                .entry(project(&rows[*i].cwd, rows[*i].repo.as_deref()))
                .or_default()
                .push(*i);
        }
        let mut projs: Vec<(String, Vec<usize>)> = projs.into_iter().collect();
        // Hottest project first: its best state, then its latest exchange.
        projs.sort_by_key(|(name, xs)| {
            let best = xs.iter().map(|i| rows[*i].state.rank()).min().unwrap_or(9);
            let latest = xs.iter().map(|i| spoke_of(&rows[*i])).max().unwrap_or(0);
            (best, -latest, name.clone())
        });
        for (name, xs) in projs {
            let mut vis: Vec<usize> = xs.iter().copied().filter(|i| shown(*i)).collect();
            vis.sort_by_key(|i| {
                (
                    rows[*i].state.rank(),
                    -spoke_of(&rows[*i]),
                    rows[*i].session_id.clone(),
                )
            });
            out.push(Line::Project {
                machine: mach.clone(),
                name,
                tally: tally(&xs.iter().map(|i| &rows[*i])),
                quiet: xs.len() - vis.len(),
            });
            for i in vis {
                let r = &rows[i];
                let k = key(r);
                let prog = progress.get(&k);
                out.push(Line::Session {
                    row: i,
                    index,
                    progress: prog.map_or_else(String::new, |p| p.bar.clone()),
                });
                index += 1;
                let said = if r.last_said.trim().is_empty() {
                    if r.last_prompt.trim().is_empty() {
                        "(no reply yet)".to_owned()
                    } else {
                        format!("asked: {}", one_line(&r.last_prompt))
                    }
                } else {
                    one_line(&r.last_said)
                };
                let room = width.saturating_sub(19).max(10);
                let d = |kind, text: String| Line::Detail {
                    machine: mach.clone(),
                    kind,
                    text,
                };
                if opts.opened.contains(&k) {
                    if let Some(p) = prog {
                        for (n, l) in wrap(&p.steps.join("   "), room)
                            .into_iter()
                            .take(2)
                            .enumerate()
                        {
                            out.push(d(
                                DetailKind::Steps,
                                format!("{}{l}", if n == 0 { "steps:   " } else { "         " }),
                            ));
                        }
                        if let Some(eta) = &p.eta {
                            out.push(d(DetailKind::Steps, format!("ETA:     {eta}")));
                        }
                    }
                    out.push(d(
                        DetailKind::Asked,
                        format!("asked:   {}", clip(&one_line(&r.last_prompt), room)),
                    ));
                    let reply = if r.last_said.trim().is_empty() {
                        "(no reply yet)"
                    } else {
                        &r.last_said
                    };
                    for (n, l) in wrap(reply, room).into_iter().take(4).enumerate() {
                        out.push(d(
                            DetailKind::Replied,
                            format!("{}{l}", if n == 0 { "replied: " } else { "         " }),
                        ));
                    }
                    out.push(d(
                        DetailKind::Where,
                        format!("{}  ·  {}  ·  {}", r.cwd, r.harness, r.session_id),
                    ));
                } else if matches!(r.state, View::Busy | View::Ask)
                    || now - spoke_of(r) < SECOND_LINE_SECS
                {
                    let now_txt = match prog.and_then(|p| p.current.as_ref()) {
                        Some(c) => format!("now: {c}  ·  {said}"),
                        None => said,
                    };
                    out.push(d(DetailKind::Second, now_txt));
                }
            }
        }
    }
    if !opts.show_all && pool.iter().any(|i| !shown(*i)) {
        out.push(Line::Blank);
        out.push(Line::QuietNote);
    }
    out
}

/// Word-wrap `s` (whitespace collapsed) to `w` columns.
pub fn wrap(s: &str, w: usize) -> Vec<String> {
    let w = w.max(10);
    let mut lines = Vec::new();
    let mut cur = String::new();
    for word in s.split_whitespace() {
        let need = cur.chars().count() + usize::from(!cur.is_empty()) + word.chars().count();
        if !cur.is_empty() && need > w {
            lines.push(std::mem::take(&mut cur));
        }
        if !cur.is_empty() {
            cur.push(' ');
        }
        cur.push_str(word);
    }
    if !cur.is_empty() || lines.is_empty() {
        lines.push(cur);
    }
    lines
}

/// Work-map progress, from a map's mainline steps (`{name, state}`).
pub fn progress_of(map: &serde_json::Value) -> Option<Progress> {
    let ml = map.get("mainline")?.as_array()?;
    let state = |i: &serde_json::Value| {
        i.get("state")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .to_owned()
    };
    let name = |i: &serde_json::Value| {
        i.get("name")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .to_owned()
    };
    let mark = |s: &str| match s {
        "done" => "✓",
        "active" => "●",
        "blocked" => "✗",
        _ => "○",
    };
    let done = ml.iter().filter(|i| state(i) == "done").count();
    let cur = ml.iter().find(|i| state(i) == "active").or_else(|| {
        ml.iter()
            .find(|i| matches!(state(i).as_str(), "blocked" | "todo"))
    });
    let eta = map
        .get("eta")
        .and_then(serde_json::Value::as_str)
        .filter(|e| !e.is_empty() && *e != "unknown")
        .map(|e| {
            let basis = map
                .get("etaBasis")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            format!("{e}  ({basis})")
        });
    Some(Progress {
        bar: format!(
            "{}{} {done}/{}",
            "▰".repeat(done),
            "▱".repeat(ml.len() - done),
            ml.len()
        ),
        current: cur.map(|c| format!("{} {}", mark(&state(c)), name(c))),
        steps: ml
            .iter()
            .map(|i| format!("{} {}", mark(&state(i)), name(i)))
            .collect(),
        eta,
    })
}

/// Read a remote computer's `top --json` output: foremAIn's [`Snapshot`],
/// or today's `session-top --json` list (camelCase rows), so a computer that
/// has not switched over yet still shows.
pub fn parse_remote(text: &str, now: i64) -> Result<Vec<Row>, String> {
    let v: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    if v.is_object() {
        let s: Snapshot = serde_json::from_value(v).map_err(|e| e.to_string())?;
        return Ok(s.sessions);
    }
    let arr = v.as_array().ok_or("neither a snapshot nor a list")?;
    let mut out = Vec::new();
    for x in arr {
        let s = |k: &str| {
            x.get(k)
                .and_then(serde_json::Value::as_str)
                .unwrap_or("")
                .to_owned()
        };
        #[allow(clippy::cast_possible_truncation)]
        let f = |k: &str| x.get(k).and_then(serde_json::Value::as_f64).unwrap_or(0.0) as i64;
        let state = match s("state").as_str() {
            "busy" => View::Busy,
            "ask" => View::Ask,
            "limit" => View::Limit,
            _ => View::Idle,
        };
        let sid = s("sessionId");
        if sid.is_empty() {
            continue;
        }
        let _ = now;
        out.push(Row {
            machine: s("machine"),
            harness: "claude-code".into(),
            session_id: sid,
            label: s("session"),
            state,
            named: x
                .get("named")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false),
            cwd: s("cwd"),
            repo: None,
            active: f("active"),
            spoke: f("spoke"),
            last_prompt: s("lastPrompt"),
            last_said: s("lastSaid"),
            pid: x.get("pid").and_then(serde_json::Value::as_i64),
            cpu: x
                .get("cpu")
                .and_then(serde_json::Value::as_f64)
                .unwrap_or(0.0),
            rss: x
                .get("rss")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0),
            waiting_for: None,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;

    fn row(id: &str, state: View, spoke_ago: i64, named: bool) -> Row {
        Row {
            machine: "host-a".into(),
            harness: "claude-code".into(),
            session_id: id.into(),
            label: id.into(),
            state,
            named,
            cwd: "/srv/src/example.com/acme/widgets".into(),
            repo: None,
            active: NOW - spoke_ago,
            spoke: NOW - spoke_ago,
            last_prompt: "p".into(),
            last_said: "s".into(),
            pid: None,
            cpu: 0.0,
            rss: 0,
            waiting_for: None,
        }
    }

    #[test]
    fn classify_rules() {
        assert_eq!(
            classify(Some("busy"), NOW, NOW - 9999, NOW - 9999, ""),
            View::Busy
        );
        assert_eq!(classify(Some("waiting"), NOW, NOW - 9999, 0, ""), View::Ask);
        // A recent write counts only with a recent exchange.
        assert_eq!(
            classify(Some("idle"), NOW, NOW - 10, NOW - 60, ""),
            View::Busy
        );
        assert_eq!(
            classify(Some("idle"), NOW, NOW - 10, NOW - 7200, ""),
            View::Idle
        );
        // "shell" is a background command still open, not the model working.
        assert_eq!(
            classify(Some("shell"), NOW, NOW - 3600, NOW - 3600, ""),
            View::Idle
        );
        assert_eq!(
            classify(
                Some("idle"),
                NOW,
                NOW - 999,
                NOW - 999,
                "You've hit your usage limit · resets at 5pm"
            ),
            View::Limit
        );
        assert_eq!(
            classify(Some("busy"), NOW, NOW, NOW, "rate limit"),
            View::Busy
        );
    }

    #[test]
    fn labels() {
        let f = LabelFacts {
            tab_name: None,
            name: Some("widgets-3f"),
            name_from_user: false,
            cwd: "/srv/src/example.com/acme/widgets/.claude/worktrees/fix-login",
            last_prompt: "",
        };
        assert_eq!(label(&f), ("fix-login".into(), false));
        assert_eq!(
            label(&LabelFacts {
                tab_name: Some("api"),
                ..f
            }),
            ("api".into(), true)
        );
        assert_eq!(
            label(&LabelFacts {
                name: Some("release prep"),
                ..f
            }),
            ("release prep".into(), false)
        );
        assert_eq!(
            label(&LabelFacts {
                name_from_user: true,
                ..f
            }),
            ("widgets-3f".into(), true)
        );
        assert_eq!(
            label(&LabelFacts {
                cwd: "/srv/x/gadgets",
                last_prompt: "fix the build",
                ..f
            }),
            ("fix the build".into(), false)
        );
    }

    #[test]
    fn projects() {
        assert_eq!(
            project(
                "/srv/src/example.com/acme/widgets/.claude/worktrees/x",
                None
            ),
            "widgets"
        );
        assert_eq!(
            project("/srv/src/example.com/acme/widgets/sub", None),
            "widgets"
        );
        assert_eq!(project("/opt/work/gadgets", None), "gadgets");
        assert_eq!(project("/anything", Some("/r/widgets")), "widgets");
    }

    #[test]
    fn ago_forms() {
        assert_eq!(ago(NOW, NOW - 5), "5s");
        assert_eq!(ago(NOW, NOW - 125), "2m");
        assert_eq!(ago(NOW, NOW - 3 * 3600 - 300), "3h05");
        assert_eq!(ago(NOW, NOW - 2 * 86_400 - 4 * 3600), "2d4h");
    }

    #[test]
    fn layout_groups_folds_and_two_lines() {
        let mut rows = vec![
            row("idle-old", View::Idle, 7200, false),
            row("asking", View::Ask, 5000, false),
            row("named-old", View::Idle, 7200, true),
            row("busy", View::Busy, 5, false),
            row("recent", View::Idle, 600, false),
        ];
        let mut b = row("remote", View::Busy, 1, false);
        b.machine = "host-b".into();
        b.cwd = "/opt/gadgets".into();
        rows.push(b);
        let lines = layout(
            &rows,
            "host-a",
            &ViewOpts::default(),
            NOW,
            &BTreeMap::new(),
            &BTreeMap::new(),
            100,
        );
        let sessions: Vec<&str> = lines
            .iter()
            .filter_map(|l| match l {
                Line::Session { row, .. } => Some(rows[*row].session_id.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            sessions,
            ["asking", "busy", "recent", "named-old", "remote"]
        );
        let machines: Vec<&str> = lines
            .iter()
            .filter_map(|l| match l {
                Line::Machine { name, .. } => Some(name.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(machines, ["host-a", "host-b"], "this computer first");
        assert!(
            lines
                .iter()
                .any(|l| matches!(l, Line::Project { quiet: 1, .. }))
        );
        assert_eq!(lines.last(), Some(&Line::QuietNote));
        // named-old is idle for 2 h: one line only.
        let pos = lines
            .iter()
            .position(|l| matches!(l, Line::Session { row: 2, .. }))
            .unwrap();
        assert!(!matches!(lines[pos + 1], Line::Detail { .. }));
        // busy has a second line.
        let pos = lines
            .iter()
            .position(|l| matches!(l, Line::Session { row: 3, .. }))
            .unwrap();
        assert!(matches!(
            lines[pos + 1],
            Line::Detail {
                kind: DetailKind::Second,
                ..
            }
        ));
        // show_all unfolds; opening adds the detail block.
        let mut o = ViewOpts {
            show_all: true,
            ..ViewOpts::default()
        };
        o.opened.insert("host-a/idle-old".into());
        let lines = layout(
            &rows,
            "host-a",
            &o,
            NOW,
            &BTreeMap::new(),
            &BTreeMap::new(),
            100,
        );
        assert!(lines.iter().any(|l| matches!(
            l,
            Line::Detail {
                kind: DetailKind::Where,
                ..
            }
        )));
        assert!(!lines.contains(&Line::QuietNote));
    }

    #[test]
    fn digest_one_line_per_category_with_age_and_stale() {
        let ov: Overview = serde_json::from_str(
            r#"{"at":1799996400000,"digest":{"needs":[],"moving":[{"session":"a","what":"x"},{"session":"b","what":"y"}],"stuck":[{"session":"c","what":"z"}]}}"#,
        )
        .unwrap();
        let l = digest_lines(&ov, NOW);
        assert_eq!(
            l[0],
            Line::SummaryHead {
                age_min: 60,
                stale: true
            }
        );
        assert_eq!(
            l[1..],
            [
                Line::Digest {
                    label: "moving",
                    body: "a: x  ·  b: y".into()
                },
                Line::Digest {
                    label: "stuck",
                    body: "c: z".into()
                }
            ]
        );
        let fresh = Overview {
            at: (NOW - 600) * 1000,
            summary: Some("- **One.** Two.\n\n- Three".into()),
            digest: None,
        };
        let l = digest_lines(&fresh, NOW);
        assert_eq!(
            l[0],
            Line::SummaryHead {
                age_min: 10,
                stale: false
            }
        );
        assert_eq!(l[1], Line::SummaryText("One".into()));
        assert_eq!(digest_lines(&Overview::default(), NOW), vec![]);
    }

    #[test]
    fn remote_both_shapes() {
        let today = r#"[{"sessionId":"s1","machine":"host-b","session":"x","state":"ask","active":1.5,"spoke":2.0,"named":true,"cwd":"/w","lastPrompt":"p","lastSaid":"s","pid":3}]"#;
        let r = parse_remote(today, NOW).unwrap();
        assert_eq!((r[0].state, r[0].named, r[0].spoke), (View::Ask, true, 2));
        let snap = Snapshot {
            schema_version: 1,
            machine: "host-b".into(),
            sessions: r.clone(),
        };
        assert_eq!(
            parse_remote(&serde_json::to_string(&snap).unwrap(), NOW).unwrap(),
            r
        );
    }

    #[test]
    fn progress_bar() {
        let m: serde_json::Value = serde_json::from_str(
            r#"{"mainline":[{"name":"a","state":"done"},{"name":"b","state":"active"},{"name":"c","state":"todo"}],"eta":"1h","etaBasis":"guess"}"#,
        )
        .unwrap();
        let p = progress_of(&m).unwrap();
        assert_eq!(p.bar, "▰▱▱ 1/3");
        assert_eq!(p.current.as_deref(), Some("● b"));
        assert_eq!(p.eta.as_deref(), Some("1h  (guess)"));
    }
}
