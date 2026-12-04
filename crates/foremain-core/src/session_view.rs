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
    /// A state this version does not know (a newer computer sent it). Shown
    /// as such with the stuck and stopped sessions; never fails the view.
    #[serde(other)]
    Unknown,
}

impl View {
    /// The mark shown before a session.
    pub fn mark(self) -> &'static str {
        match self {
            View::Ask => "◆",
            View::Busy => "●",
            View::Idle => "○",
            View::Limit => "⏸",
            View::Unknown => "?",
        }
    }

    /// The word used in tallies.
    pub fn word(self) -> &'static str {
        match self {
            View::Ask => "need you",
            View::Busy => "working",
            View::Idle => "waiting",
            View::Limit => "stopped",
            View::Unknown => "unknown",
        }
    }

    /// Every view in display order.
    pub const ALL: [View; 5] = [
        View::Ask,
        View::Busy,
        View::Limit,
        View::Unknown,
        View::Idle,
    ];

    /// The group it is shown in.
    pub fn group(self) -> Group {
        match self {
            View::Ask => Group::NeedsYou,
            View::Busy => Group::Working,
            View::Limit | View::Unknown => Group::Stopped,
            View::Idle => Group::Waiting,
        }
    }
}

/// The four groups of `top`, most important first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Group {
    /// Waiting on a question or a permission.
    NeedsYou,
    /// The model is working.
    Working,
    /// Stopped at a usage limit, or in a state this version cannot read.
    Stopped,
    /// Waiting for the person's next message.
    Waiting,
}

impl Group {
    /// Every group in display order.
    pub const ALL: [Group; 4] = [
        Group::NeedsYou,
        Group::Working,
        Group::Stopped,
        Group::Waiting,
    ];

    /// The heading.
    pub fn title(self) -> &'static str {
        match self {
            Group::NeedsYou => "NEEDS YOU",
            Group::Working => "WORKING",
            Group::Stopped => "STUCK OR STOPPED",
            Group::Waiting => "WAITING FOR YOUR NEXT MESSAGE",
        }
    }

    /// The mark shown in tallies.
    pub fn mark(self) -> &'static str {
        match self {
            Group::NeedsYou => "◆",
            Group::Working => "●",
            Group::Stopped => "⏸",
            Group::Waiting => "○",
        }
    }

    /// The word used in tallies.
    pub fn word(self) -> &'static str {
        match self {
            Group::NeedsYou => "need you",
            Group::Working => "working",
            Group::Stopped => "stopped",
            Group::Waiting => "waiting",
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
    /// The harness account it runs under (the config directory's name:
    /// `default`, or `<name>` for `~/.claude-acct-<name>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// Its terminal tab's name, when foremAIn or a person named the tab.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tab: Option<String>,
    /// Why it is stopped, when known: the account limit and its reset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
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
    /// Its CPU, memory and disk headroom, with each disk's forecast (30.8).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resources: Option<crate::peripheral_resources::Resources>,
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
    /// The harness's title for the session (Claude Code's `custom-title`,
    /// then its `ai-title`).
    pub title: Option<&'a str>,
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

/// The longest display name `top` shows (characters).
pub const NAME_MAX: usize = 36;

fn boilerplate_re() -> &'static Regex {
    static RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(concat!(
            r#"(?i)^[\s"'“”‘’`*>#-]*(?:"#,
            // "The operator's words, verbatim:", "User instruction:"
            r"(?:the\s+)?(?:operator|user|human|person)(?:['’]s)?\s+(?:own\s+)?(?:words|instructions?|request|message|prompt|ask)[^:]{0,24}:",
            // "Verbatim:", "Instruction:", "Task:"
            r"|(?:verbatim|instructions?|task|prompt|request|context)\s*:",
            // "TO session 9d2b...:", "From laptop session 6866 to the ...:"
            r"|(?:to|from)\s+(?:\w+\s+)?session\b[^:]{0,80}:",
            // "LEAD to gj-rerun:"
            r"|[A-Z][A-Z-]{1,12}\s+to\s+[\w.-]+\s*:",
            r#")[\s"'“”‘’`*]*"#
        ))
        .expect("static regex")
    })
}

/// A short title from a prompt: leading boilerplate ("The operator's words,
/// verbatim:", "TO session ...:") and quotes removed, then the first words up
/// to [`NAME_MAX`] characters, cut at a word boundary. Empty when nothing
/// readable is left.
pub fn title_from_prompt(prompt: &str) -> String {
    let mut t = one_line(prompt);
    // Tags (`<command-name>`, `<system-reminder>`) are not the person's words.
    if t.starts_with('<') {
        return String::new();
    }
    for _ in 0..3 {
        let next = boilerplate_re().replace(&t, "").into_owned();
        if next == t {
            break;
        }
        t = next;
    }
    let t = t.trim_matches(|c: char| c.is_whitespace() || "\"'“”‘’`*".contains(c));
    // The first clause reads as a title; a whole paragraph does not.
    let first = t
        .split(['.', '?', '!', ';', '\n'])
        .next()
        .unwrap_or("")
        .trim();
    let mut out = String::new();
    for w in first.split_whitespace() {
        let need = out.chars().count() + usize::from(!out.is_empty()) + w.chars().count();
        if need > NAME_MAX {
            if out.is_empty() {
                clip(w, NAME_MAX - 1).clone_into(&mut out);
                out.push('…');
            } else {
                out.push('…');
            }
            break;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(w);
    }
    let out = out.trim_end_matches([',', ':', ' ', '-', '—']).to_owned();
    let mut c = out.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => out,
    }
}

fn shorten(s: &str) -> String {
    let s = one_line(s);
    if s.chars().count() <= NAME_MAX {
        s
    } else {
        format!("{}…", clip(&s, NAME_MAX - 1).trim_end())
    }
}

/// The display name, and whether a person chose it. First match wins:
///
/// 1. the recorded tab name (a person chose it);
/// 2. a harness name a person set;
/// 3. the track: the worktree the session runs in;
/// 4. the harness's own title for the session;
/// 5. a harness name that is not an automatic `<word>-<2 hex>` name;
/// 6. a title derived from the last prompt ([`title_from_prompt`]);
/// 7. the folder.
///
/// Never a raw prompt: a long prompt becomes its first clause, boilerplate
/// removed, cut at [`NAME_MAX`].
pub fn label(f: &LabelFacts) -> (String, bool) {
    if let Some(t) = f.tab_name.filter(|t| !t.trim().is_empty()) {
        return (shorten(t), true);
    }
    let auto_name = f
        .name
        .filter(|n| !n.is_empty() && derived_name_re().is_match(n));
    if f.name_from_user
        && let Some(n) = f.name.filter(|n| !n.trim().is_empty())
    {
        return (shorten(n), true);
    }
    if let Some(w) = worktree_of(f.cwd) {
        return (shorten(w), false);
    }
    if let Some(t) = f.title.filter(|t| !t.trim().is_empty()) {
        return (shorten(t), false);
    }
    if let Some(n) = f
        .name
        .filter(|n| !n.trim().is_empty() && auto_name.is_none())
    {
        return (shorten(n), false);
    }
    let p = title_from_prompt(f.last_prompt);
    if !p.is_empty() {
        return (p, false);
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
    /// A group heading with its count.
    Group {
        /// Which group.
        group: Group,
        /// Sessions in it (folded ones included).
        count: usize,
    },
    /// One session.
    Session {
        /// Index into the rows.
        row: usize,
        /// Position among selectable sessions.
        index: usize,
        /// What it is doing or asking, one line.
        what: String,
        /// Progress text from the work map.
        progress: String,
    },
    /// Several stopped sessions on one account, folded into one line.
    Batch {
        /// Computer.
        machine: String,
        /// The account, when known.
        account: Option<String>,
        /// Why they stopped.
        note: String,
        /// Their names.
        names: Vec<String>,
    },
    /// A detail line under an opened session.
    Detail {
        /// Kind of detail.
        kind: DetailKind,
        /// Text.
        text: String,
    },
    /// The folded quiet sessions, counted per project.
    Quiet {
        /// How many.
        count: usize,
        /// Project and count, largest first.
        projects: Vec<(String, usize)>,
    },
}

/// Kinds of detail lines, for styling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetailKind {
    /// Work map steps and ETA.
    Steps,
    /// The last prompt.
    Asked,
    /// The last reply.
    Replied,
    /// Directory, harness, account and id.
    Where,
}

/// What "quiet" means, shown beside the folded count.
pub const QUIET_NOTE: &str = "no question or reply for 30 min";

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

/// A digest item's session name, short: `project · <prompt…>` keeps the
/// project and a title from the prompt part; anything else is shortened.
pub fn digest_name(s: &str) -> String {
    let s = s.trim().trim_end_matches('…').trim();
    let out = match s.split_once(" · ") {
        Some((p, rest)) => {
            let lower = rest.to_ascii_lowercase();
            let hex = rest.len() >= 6 && rest.chars().all(|c| c.is_ascii_hexdigit());
            // A cut-off "The operator's words, verba…" or a bare session id
            // says nothing: the project alone.
            let boiler = [
                "the operator",
                "operator's",
                "the user",
                "user's",
                "verbatim",
            ]
            .iter()
            .any(|b| lower.starts_with(b));
            let t = if hex || boiler {
                String::new()
            } else {
                title_from_prompt(rest)
            };
            if t.is_empty() {
                p.to_owned()
            } else {
                format!("{p} · {t}")
            }
        }
        None => s.to_owned(),
    };
    if out.chars().count() > 28 {
        format!("{}…", clip(&out, 27).trim_end())
    } else {
        out
    }
}

/// A job row that stands for failed jobs that failed the same way (design
/// 23.18) says, first: `same failure x<N> · <the failure line> · jobs <a, b>`.
pub const SAME_FAILURE: &str = "same failure x";

/// The summary's stuck items for job rows that stand for failed jobs that
/// failed the same way: `(name, what)`, one per such row.
pub fn repeat_failures(rows: &[Row]) -> Vec<(String, String)> {
    rows.iter()
        .filter(|r| r.harness == "job" && r.last_said.starts_with(SAME_FAILURE))
        .map(|r| {
            (
                format!("{} {}", r.machine, r.label),
                clip(&r.last_said, 160).to_owned(),
            )
        })
        .collect()
}

/// [`digest_lines`], with `extra` (name, what) items added to the stuck line:
/// the stuck list carries what the rows themselves show stuck, such as jobs
/// that keep failing the same way, also when there is no summary.
pub fn digest_lines_with(ov: &Overview, now: i64, extra: &[(String, String)]) -> Vec<Line> {
    let mut out = digest_lines(ov, now);
    if extra.is_empty() {
        return out;
    }
    let more = extra
        .iter()
        .map(|(n, w)| format!("{n}: {w}"))
        .collect::<Vec<_>>()
        .join("  ·  ");
    if let Some(Line::Digest { body, .. }) = out
        .iter_mut()
        .find(|l| matches!(l, Line::Digest { label: "stuck", .. }))
    {
        body.push_str("  ·  ");
        body.push_str(&more);
        return out;
    }
    let at = out
        .iter()
        .position(|l| {
            matches!(
                l,
                Line::Digest {
                    label: "duplicated",
                    ..
                }
            )
        })
        .unwrap_or(out.len());
    out.insert(
        at,
        Line::Digest {
            label: "stuck",
            body: more,
        },
    );
    out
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
                    format!("{}: {}", digest_name(f("session")), f("what"))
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

/// Sort rows the way the session list shows them, flat: group by group in
/// [`Group::ALL`] order (needs-you first, then working, stopped, idle);
/// longest-waiting first among those that need the person, most recent
/// first elsewhere. The phone page lists sessions in this order.
pub fn list_order(rows: &mut [Row]) {
    rows.sort_by_key(|r| {
        let g = r.state.group();
        let rank = Group::ALL
            .iter()
            .position(|x| *x == g)
            .unwrap_or(Group::ALL.len());
        let when = if g == Group::NeedsYou {
            spoke_of(r)
        } else {
            -spoke_of(r)
        };
        (rank, when, key(r))
    });
}

/// True when `r` folds into the quiet count unless the person shows
/// everything: an unnamed session waiting for a message with no question or
/// reply for [`QUIET_FOLD_SECS`].
pub fn folds(r: &Row, now: i64) -> bool {
    !r.named && r.state == View::Idle && now - spoke_of(r) > QUIET_FOLD_SECS
}

/// The first sentence of `s`, whitespace collapsed.
pub fn first_sentence(s: &str) -> String {
    let t = one_line(s);
    let t = t.trim_start_matches(|c: char| c == '#' || c == '*' || c == '-' || c.is_whitespace());
    let mut end = t.len();
    for (i, c) in t.char_indices() {
        if matches!(c, '.' | '?' | '!') && t[i + c.len_utf8()..].starts_with(' ') && i > 12 {
            end = i + c.len_utf8();
            break;
        }
    }
    t[..end].replace("**", "").replace('`', "")
}

/// What a session is doing or asking, as one line: the question it waits on,
/// its current work-map step or latest reply, or why it stopped.
pub fn what_of(r: &Row, progress: Option<&Progress>) -> String {
    let said = first_sentence(&r.last_said);
    match r.state {
        View::Ask => match r.waiting_for.as_deref().filter(|w| !w.trim().is_empty()) {
            Some(w) => format!("asks: {}", one_line(w)),
            None if !said.is_empty() => format!("asks: {said}"),
            None => "asks for a decision or a permission".into(),
        },
        View::Busy => match progress.and_then(|p| p.current.as_ref()) {
            Some(c) => format!("step {c}"),
            None if !said.is_empty() => said,
            None => format!("working on: {}", title_from_prompt(&r.last_prompt)),
        },
        View::Limit => r
            .note
            .clone()
            .unwrap_or_else(|| "stopped at a usage limit".into()),
        View::Unknown => "state not readable by this version of foremain".into(),
        View::Idle if said.is_empty() => "no reply yet".into(),
        View::Idle => said,
    }
}

/// Column widths for the session lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Columns {
    /// Computer.
    pub machine: usize,
    /// Project; 0 hides it.
    pub project: usize,
    /// Name.
    pub name: usize,
    /// Account; 0 hides it.
    pub account: usize,
    /// What it is doing.
    pub what: usize,
    /// The ten-minute activity strip is shown.
    pub spark: bool,
}

/// Width of the age column.
pub const AGE_W: usize = 5;
/// Width of the activity strip.
pub const SPARK_W: usize = 10;

/// Column widths that fit `width`: computer and project sized to the
/// longest shown value (capped), the name to the longest (capped at
/// [`NAME_MAX`]), what the session is doing takes the rest. Narrow screens
/// drop the activity strip, then the project, then shrink the name.
pub fn columns(rows: &[Row], shown: &[usize], width: usize) -> Columns {
    let len = |f: &dyn Fn(&Row) -> usize, cap: usize, min: usize| {
        shown
            .iter()
            .map(|i| f(&rows[*i]))
            .max()
            .unwrap_or(min)
            .clamp(min, cap)
    };
    let machine = len(&|r| r.machine.chars().count(), 12, 4);
    let mut project = len(
        &|r| project(&r.cwd, r.repo.as_deref()).chars().count(),
        16,
        4,
    );
    let mut name = len(&|r| r.label.chars().count(), NAME_MAX, 8);
    // An account column only when one computer has more than one account.
    let mut per: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for i in shown {
        if let Some(a) = rows[*i].account.as_deref() {
            per.entry(rows[*i].machine.as_str()).or_default().insert(a);
        }
    }
    let account = if per.values().any(|s| s.len() > 1) {
        len(
            &|r| r.account.as_deref().map_or(0, |a| a.chars().count()),
            12,
            4,
        )
    } else {
        0
    };
    let mut spark = width >= 120;
    let fixed = |project: usize, name: usize, spark: bool| {
        4 + machine
            + 2
            + if project > 0 { project + 2 } else { 0 }
            + name
            + 2
            + if account > 0 { account + 2 } else { 0 }
            + 2
            + AGE_W
            + if spark { SPARK_W + 2 } else { 0 }
    };
    if width.saturating_sub(fixed(project, name, spark)) < 24 {
        spark = false;
    }
    if width.saturating_sub(fixed(project, name, spark)) < 24 {
        project = 0;
    }
    while width.saturating_sub(fixed(project, name, spark)) < 24 && name > 16 {
        name -= 1;
    }
    Columns {
        machine,
        project,
        name,
        account,
        what: width.saturating_sub(fixed(project, name, spark)).max(10),
        spark,
    }
}

/// Lay out every line of the session list: one heading per non-empty group
/// in [`Group::ALL`] order, its sessions one line each, opened sessions with
/// their detail. Unnamed quiet sessions fold into one count; stopped
/// sessions sharing an account and reason fold into one line. `progress`
/// maps `machine/session_id` to work-map progress.
#[allow(clippy::too_many_lines)]
pub fn layout(
    rows: &[Row],
    opts: &ViewOpts,
    now: i64,
    progress: &BTreeMap<String, Progress>,
    width: usize,
) -> Vec<Line> {
    let pool: Vec<usize> = (0..rows.len())
        .filter(|i| opts.only.as_ref().is_none_or(|m| &rows[*i].machine == m))
        .collect();
    let mut out = Vec::new();
    let mut index = 0;
    let room = width.saturating_sub(16).max(20);
    for g in Group::ALL {
        let mut xs: Vec<usize> = pool
            .iter()
            .copied()
            .filter(|i| rows[*i].state.group() == g)
            .collect();
        if xs.is_empty() {
            continue;
        }
        match g {
            // Longest waiting first.
            Group::NeedsYou => xs.sort_by_key(|i| (spoke_of(&rows[*i]), key(&rows[*i]))),
            Group::Stopped => xs.sort_by_key(|i| {
                let r = &rows[*i];
                (
                    r.machine.clone(),
                    r.account.clone(),
                    r.note.clone(),
                    -spoke_of(r),
                )
            }),
            _ => xs.sort_by_key(|i| (-spoke_of(&rows[*i]), key(&rows[*i]))),
        }
        out.push(Line::Blank);
        out.push(Line::Group {
            group: g,
            count: xs.len(),
        });
        // Stopped sessions on one account with one reason: one line.
        let mut batched: BTreeSet<usize> = BTreeSet::new();
        if g == Group::Stopped && !opts.show_all {
            let mut by: BTreeMap<(String, Option<String>, String), Vec<usize>> = BTreeMap::new();
            for i in &xs {
                let r = &rows[*i];
                if r.state == View::Limit && !r.named {
                    by.entry((r.machine.clone(), r.account.clone(), what_of(r, None)))
                        .or_default()
                        .push(*i);
                }
            }
            for ((machine, account, note), v) in by {
                if v.len() > 1 {
                    batched.extend(v.iter().copied());
                    out.push(Line::Batch {
                        machine,
                        account,
                        note,
                        names: v.iter().map(|i| rows[*i].label.clone()).collect(),
                    });
                }
            }
        }
        let mut quiet: BTreeMap<String, usize> = BTreeMap::new();
        for i in xs {
            let r = &rows[i];
            if batched.contains(&i) {
                continue;
            }
            if !opts.show_all && folds(r, now) {
                *quiet.entry(project(&r.cwd, r.repo.as_deref())).or_default() += 1;
                continue;
            }
            let k = key(r);
            let prog = progress.get(&k);
            out.push(Line::Session {
                row: i,
                index,
                what: what_of(r, prog),
                progress: prog.map_or_else(String::new, |p| p.bar.clone()),
            });
            index += 1;
            if opts.opened.contains(&k) {
                let d = |kind, text: String| Line::Detail { kind, text };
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
                let mut wh = format!("{}  ·  {}", r.cwd, r.harness);
                if let Some(a) = &r.account {
                    wh.push_str(&format!("  ·  account {a}"));
                }
                if let Some(t) = &r.tab {
                    wh.push_str(&format!("  ·  tab \"{t}\""));
                }
                wh.push_str(&format!("  ·  {}", r.session_id));
                out.push(d(DetailKind::Where, wh));
            }
        }
        if !quiet.is_empty() {
            let mut projects: Vec<(String, usize)> = quiet.into_iter().collect();
            projects.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            out.push(Line::Quiet {
                count: projects.iter().map(|p| p.1).sum(),
                projects,
            });
        }
    }
    out
}

/// One harness account's limit state, as `top` reconciles sessions with it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AccountState {
    /// The account's current usage was read recently.
    pub known: bool,
    /// The limit that is used up, with its reset: `week 100% · resets ...`.
    pub maxed: Option<String>,
}

/// Limit state comes from the account's current usage, not from transcript
/// text (#97 row 8). For each session whose account's usage is known: a used
/// up limit stops it (unless it is working); no used up limit clears a stop
/// read from an old transcript line. `accounts` is keyed by
/// (`machine`, `account`).
pub fn reconcile_limits(rows: &mut [Row], accounts: &BTreeMap<(String, String), AccountState>) {
    for r in rows {
        let Some(a) = r
            .account
            .as_ref()
            .and_then(|a| accounts.get(&(r.machine.clone(), a.clone())))
            .filter(|a| a.known)
        else {
            continue;
        };
        match &a.maxed {
            Some(why) if r.state != View::Busy => {
                r.state = View::Limit;
                r.note = Some(format!(
                    "account {}: {why}",
                    r.account.as_deref().unwrap_or("?")
                ));
            }
            None if r.state == View::Limit => {
                r.state = View::Idle;
                r.note = None;
            }
            _ => {}
        }
    }
}

/// Counts per group, every group present, in display order.
pub fn tally(rows: &[Row]) -> Vec<(Group, usize)> {
    Group::ALL
        .iter()
        .map(|g| (*g, rows.iter().filter(|r| r.state.group() == *g).count()))
        .collect()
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
            "idle" | "" => View::Idle,
            _ => View::Unknown,
        };
        let sid = s("sessionId");
        if sid.is_empty() {
            continue;
        }
        let _ = now;
        // session-top named an unnamed session after its prompt's first 60
        // characters; derive a short title instead.
        let mut label = s("session");
        let prompt = s("lastPrompt");
        if !prompt.is_empty() && prompt.starts_with(label.trim_end()) {
            let t = title_from_prompt(&prompt);
            if !t.is_empty() {
                label = t;
            }
        }
        out.push(Row {
            machine: s("machine"),
            harness: "claude-code".into(),
            session_id: sid,
            label,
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
            account: Some(s("account")).filter(|a| !a.is_empty() && a != "-"),
            tab: None,
            note: None,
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
            account: None,
            tab: None,
            note: None,
        }
    }

    #[test]
    fn list_order_puts_waiting_first_longest_waiting_first() {
        let mut rows = vec![
            row("idle-new", View::Idle, 10, true),
            row("busy-old", View::Busy, 500, true),
            row("ask-new", View::Ask, 30, true),
            row("busy-new", View::Busy, 20, true),
            row("ask-old", View::Ask, 900, true),
        ];
        list_order(&mut rows);
        let ids: Vec<&str> = rows.iter().map(|r| r.session_id.as_str()).collect();
        assert_eq!(
            ids,
            ["ask-old", "ask-new", "busy-new", "busy-old", "idle-new"]
        );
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
            title: None,
            cwd: "/srv/src/example.com/acme/widgets/.claude/worktrees/fix-login",
            last_prompt: "",
        };
        assert_eq!(label(&f), ("fix-login".into(), false), "the track");
        assert_eq!(
            label(&LabelFacts {
                tab_name: Some("api"),
                ..f
            }),
            ("api".into(), true)
        );
        assert_eq!(
            label(&LabelFacts {
                name_from_user: true,
                ..f
            }),
            ("widgets-3f".into(), true)
        );
        let plain = LabelFacts {
            cwd: "/srv/x/gadgets",
            ..f
        };
        assert_eq!(
            label(&LabelFacts {
                title: Some("Parser rewrite for the widget DSL"),
                last_prompt: "fix the build",
                ..plain
            }),
            ("Parser rewrite for the widget DSL".into(), false),
            "the harness title before the prompt"
        );
        assert_eq!(
            label(&LabelFacts {
                name: Some("release prep"),
                ..plain
            }),
            ("release prep".into(), false)
        );
        assert_eq!(
            label(&LabelFacts {
                last_prompt: "fix the build",
                ..plain
            }),
            ("Fix the build".into(), false),
            "the automatic <repo>-<hex> name is never shown"
        );
        assert_eq!(label(&plain), ("gadgets".into(), false));
    }

    #[test]
    fn titles_from_prompts_drop_boilerplate_and_stay_short() {
        let cases = [
            (
                "The operator's words, verbatim: \"top is looking better but it needs some love ... the formatting could be better\"",
                "Top is looking better but it needs…",
            ),
            (
                "The operator's instruction, verbatim: fix the login redirect. Then run the tests.",
                "Fix the login redirect",
            ),
            (
                "TO session 9d2b377b-c172-4453-8a3b-e012beb42534: REQUEUE the widget build",
                "REQUEUE the widget build",
            ),
            (
                "LEAD to gj-rerun: right, the driver was silent",
                "Right, the driver was silent",
            ),
            ("<command-name>/clear</command-name>", ""),
            ("   ", ""),
        ];
        for (prompt, want) in cases {
            let got = title_from_prompt(prompt);
            assert_eq!(got, want, "{prompt}");
            assert!(got.chars().count() <= NAME_MAX, "{got}");
        }
        let long = "x".repeat(80);
        assert_eq!(title_from_prompt(&long).chars().count(), NAME_MAX);
        assert_eq!(
            label(&LabelFacts {
                tab_name: Some(&"t".repeat(60)),
                ..LabelFacts::default()
            })
            .0
            .chars()
            .count(),
            NAME_MAX
        );
    }

    #[test]
    fn unknown_states_degrade_instead_of_failing() {
        let snap = r#"{"schema_version":1,"machine":"host-b","sessions":[{"machine":"host-b","harness":"claude-code","session_id":"s1","label":"a","state":"compacting","named":false,"cwd":"/x","active":1,"spoke":1}]}"#;
        let rows = parse_remote(snap, NOW).unwrap();
        assert_eq!(rows[0].state, View::Unknown);
        assert_eq!(rows[0].state.group(), Group::Stopped);
        let legacy = r#"[{"sessionId":"s2","session":"b","state":"thinking","machine":"host-b","account":"-"}]"#;
        let rows = parse_remote(legacy, NOW).unwrap();
        assert_eq!(rows[0].state, View::Unknown);
        assert_eq!(rows[0].account, None, "a dash is no account");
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

    fn sessions_of(lines: &[Line], rows: &[Row]) -> Vec<String> {
        lines
            .iter()
            .filter_map(|l| match l {
                Line::Session { row, .. } => Some(rows[*row].session_id.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn layout_groups_by_state_across_computers() {
        let mut rows = vec![
            row("idle-old", View::Idle, 7200, false),
            row("asking-new", View::Ask, 60, false),
            row("asking-old", View::Ask, 5000, false),
            row("named-old", View::Idle, 7200, true),
            row("busy", View::Busy, 5, false),
            row("recent", View::Idle, 600, false),
        ];
        let mut b = row("remote", View::Busy, 1, false);
        b.machine = "host-b".into();
        b.cwd = "/opt/gadgets".into();
        rows.push(b);
        let lines = layout(&rows, &ViewOpts::default(), NOW, &BTreeMap::new(), 120);
        assert_eq!(
            sessions_of(&lines, &rows),
            [
                "asking-old",
                "asking-new",
                "remote",
                "busy",
                "recent",
                "named-old"
            ],
            "needs you (longest waiting first), working, waiting; computers mixed"
        );
        let groups: Vec<Group> = lines
            .iter()
            .filter_map(|l| match l {
                Line::Group { group, .. } => Some(*group),
                _ => None,
            })
            .collect();
        assert_eq!(groups, [Group::NeedsYou, Group::Working, Group::Waiting]);
        assert!(lines.contains(&Line::Quiet {
            count: 1,
            projects: vec![("widgets".into(), 1)]
        }));
        assert!(
            !lines.iter().any(|l| matches!(l, Line::Detail { .. })),
            "one line per session until opened"
        );
        let mut o = ViewOpts {
            show_all: true,
            ..ViewOpts::default()
        };
        o.opened.insert("host-a/idle-old".into());
        let lines = layout(&rows, &o, NOW, &BTreeMap::new(), 120);
        assert!(lines.iter().any(|l| matches!(
            l,
            Line::Detail {
                kind: DetailKind::Where,
                ..
            }
        )));
        assert!(!lines.iter().any(|l| matches!(l, Line::Quiet { .. })));
        let o = ViewOpts {
            only: Some("host-b".into()),
            ..ViewOpts::default()
        };
        assert_eq!(
            sessions_of(&layout(&rows, &o, NOW, &BTreeMap::new(), 120), &rows),
            ["remote"]
        );
    }

    #[test]
    fn stopped_sessions_on_one_account_fold_into_one_line() {
        let mut rows: Vec<Row> = (0..3)
            .map(|i| {
                let mut r = row(&format!("w{i}"), View::Limit, 900, false);
                r.account = Some("team".into());
                r.note = Some("account team: week 100% · resets Dec 4".into());
                r
            })
            .collect();
        let mut odd = row("other", View::Unknown, 30, false);
        odd.machine = "host-b".into();
        rows.push(odd);
        let lines = layout(&rows, &ViewOpts::default(), NOW, &BTreeMap::new(), 120);
        assert!(lines.contains(&Line::Batch {
            machine: "host-a".into(),
            account: Some("team".into()),
            note: "account team: week 100% · resets Dec 4".into(),
            names: vec!["w0".into(), "w1".into(), "w2".into()],
        }));
        assert_eq!(sessions_of(&lines, &rows), ["other"]);
    }

    #[test]
    fn limits_follow_current_account_usage() {
        let mut rows = vec![
            row("old-notice", View::Limit, 9000, false),
            row("idle", View::Idle, 60, false),
            row("busy", View::Busy, 5, false),
            row("no-account", View::Limit, 60, false),
        ];
        for r in &mut rows[..3] {
            r.account = Some("team".into());
        }
        let mut acc = BTreeMap::new();
        acc.insert(
            ("host-a".into(), "team".into()),
            AccountState {
                known: true,
                maxed: None,
            },
        );
        reconcile_limits(&mut rows, &acc);
        assert_eq!(
            rows[0].state,
            View::Idle,
            "an old notice no longer stops it"
        );
        assert_eq!(
            rows[3].state,
            View::Limit,
            "unknown account: transcript stands"
        );
        acc.insert(
            ("host-a".into(), "team".into()),
            AccountState {
                known: true,
                maxed: Some("week 100% · resets Dec 4".into()),
            },
        );
        reconcile_limits(&mut rows, &acc);
        assert_eq!(rows[1].state, View::Limit);
        assert_eq!(
            rows[1].note.as_deref(),
            Some("account team: week 100% · resets Dec 4")
        );
        assert_eq!(rows[2].state, View::Busy, "a working session is working");
    }

    #[test]
    fn columns_fit_the_width() {
        let mut rows = vec![
            row("a", View::Busy, 5, false),
            row("b", View::Idle, 5, false),
        ];
        rows[0].label = "A fairly long session name here".into();
        let shown = [0, 1];
        let c = columns(&rows, &shown, 140);
        assert!(c.spark && c.project > 0 && c.account == 0);
        assert_eq!(c.name, rows[0].label.chars().count());
        let c = columns(&rows, &shown, 70);
        assert!(!c.spark && c.what >= 10);
        rows[1].account = Some("x".into());
        rows[0].account = Some("y".into());
        assert!(columns(&rows, &shown, 140).account > 0);
    }

    #[test]
    fn what_a_session_is_doing() {
        let mut r = row("a", View::Ask, 5, false);
        r.last_said = "Shall I push the branch? It has two commits.".into();
        assert_eq!(what_of(&r, None), "asks: Shall I push the branch?");
        r.waiting_for = Some("approve Bash: git push".into());
        assert_eq!(what_of(&r, None), "asks: approve Bash: git push");
        r.state = View::Busy;
        let p = Progress {
            current: Some("● write tests".into()),
            ..Progress::default()
        };
        assert_eq!(what_of(&r, Some(&p)), "step ● write tests");
        r.state = View::Limit;
        assert_eq!(what_of(&r, None), "stopped at a usage limit");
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
    fn stuck_list_carries_jobs_that_fail_the_same_way() {
        let job = |label: &str, said: &str| Row {
            machine: "runner".into(),
            harness: "job".into(),
            label: label.into(),
            last_said: said.into(),
            ..row("x", View::Idle, 0, true)
        };
        let rows = [
            job(
                "job a +1",
                "same failure x2 · test t ... FAILED · jobs a, b",
            ),
            job("job c", "FAILED exit 1 · boom"),
        ];
        let extra = repeat_failures(&rows);
        assert_eq!(
            extra,
            [(
                "runner job a +1".to_owned(),
                "same failure x2 · test t ... FAILED · jobs a, b".to_owned()
            )]
        );
        // Added to the stuck line the summary has.
        let ov: Overview = serde_json::from_str(
            r#"{"at":1799996400000,"digest":{"stuck":[{"session":"c","what":"z"}],"dupes":[{"session":"d","what":"e"}]}}"#,
        )
        .unwrap();
        let l = digest_lines_with(&ov, NOW, &extra);
        assert_eq!(
            l[1],
            Line::Digest {
                label: "stuck",
                body: "c: z  ·  runner job a +1: same failure x2 · test t ... FAILED · jobs a, b"
                    .into()
            }
        );
        // A summary with no stuck line gets one, before duplicated.
        let ov: Overview = serde_json::from_str(
            r#"{"at":1799996400000,"digest":{"moving":[{"session":"a","what":"x"}],"dupes":[{"session":"d","what":"e"}]}}"#,
        )
        .unwrap();
        let l = digest_lines_with(&ov, NOW, &extra);
        assert!(matches!(l[2], Line::Digest { label: "stuck", .. }), "{l:?}");
        assert!(
            matches!(
                l[3],
                Line::Digest {
                    label: "duplicated",
                    ..
                }
            ),
            "{l:?}"
        );
        // No summary at all: the stuck line alone.
        let l = digest_lines_with(&Overview::default(), NOW, &extra);
        assert_eq!(l.len(), 1);
        assert!(matches!(l[0], Line::Digest { label: "stuck", .. }));
        // Nothing to add: the summary as it was.
        assert_eq!(digest_lines_with(&Overview::default(), NOW, &[]), vec![]);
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
            resources: None,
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
