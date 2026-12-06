//! The audit result: its data (`audit.v2`, design 35.8) and the terminal form.

use serde::Serialize;

use super::findings::{Code, Finding, Habit};
use super::fmt::{count, hours, money, pl, share, short_day, tokens};
use super::rules::{KEYS, META, Measured};
use crate::usage::Activity;

/// One receipt line.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Line {
    /// Category key.
    pub key: &'static str,
    /// Label.
    pub label: &'static str,
    /// How many times.
    pub count: u64,
    /// What the count counts.
    pub unit: &'static str,
    /// Seconds.
    pub seconds: i64,
    /// Dollars at API rates.
    pub usd: f64,
    /// The foremAIn piece that removes it.
    pub fix: &'static str,
    /// That piece's status.
    pub fix_status: &'static str,
    /// `destructive`: attempts foremAIn already refused.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refused: Option<u64>,
    /// `limit-wait`: stops not yet resumed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub open: Option<u64>,
}

/// A harness that was read.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Read {
    /// Harness.
    pub name: &'static str,
    /// Session files opened.
    pub files: u64,
    /// Sessions with events in the window.
    pub sessions: u64,
}

/// A harness that was not.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Skipped {
    /// Harness.
    pub name: &'static str,
    /// Why.
    pub reason: String,
}

/// Totals of a window.
#[derive(Debug, Clone, Copy, Serialize, PartialEq)]
pub struct Totals {
    /// Wasted seconds.
    pub seconds: i64,
    /// Wasted dollars.
    pub usd: f64,
}

/// The previous window's totals and where they came from.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Previous {
    /// Its totals.
    #[serde(flatten)]
    pub totals: Totals,
    /// `logs` or `history`.
    pub from: &'static str,
    /// The work share of weighted tokens, when known (history lines from
    /// before `audit.v2` do not carry it).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub work_share: Option<f64>,
}

/// Where the weighted tokens went, by the activity classes of design 24.5.
#[derive(Debug, Clone, Copy, Serialize, PartialEq)]
pub struct Split {
    /// All weighted tokens.
    pub weighted: f64,
    /// Their dollars at API rates.
    pub usd: f64,
    /// Share of edit, read and build-test calls.
    pub work: f64,
    /// Share of wait, ci-poll, git-pr, messaging, status and tooling calls.
    pub overhead: f64,
    /// Share of the rest: remote and unclassified shell commands, and calls
    /// whose activity is not known.
    pub other: f64,
}

/// The split of a measured window.
pub fn split(m: &Measured) -> Split {
    let all = m.tokens.all.weighted;
    let (mut work, mut overhead) = (0.0, 0.0);
    for (k, b) in &m.tokens.by_activity {
        if Activity::is_work(k) {
            work += b.weighted;
        } else if Activity::is_overhead(k) {
            overhead += b.weighted;
        }
    }
    let s = |x: f64| if all > 0.0 { x / all } else { 0.0 };
    Split {
        weighted: all,
        usd: m.tokens.all.usd,
        work: s(work),
        overhead: s(overhead),
        other: if all > 0.0 {
            (1.0 - s(work) - s(overhead)).max(0.0)
        } else {
            0.0
        },
    }
}

/// The window.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Window {
    /// Start, RFC 3339.
    pub since: String,
    /// End, RFC 3339.
    pub until: String,
    /// Length in days.
    pub days: i64,
}

/// The whole receipt, as `--json` prints it.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Receipt {
    /// `audit.v2`.
    pub schema: &'static str,
    /// foremAIn version.
    pub version: &'static str,
    /// The window.
    pub window: Window,
    /// Harnesses read.
    pub harnesses: Vec<Read>,
    /// Harnesses found and not read, or not found.
    pub skipped: Vec<Skipped>,
    /// Sessions with an event in the window.
    pub sessions: u64,
    /// Model calls.
    pub model_calls: u64,
    /// Calls with a price.
    pub priced_calls: u64,
    /// Dollars of all priced calls at API rates.
    pub spend_usd: f64,
    /// `api-equivalent` (a subscription sign-in is present) or `api`.
    pub billing: &'static str,
    /// The date the price table was read.
    pub prices_read_on: &'static str,
    /// Where the weighted tokens went.
    pub tokens: Split,
    /// The measured sources of waste, largest share first.
    pub findings: Vec<Finding>,
    /// Lines the agents added, when any.
    pub code: Option<Code>,
    /// Habits counted, in a fixed order.
    pub habits: Vec<Habit>,
    /// One line per category.
    pub categories: Vec<Line>,
    /// Wasted totals.
    pub wasted: Totals,
    /// The previous window, when known.
    pub previous: Option<Previous>,
    /// Calls over the context budget, by session role, largest first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub over_budget_by_role: Vec<crate::sessions::budget::RoleLoad>,
}

/// Wasted totals of a measured window.
pub fn totals(m: &Measured) -> Totals {
    Totals {
        seconds: m.tallies.iter().map(|t| t.secs).sum(),
        usd: m.tallies.iter().map(|t| t.money).sum(),
    }
}

/// The receipt's lines.
pub fn lines(m: &Measured) -> Vec<Line> {
    KEYS.iter()
        .enumerate()
        .map(|(i, k)| {
            let t = &m.tallies[i];
            let meta = META[i];
            Line {
                key: k,
                label: meta.label,
                count: t.count,
                unit: meta.unit,
                seconds: t.secs,
                usd: t.money,
                fix: meta.fix,
                fix_status: meta.status,
                refused: (*k == "destructive").then_some(t.refused),
                open: (*k == "limit-wait").then_some(t.open),
            }
        })
        .collect()
}

/// Terminal styles; all empty when colour is off.
#[derive(Debug, Clone, Copy)]
pub struct Style {
    bold: &'static str,
    dim: &'static str,
    accent: &'static str,
    reset: &'static str,
}

impl Style {
    /// Colour on or off.
    pub fn new(color: bool) -> Self {
        if color {
            Self {
                bold: "\x1b[1m",
                dim: "\x1b[2m",
                accent: "\x1b[1;32m",
                reset: "\x1b[0m",
            }
        } else {
            Self {
                bold: "",
                dim: "",
                accent: "",
                reset: "",
            }
        }
    }
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// `27 Nov – 4 Dec 2026` from two RFC 3339 times.
pub fn span_text(since: &str, until: &str) -> String {
    let part = |s: &str| -> (i64, i64, i64) {
        let y = s.get(0..4).and_then(|x| x.parse().ok()).unwrap_or(0);
        let m = s.get(5..7).and_then(|x| x.parse().ok()).unwrap_or(1);
        let d = s.get(8..10).and_then(|x| x.parse().ok()).unwrap_or(1);
        (y, m, d)
    };
    let (y1, m1, d1) = part(since);
    let (y2, m2, d2) = part(until);
    let mon = |m: i64| MONTHS[usize::try_from(m - 1).unwrap_or(0).min(11)];
    if y1 == y2 {
        format!("{d1} {} – {d2} {} {y2}", mon(m1), mon(m2))
    } else {
        format!("{d1} {} {y1} – {d2} {} {y2}", mon(m1), mon(m2))
    }
}

fn dots(label: &str, width: usize) -> String {
    let n = label.chars().count();
    if n + 2 >= width {
        return format!("{label} ");
    }
    format!("{label} {}", ".".repeat(width - n - 1))
}

/// A finding's size: `35% of tokens · $1,817` or `7h 48m of agent time (2%)`.
pub fn size_text(f: &Finding, api: &str) -> String {
    if f.measure == "tokens" {
        if f.usd >= 0.005 {
            format!("{} of tokens · {} {api}", share(f.share), money(f.usd))
        } else {
            format!("{} of tokens", share(f.share))
        }
    } else {
        format!(
            "{} of agent time ({})",
            hours(f.amount as i64),
            share(f.share)
        )
    }
}

/// How many findings the receipt leads with.
pub const LEAD: usize = 3;

fn push_wrapped(o: &mut String, text: &str, indent: usize, inner: usize, pre: &str, post: &str) {
    let pad = " ".repeat(indent);
    for chunk in wrap(text, inner.saturating_sub(indent)) {
        o.push_str(&format!("  {pad}{pre}{chunk}{post}\n"));
    }
}

/// The terminal output. `width` is the terminal's columns.
#[allow(clippy::too_many_lines, clippy::many_single_char_names)]
pub fn terminal(r: &Receipt, width: usize, st: Style) -> String {
    let w = width.clamp(40, 72);
    let inner = w - 2;
    let mut o = String::new();
    let rule = |c: char| format!("  {}\n", c.to_string().repeat(inner));
    let api = if r.billing == "api-equivalent" {
        "API-equiv."
    } else {
        "at API rates"
    };
    let title = "FOREMAIN AUDIT";
    let when = span_text(&r.window.since, &r.window.until);
    if title.len() + when.chars().count() < inner {
        let pad = inner - title.len() - when.chars().count();
        o.push_str(&format!(
            "\n  {}{title}{}{}{when}\n",
            st.bold,
            st.reset,
            " ".repeat(pad)
        ));
    } else {
        o.push_str(&format!("\n  {}{title}{}\n  {when}\n", st.bold, st.reset));
    }
    let t = &r.tokens;
    let head = format!(
        "{} sessions · {} model calls · {} weighted tokens · {} {api}",
        count(r.sessions),
        count(r.model_calls),
        tokens(t.weighted),
        money(t.usd)
    );
    push_wrapped(&mut o, &head, 0, inner, st.dim, st.reset);
    if t.weighted > 0.0 {
        let mut line = format!(
            "Work {} · overhead {} · other {} of the tokens",
            share(t.work),
            share(t.overhead),
            share(t.other)
        );
        if let Some(p) = r.previous.as_ref().and_then(|p| p.work_share) {
            line.push_str(&format!(
                " (work, previous {} days: {})",
                r.window.days,
                share(p)
            ));
        }
        push_wrapped(&mut o, &line, 0, inner, "", "");
    }
    o.push_str(&rule('─'));

    if r.findings.is_empty() {
        o.push_str("  No waste found by any rule.\n");
    } else {
        push_wrapped(
            &mut o,
            "BIGGEST WASTE, MEASURED ON THIS COMPUTER'S LOGS",
            0,
            inner,
            st.bold,
            st.reset,
        );
        o.push('\n');
    }
    for (i, f) in r.findings.iter().take(LEAD).enumerate() {
        let head = format!("{}. {}", i + 1, f.title);
        push_wrapped(&mut o, &head, 0, inner, st.bold, st.reset);
        push_wrapped(&mut o, &size_text(f, api), 3, inner, st.accent, st.reset);
        push_wrapped(
            &mut o,
            &format!("Measured: {}", f.measured),
            3,
            inner,
            st.dim,
            st.reset,
        );
        push_wrapped(&mut o, &format!("Fix: {}", f.fix), 3, inner, "", "");
        if !f.action.is_empty() {
            push_wrapped(
                &mut o,
                &format!("→ {}", f.action),
                3,
                inner,
                st.accent,
                st.reset,
            );
        }
        o.push('\n');
    }

    if let Some(c) = &r.code {
        o.push_str(&format!("  {}CODE THE AGENTS WROTE{}\n", st.bold, st.reset));
        let largest: Vec<String> = c
            .largest
            .iter()
            .map(|(d, n)| format!("{} ({})", count(*n), short_day(d)))
            .collect();
        push_wrapped(
            &mut o,
            &format!(
                "{} added in {}; the median session added {}.",
                pl(c.lines, "line"),
                pl(c.sessions, "session"),
                count(c.median)
            ),
            3,
            inner,
            st.accent,
            st.reset,
        );
        if c.sessions > 1 {
            push_wrapped(
                &mut o,
                &format!(
                    "The {} largest sessions: {}, together {} of all lines.",
                    ["", "one", "two", "three"]
                        .get(largest.len())
                        .copied()
                        .unwrap_or(""),
                    largest.join(", "),
                    share(c.largest_share)
                ),
                3,
                inner,
                "",
                "",
            );
        }
        push_wrapped(
            &mut o,
            &format!("Measured: {}", c.measured),
            3,
            inner,
            st.dim,
            st.reset,
        );
        push_wrapped(&mut o, &format!("Fix: {}", c.fix), 3, inner, "", "");
        o.push('\n');
    }

    if !r.habits.is_empty() {
        push_wrapped(&mut o, "HABITS, COUNTED", 0, inner, st.bold, st.reset);
        for h in &r.habits {
            push_wrapped(
                &mut o,
                &format!("{}: {}", h.title, count(h.count)),
                0,
                inner,
                st.bold,
                st.reset,
            );
            push_wrapped(
                &mut o,
                &format!("Measured: {}", h.measured),
                3,
                inner,
                st.dim,
                st.reset,
            );
            push_wrapped(&mut o, &format!("Fix: {}", h.fix), 3, inner, "", "");
        }
        o.push('\n');
    }

    if !r.over_budget_by_role.is_empty() {
        push_wrapped(
            &mut o,
            "CONTEXT OVER 200K, BY ROLE",
            0,
            inner,
            st.bold,
            st.reset,
        );
        for l in &r.over_budget_by_role {
            push_wrapped(
                &mut o,
                &format!(
                    "{}: {} over 200k in {}, {} context tokens; {} of those calls routine",
                    l.role,
                    pl(l.calls_over, "call"),
                    pl(l.sessions, "session"),
                    tokens(l.tokens_over as f64),
                    share(l.routine_over as f64 / l.calls_over.max(1) as f64)
                ),
                3,
                inner,
                "",
                "",
            );
        }
        push_wrapped(
            &mut o,
            "Fix: foremain sessions context shows each live session's size; a routine role hands off past its ceiling (design 25.1).",
            3,
            inner,
            "",
            "",
        );
        o.push('\n');
    }

    // The rest, one line each.
    let mut rest: Vec<(String, String)> = r
        .findings
        .iter()
        .skip(LEAD)
        .map(|f| (f.title.to_owned(), size_text(f, api)))
        .collect();
    for l in &r.categories {
        let v = match l.key {
            "idle-on-you" if l.count > 0 => {
                format!("{} over {}", hours(l.seconds), pl(l.count, "wait"))
            }
            "limit-wait" if l.count > 0 => {
                format!("{} over {}", hours(l.seconds), pl(l.count, "stop"))
            }
            _ => continue,
        };
        rest.push((l.label.to_owned(), v));
    }
    if !rest.is_empty() {
        o.push_str(&format!("  {}THE REST{}\n", st.bold, st.reset));
        let wide = inner >= 66;
        for (label, v) in rest {
            if wide && label.chars().count() + v.chars().count() + 4 <= inner {
                let lw = inner - v.chars().count() - 1;
                o.push_str(&format!("  {} {v}\n", dots(&label, lw)));
            } else {
                push_wrapped(&mut o, &label, 0, inner, "", "");
                push_wrapped(&mut o, &v, 3, inner, "", "");
            }
        }
        o.push('\n');
    }

    o.push_str(&rule('─'));
    let mut notes = vec![
        "Weighted tokens = input + cache write × 1.25 + cache read × 0.1 + output × 5. Each token is counted in one finding at most.".to_owned(),
        "Agent time is summed over sessions running at once, so it can exceed the window.".to_owned(),
    ];
    let read: Vec<String> = r
        .harnesses
        .iter()
        .map(|h| format!("{} ({} files)", h.name, count(h.files)))
        .collect();
    notes.push(format!(
        "Read: {}.",
        if read.is_empty() {
            "nothing".into()
        } else {
            read.join(", ")
        }
    ));
    let not_read: Vec<&str> = r
        .skipped
        .iter()
        .filter(|s| s.reason != "not found")
        .map(|s| s.name)
        .collect();
    if !not_read.is_empty() {
        notes.push(format!("Found, no reader yet: {}.", not_read.join(", ")));
    }
    let unpriced = r.model_calls - r.priced_calls;
    if unpriced > 0 {
        notes.push(format!(
            "{} calls on models with no list price are counted, not priced.",
            count(unpriced)
        ));
    }
    notes.push(if r.billing == "api-equivalent" {
        "Dollars are API list prices (read 4 Dec 2026); with a subscription this is the API-equivalent, not your bill.".to_owned()
    } else {
        "Dollars are API list prices (read 4 Dec 2026).".to_owned()
    });
    notes.push(
        "Read-only; nothing left this computer. Every rule: foremain audit --explain".to_owned(),
    );
    for n in notes {
        push_wrapped(&mut o, &n, 0, inner, st.dim, st.reset);
    }
    o.push('\n');
    o
}

/// Greedy word wrap.
pub fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for word in text.split_whitespace() {
        if !cur.is_empty() && cur.chars().count() + 1 + word.chars().count() > width {
            out.push(std::mem::take(&mut cur));
        }
        if !cur.is_empty() {
            cur.push(' ');
        }
        cur.push_str(word);
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_text() {
        assert_eq!(
            span_text("2026-11-27T10:00:00Z", "2026-12-04T10:00:00Z"),
            "27 Nov – 4 Dec 2026"
        );
        assert_eq!(
            span_text("2025-12-28T10:00:00Z", "2026-01-04T10:00:00Z"),
            "28 Dec 2025 – 4 Jan 2026"
        );
    }

    #[test]
    fn dot_leaders_align() {
        assert_eq!(dots("ab", 6), "ab ...");
        assert_eq!(dots("Slow command run again", 36).chars().count(), 36);
    }
}
