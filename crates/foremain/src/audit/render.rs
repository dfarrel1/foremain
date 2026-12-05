//! The receipt: its data (`audit.v1`, design 35.8) and the terminal form.

use serde::Serialize;

use super::persona::{count, duration, money};
use super::rules::{KEYS, META, Measured};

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
}

/// The operator type.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct OperatorType {
    /// Name.
    pub name: &'static str,
    /// Its line.
    pub line: &'static str,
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
    /// `audit.v1`.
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
    /// One line per category.
    pub categories: Vec<Line>,
    /// Wasted totals.
    pub wasted: Totals,
    /// The previous window, when known.
    pub previous: Option<Previous>,
    /// The operator type.
    pub operator_type: OperatorType,
    /// The closing line.
    pub closing: String,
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
                accent: "\x1b[1;38;5;208m",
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

/// The terminal receipt. `width` is the terminal's columns.
#[allow(clippy::too_many_lines, clippy::many_single_char_names)]
pub fn terminal(r: &Receipt, width: usize, st: Style) -> String {
    let w = width.clamp(40, 72);
    let wide = w >= 68;
    let inner = w - 2;
    let mut o = String::new();
    let rule = |c: char| format!("  {}\n", c.to_string().repeat(inner));
    let title = "FOREMAIN AUDIT";
    let when = span_text(&r.window.since, &r.window.until);
    let pad = inner
        .saturating_sub(title.len() + when.chars().count())
        .max(1);
    o.push_str(&format!(
        "\n  {}{title}{}{}{when}\n",
        st.bold,
        st.reset,
        " ".repeat(pad)
    ));
    let who: Vec<String> = r
        .harnesses
        .iter()
        .map(|h| format!("{} {}", h.name, count(h.sessions)))
        .collect();
    let sessions = format!(
        "{} sessions ({}) · {} model calls",
        count(r.sessions),
        if who.is_empty() {
            "none".to_owned()
        } else {
            who.join(", ")
        },
        count(r.model_calls)
    );
    for chunk in wrap(&sessions, inner) {
        o.push_str(&format!("  {}{chunk}{}\n", st.dim, st.reset));
    }
    o.push_str(&rule('─'));
    let cost_head = if r.billing == "api-equivalent" {
        "API-equiv"
    } else {
        "cost"
    };
    if wide {
        o.push_str(&format!(
            "  {}{:>44}{:>10}{:>10}{}\n",
            st.dim, "count", "time", cost_head, st.reset
        ));
    }
    let shown: Vec<&Line> = r.categories.iter().filter(|l| l.count > 0).collect();
    if shown.is_empty() {
        o.push_str("  Nothing on the receipt: no waste found by any rule.\n");
    }
    for l in &shown {
        let time = if l.seconds > 0 {
            duration(l.seconds)
        } else {
            String::new()
        };
        let cost = if l.usd >= 0.005 {
            money(l.usd)
        } else {
            String::new()
        };
        let (time, cost) = if l.key == "destructive" {
            let note = match l.refused {
                Some(r) if r == l.count => "(all refused by a hook)".to_owned(),
                Some(r) if r > 0 => format!("({} already refused)", count(r)),
                _ => "(would be refused)".to_owned(),
            };
            (String::new(), note)
        } else {
            (time, cost)
        };
        if wide {
            if l.key == "destructive" {
                o.push_str(&format!(
                    "  {}{:>8}  {:>22}\n",
                    dots(l.label, 36),
                    count(l.count),
                    cost
                ));
            } else {
                o.push_str(&format!(
                    "  {}{:>8}{:>10}{:>10}\n",
                    dots(l.label, 36),
                    count(l.count),
                    time,
                    cost
                ));
            }
        } else {
            o.push_str(&format!("  {}\n", l.label));
            let parts: Vec<String> = [format!("{} {}", count(l.count), l.unit), time, cost]
                .into_iter()
                .filter(|p| !p.is_empty())
                .collect();
            o.push_str(&format!("    {}\n", parts.join("  ")));
        }
        let status = if l.fix_status == "built" {
            String::new()
        } else {
            format!(" ({})", l.fix_status)
        };
        for chunk in wrap(&format!("fix: {}{status}", l.fix), inner - 4) {
            o.push_str(&format!("  {}    {chunk}{}\n", st.dim, st.reset));
        }
    }
    o.push_str(&rule('═'));
    let t = r.wasted;
    let total_time = if t.seconds > 0 {
        duration(t.seconds)
    } else {
        "0m".into()
    };
    if wide {
        o.push_str(&format!(
            "  {}{:<44}{:>10}{:>10}{}\n",
            st.bold,
            "WASTED",
            total_time,
            money(t.usd),
            st.reset
        ));
    } else {
        o.push_str(&format!(
            "  {}WASTED  {total_time}  {}{}\n",
            st.bold,
            money(t.usd),
            st.reset
        ));
    }
    if r.spend_usd > 0.0 {
        let share = 100.0 * t.usd / r.spend_usd;
        o.push_str(&format!(
            "  {}of {} spent at API rates ({share:.0}% of it){}\n",
            st.dim,
            money(r.spend_usd),
            st.reset
        ));
    }
    if let Some(p) = &r.previous {
        let dt = t.seconds - p.totals.seconds;
        let dm = t.usd - p.totals.usd;
        let sign = |x: f64| if x < 0.0 { "−" } else { "+" };
        let label = format!("vs previous {} days", r.window.days);
        let a = format!("{}{}", sign(dt as f64), duration(dt.abs()));
        let b = format!("{}{}", sign(dm), money(dm.abs()));
        if wide {
            o.push_str(&format!(
                "  {}{label:<44}{a:>10}{b:>10}{}\n",
                st.dim, st.reset
            ));
        } else {
            o.push_str(&format!("  {}{label}: {a} {b}{}\n", st.dim, st.reset));
        }
    }
    o.push('\n');
    if 15 + r.operator_type.name.chars().count() <= inner {
        o.push_str(&format!(
            "  OPERATOR TYPE  {}{}{}\n",
            st.accent, r.operator_type.name, st.reset
        ));
    } else {
        o.push_str(&format!(
            "  OPERATOR TYPE\n  {}{}{}\n",
            st.accent, r.operator_type.name, st.reset
        ));
    }
    for chunk in wrap(r.operator_type.line, inner) {
        o.push_str(&format!("  {chunk}\n"));
    }
    o.push('\n');
    for chunk in wrap(&format!("\u{201c}{}\u{201d}", r.closing), inner) {
        o.push_str(&format!("  {chunk}\n"));
    }
    o.push('\n');
    let read: Vec<String> = r
        .harnesses
        .iter()
        .map(|h| format!("{} ({} files)", h.name, count(h.files)))
        .collect();
    let mut notes = vec![format!(
        "Read: {}.",
        if read.is_empty() {
            "nothing".into()
        } else {
            read.join(", ")
        }
    )];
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
    for n in notes {
        for chunk in wrap(&n, inner) {
            o.push_str(&format!("  {}{chunk}{}\n", st.dim, st.reset));
        }
    }
    let billing = if r.billing == "api-equivalent" {
        "Dollars are API list prices for these tokens (read 4 Dec 2026). You have a subscription sign-in, so this is the API-equivalent, not your bill."
    } else {
        "Dollars are API list prices for these tokens (read 4 Dec 2026)."
    };
    for chunk in wrap(billing, inner) {
        o.push_str(&format!("  {}{chunk}{}\n", st.dim, st.reset));
    }
    o.push_str(&format!(
        "  {}Read-only. Nothing left this computer.{}\n\n",
        st.dim, st.reset
    ));
    o.push_str(&format!(
        "  Share it   {}foremain audit --share{}\n",
        st.bold, st.reset
    ));
    o.push_str(&format!(
        "  Fix it     {}github.com/dfarrel1/foremain{}\n\n",
        st.bold, st.reset
    ));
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
