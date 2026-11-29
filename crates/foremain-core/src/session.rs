//! The session registry model (design 4.1, `session.v1` in design 12): one
//! small file per session of any harness, written by every hook, read by
//! `foremain top`, the bus and Overwatch.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::event::EventKind;
use crate::team::Attribution;

/// The registry file format version.
pub const SCHEMA_VERSION: u32 = 1;

/// Closed entries older than this are pruned (design 12).
pub const CLOSED_RETENTION_SECS: i64 = 7 * 24 * 3600;

/// What a session is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum SessionState {
    /// The agent has a turn: a prompt arrived or a tool is running.
    Working,
    /// The agent ended its turn; the session waits for a person.
    Waiting,
    /// The session ended.
    Closed,
}

impl SessionState {
    /// The state an event leaves a session in.
    pub fn after(kind: EventKind) -> Self {
        match kind {
            EventKind::SessionStart | EventKind::TurnEnd => SessionState::Waiting,
            EventKind::PromptSubmit | EventKind::ToolBefore | EventKind::ContextCompact => {
                SessionState::Working
            }
            EventKind::SessionEnd => SessionState::Closed,
        }
    }
}

/// One session's registry entry,
/// `${XDG_STATE_HOME}/foremain/sessions/<harness>-<id>.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionRecord {
    /// Always 1.
    pub schema_version: u32,
    /// The harness (`claude-code`, `codex`, ...).
    pub harness: String,
    /// The harness's session id.
    pub session_id: String,
    /// What the session is doing.
    pub state: SessionState,
    /// The main worktree of the repository it works in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    /// The worktree it works in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<String>,
    /// The track it works on (from a `track/<name>` branch).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track: Option<String>,
    /// The person the session works for: `owner` and `party` (design 20.1).
    #[serde(flatten)]
    pub attribution: Attribution,
    /// The team, in team mode (design 20).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team: Option<String>,
    /// The last core event seen.
    pub last_event: String,
    /// When the first event was seen (RFC 3339, UTC).
    pub started_at: String,
    /// When the last event was seen (RFC 3339, UTC).
    pub last_activity: String,
}

impl SessionRecord {
    /// The record after `kind` at `now` (RFC 3339), starting a new one when
    /// `prev` is `None`.
    #[allow(clippy::too_many_arguments)]
    pub fn next(
        prev: Option<&SessionRecord>,
        harness: &str,
        session_id: &str,
        kind: EventKind,
        now: &str,
        repo: Option<String>,
        worktree: Option<String>,
        track: Option<String>,
    ) -> Self {
        let started_at = prev.map_or_else(|| now.to_owned(), |p| p.started_at.clone());
        SessionRecord {
            schema_version: SCHEMA_VERSION,
            harness: harness.to_owned(),
            session_id: session_id.to_owned(),
            state: SessionState::after(kind),
            repo: repo.or_else(|| prev.and_then(|p| p.repo.clone())),
            worktree: worktree.or_else(|| prev.and_then(|p| p.worktree.clone())),
            track: track.or_else(|| prev.and_then(|p| p.track.clone())),
            attribution: prev.map_or_else(Attribution::default, |p| p.attribution.clone()),
            team: prev.and_then(|p| p.team.clone()),
            last_event: kind.name().to_owned(),
            started_at,
            last_activity: now.to_owned(),
        }
    }
}

/// The registry file name for a session, or `None` when the harness or id
/// carries characters that could escape the directory or confuse a reader
/// (only `A-Z a-z 0-9 . _ -` are kept, at most 128 of them, and no leading
/// dot).
pub fn file_name(harness: &str, session_id: &str) -> Option<String> {
    let ok = |s: &str| {
        !s.is_empty()
            && s.len() <= 128
            && !s.starts_with('.')
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    };
    (ok(harness) && ok(session_id)).then(|| format!("{harness}-{session_id}.json"))
}

/// Format seconds since the Unix epoch as RFC 3339 UTC
/// (`2026-01-02T03:04:05Z`).
pub fn rfc3339(unix_secs: i64) -> String {
    let days = unix_secs.div_euclid(86_400);
    let rem = unix_secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

/// Parse the RFC 3339 UTC form [`rfc3339`] writes back to Unix seconds.
pub fn parse_rfc3339(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() != 20 || b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || b[19] != b'Z' {
        return None;
    }
    let num = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let (year, month, day) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (hour, minute, second) = (num(11..13)?, num(14..16)?, num(17..19)?);
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    Some(days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second)
}

// Howard Hinnant's civil-date algorithms.
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc3339_round_trips() {
        assert_eq!(rfc3339(0), "1970-01-01T00:00:00Z");
        assert_eq!(rfc3339(951_782_400), "2000-02-29T00:00:00Z");
        for t in [0_i64, 951_782_400, 1_798_675_200, 4_102_444_799] {
            assert_eq!(parse_rfc3339(&rfc3339(t)), Some(t));
        }
        assert_eq!(parse_rfc3339("2026-13-01T00:00:00Z"), None);
        assert_eq!(parse_rfc3339("garbage"), None);
    }

    #[test]
    fn file_names_refuse_traversal() {
        assert_eq!(
            file_name("claude-code", "abc-123").as_deref(),
            Some("claude-code-abc-123.json")
        );
        assert_eq!(file_name("claude-code", "../x"), None);
        assert_eq!(file_name("claude-code", ".hidden"), None);
        assert_eq!(file_name("claude-code", ""), None);
        assert_eq!(file_name("a/b", "x"), None);
    }

    #[test]
    fn next_keeps_start_and_known_fields() {
        let a = SessionRecord::next(
            None,
            "claude-code",
            "s1",
            EventKind::SessionStart,
            "t0",
            Some("/r".into()),
            None,
            None,
        );
        assert_eq!(a.state, SessionState::Waiting);
        let b = SessionRecord::next(
            Some(&a),
            "claude-code",
            "s1",
            EventKind::PromptSubmit,
            "t1",
            None,
            None,
            Some("x".into()),
        );
        assert_eq!(b.started_at, "t0");
        assert_eq!(b.repo.as_deref(), Some("/r"));
        assert_eq!(b.state, SessionState::Working);
        assert_eq!(b.track.as_deref(), Some("x"));
    }

    #[test]
    fn identity_is_optional_and_kept_across_events() {
        let mut a = SessionRecord::next(
            None,
            "codex",
            "s",
            EventKind::SessionStart,
            "t0",
            None,
            None,
            None,
        );
        let j = serde_json::to_value(&a).unwrap();
        assert!(j.get("owner").is_none() && j.get("party").is_none() && j.get("team").is_none());
        a.attribution = Attribution::new("alice", "acme");
        let b = SessionRecord::next(
            Some(&a),
            "codex",
            "s",
            EventKind::TurnEnd,
            "t1",
            None,
            None,
            None,
        );
        let j = serde_json::to_value(&b).unwrap();
        assert_eq!(
            (j["owner"].as_str(), j["party"].as_str()),
            (Some("alice"), Some("acme"))
        );
        let back: SessionRecord = serde_json::from_value(j).unwrap();
        assert_eq!(back.attribution, a.attribution);
    }
}
