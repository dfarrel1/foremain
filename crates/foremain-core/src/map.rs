//! The text work map (`foremain map`, design 8.1 and 10): tracks, sessions,
//! open asks and recent bus traffic for one repository, the terminal
//! equivalent of lens's work maps for every harness.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::ask::{Ask, AskStatus};
use crate::session_view::{Progress, Row, View, ago, clip, one_line};

/// The `map --json` format version (`map.v1`).
pub const SCHEMA_VERSION: u32 = 1;

/// One track as the map shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TrackLine {
    /// Track name.
    pub name: String,
    /// Owner handle.
    pub owner: String,
    /// Status word.
    pub status: String,
    /// Branch.
    #[serde(default)]
    pub branch: String,
}

/// One recent bus event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BusLine {
    /// When (RFC 3339).
    pub ts: String,
    /// `info`, `warn`, `urgent`.
    pub level: String,
    /// Sender (session or agent).
    pub from: String,
    /// Message text.
    pub msg: String,
}

/// Everything on one map.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WorkMap {
    /// Always 1.
    pub schema_version: u32,
    /// The repository (main worktree), or empty for every repository.
    pub repo: String,
    /// Tracks in the repository's tracker directory.
    pub tracks: Vec<TrackLine>,
    /// Sessions working in it.
    pub sessions: Vec<Row>,
    /// Asks from those sessions, open first.
    pub asks: Vec<Ask>,
    /// The latest bus events.
    pub bus: Vec<BusLine>,
    /// Work-map progress per session id, where a map exists.
    #[serde(skip)]
    pub progress: Vec<(String, Progress)>,
    /// Name of the bus read, when one is declared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bus_name: Option<String>,
}

/// Render the map as text, `width` columns wide.
pub fn render(m: &WorkMap, now: i64, width: usize) -> String {
    let w = width.max(40);
    let mut s = String::new();
    let title = if m.repo.is_empty() {
        "every repository".to_owned()
    } else {
        m.repo.clone()
    };
    s.push_str(&format!("WORK MAP  {title}\n"));
    s.push_str(&format!("\nTRACKS ({})\n", m.tracks.len()));
    if m.tracks.is_empty() {
        s.push_str("  none\n");
    }
    for t in &m.tracks {
        let branch = if t.branch.is_empty() {
            String::new()
        } else {
            format!("  {}", t.branch)
        };
        s.push_str(&format!(
            "  {:<28} {:<10} {}{branch}\n",
            clip(&t.name, 28),
            t.status,
            t.owner
        ));
    }
    s.push_str(&format!("\nSESSIONS ({})\n", m.sessions.len()));
    if m.sessions.is_empty() {
        s.push_str("  none\n");
    }
    let mut rows: Vec<&Row> = m.sessions.iter().collect();
    rows.sort_by_key(|r| (r.state, -r.spoke.max(r.active)));
    for r in rows {
        let prog = m
            .progress
            .iter()
            .find(|(id, _)| *id == r.session_id)
            .map_or_else(String::new, |(_, p)| format!("  {}", p.bar));
        s.push_str(&format!(
            "  {} {:<30} {:<11} {:<8} {} ago{prog}\n",
            r.state.mark(),
            clip(&r.label, 30),
            r.harness,
            clip(&r.machine, 8),
            ago(now, r.spoke.max(r.active))
        ));
        if matches!(r.state, View::Ask | View::Busy) && !r.last_said.is_empty() {
            s.push_str(&format!("      {}\n", clip(&one_line(&r.last_said), w - 8)));
        }
    }
    let open: Vec<&Ask> = m
        .asks
        .iter()
        .filter(|a| a.status == AskStatus::Open)
        .collect();
    s.push_str(&format!("\nOPEN ASKS ({})\n", open.len()));
    if open.is_empty() {
        s.push_str("  none\n");
    }
    for a in open {
        s.push_str(&format!(
            "  {}  {}  ({})\n",
            a.id,
            clip(&one_line(&a.title), w - 30),
            a.session
        ));
    }
    if let Some(b) = &m.bus_name {
        s.push_str(&format!("\nRECENT BUS ({b}, last {})\n", m.bus.len()));
        if m.bus.is_empty() {
            s.push_str("  none\n");
        }
        for e in &m.bus {
            s.push_str(&format!(
                "  {}  {:<6} {:<16} {}\n",
                clip(&e.ts, 19),
                e.level,
                clip(&e.from, 16),
                clip(&one_line(&e.msg), w.saturating_sub(48).max(20))
            ));
        }
    } else {
        s.push_str("\nRECENT BUS\n  no bus declared for this repository (foremain bus explains how to declare one)\n");
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_every_section() {
        let m = WorkMap {
            schema_version: 1,
            repo: "/r/widgets".into(),
            tracks: vec![TrackLine {
                name: "login".into(),
                owner: "alice".into(),
                status: "active".into(),
                branch: "track/login".into(),
            }],
            sessions: vec![],
            asks: vec![],
            bus: vec![BusLine {
                ts: "2027-01-15T08:00:00Z".into(),
                level: "info".into(),
                from: "s1".into(),
                msg: "merged".into(),
            }],
            progress: vec![],
            bus_name: Some("widgets".into()),
        };
        let t = render(&m, 0, 80);
        for want in [
            "WORK MAP  /r/widgets",
            "TRACKS (1)",
            "login",
            "SESSIONS (0)",
            "OPEN ASKS (0)",
            "RECENT BUS (widgets, last 1)",
            "merged",
        ] {
            assert!(t.contains(want), "{want} in\n{t}");
        }
    }
}
