//! The session registry model (design 4.1, `session.v1` in design 12): one
//! small file per session of any harness, written by every hook, read by
//! `foremain top`, the bus and Overwatch.

use std::collections::BTreeMap;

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
    /// The transcript path the harness's hook reported (design 4.5).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transcript: Option<String>,
    /// Harness-specific names, by kind: a Claude Code session title, an
    /// Antigravity conversation title (design 4.5).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub native: BTreeMap<String, String>,
    /// The harness process's pid, so a command the session runs can find its
    /// own session by walking its parent processes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness_pid: Option<u32>,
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
            transcript: prev.and_then(|p| p.transcript.clone()),
            native: prev.map_or_default(|p| p.native.clone()),
            harness_pid: prev.and_then(|p| p.harness_pid),
        }
    }

    /// The same record with the transcript path a hook reported, when it
    /// reported one.
    #[must_use]
    pub fn with_transcript(mut self, transcript: Option<String>) -> Self {
        if let Some(t) = transcript.filter(|t| !t.is_empty()) {
            self.transcript = Some(t);
        }
        self
    }

    /// The same record with the harness's pid, when known.
    #[must_use]
    pub fn with_harness_pid(mut self, pid: Option<u32>) -> Self {
        if pid.is_some() {
            self.harness_pid = pid;
        }
        self
    }

    /// The same record with a harness-specific name (`title`, ...).
    #[must_use]
    pub fn with_native(mut self, kind: &str, value: &str) -> Self {
        if !value.trim().is_empty() {
            self.native.insert(kind.to_owned(), value.trim().to_owned());
        }
        self
    }
}

/// What a session reference resolved to (`foremain sessions resolve`,
/// design 4.5).
#[derive(Debug, PartialEq, Eq)]
pub enum Resolved<'a> {
    /// Exactly one session.
    One(&'a SessionRecord),
    /// Several: the caller lists them and refuses.
    Ambiguous(Vec<&'a SessionRecord>),
    /// None.
    NotFound,
}

/// Shortest id prefix accepted, so a reference cannot match by accident.
pub const MIN_PREFIX: usize = 4;

/// Resolve a session reference against registry entries (this computer's
/// and the ones `foremain top --hosts` reads). A reference is
/// `<harness>:<id or prefix>`, `track:<name>`, a session id, an id prefix of
/// at least [`MIN_PREFIX`] characters, or a harness-specific name such as a
/// tab title (case-insensitive). Exact matches win over prefixes; anything
/// that still matches more than one session is ambiguous.
pub fn resolve<'a>(reference: &str, records: &'a [SessionRecord]) -> Resolved<'a> {
    let r = reference.trim();
    if r.is_empty() {
        return Resolved::NotFound;
    }
    let pick = |v: Vec<&'a SessionRecord>| match v.len() {
        0 => None,
        1 => Some(Resolved::One(v[0])),
        _ => Some(Resolved::Ambiguous(v)),
    };
    if let Some(name) = r.strip_prefix("track:") {
        return pick(
            records
                .iter()
                .filter(|s| s.track.as_deref() == Some(name))
                .collect(),
        )
        .unwrap_or(Resolved::NotFound);
    }
    let (harness, id) = match r.split_once(':') {
        Some((h, id)) if records.iter().any(|s| s.harness == h) => (Some(h), id),
        _ => (None, r),
    };
    let in_harness = |s: &&SessionRecord| harness.is_none_or(|h| s.harness == h);
    let exact: Vec<_> = records
        .iter()
        .filter(in_harness)
        .filter(|s| s.session_id == id)
        .collect();
    if let Some(found) = pick(exact) {
        return found;
    }
    if harness.is_none() {
        let named: Vec<_> = records
            .iter()
            .filter(|s| s.native.values().any(|v| v.eq_ignore_ascii_case(id)))
            .collect();
        if let Some(found) = pick(named) {
            return found;
        }
    }
    if id.chars().count() >= MIN_PREFIX {
        let prefixed: Vec<_> = records
            .iter()
            .filter(in_harness)
            .filter(|s| s.session_id.starts_with(id))
            .collect();
        if let Some(found) = pick(prefixed) {
            return found;
        }
    }
    Resolved::NotFound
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

/// Seconds since the Unix epoch as RFC 3339 UTC (`2026-01-02T03:04:05Z`).
pub use crate::time::utc_seconds as rfc3339;

/// Parse the form [`rfc3339`] writes back to Unix seconds.
pub use crate::time::parse_utc_seconds as parse_rfc3339;

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(harness: &str, id: &str) -> SessionRecord {
        SessionRecord::next(
            None,
            harness,
            id,
            EventKind::SessionStart,
            "2026-01-01T00:00:00Z",
            None,
            None,
            None,
        )
    }

    #[test]
    fn transcript_and_native_names_carry_over() {
        let r = rec("antigravity", "c1")
            .with_transcript(Some("/t/c1.jsonl".into()))
            .with_native("title", "Fix the parser")
            .with_harness_pid(Some(4242));
        let next = SessionRecord::next(
            Some(&r),
            "antigravity",
            "c1",
            EventKind::PromptSubmit,
            "2026-01-01T00:01:00Z",
            None,
            None,
            None,
        )
        .with_transcript(None);
        assert_eq!(next.transcript.as_deref(), Some("/t/c1.jsonl"));
        assert_eq!(next.native["title"], "Fix the parser");
        assert_eq!(next.harness_pid, Some(4242));
        // A record written before these fields existed still reads.
        let old = r#"{"schema_version":1,"harness":"codex","session_id":"x","state":"waiting","last_event":"session.start","started_at":"t","last_activity":"t"}"#;
        let o: SessionRecord = serde_json::from_str(old).unwrap();
        assert!(o.transcript.is_none() && o.native.is_empty() && o.harness_pid.is_none());
    }

    #[test]
    fn references_resolve_or_refuse_when_ambiguous() {
        let mut a = rec("claude-code", "abcd1234-0000");
        a.track = Some("parser".into());
        let b = rec("codex", "abcd9999-1111").with_native("title", "Docs pass");
        let c = rec("gemini", "abcd1234-0000");
        let all = [a, b, c];
        let one = |r: &str| match resolve(r, &all) {
            Resolved::One(s) => format!("{}:{}", s.harness, s.session_id),
            other => format!("{other:?}").chars().take(12).collect(),
        };
        assert_eq!(one("codex:abcd9999-1111"), "codex:abcd9999-1111");
        assert_eq!(one("claude-code:abcd1234"), "claude-code:abcd1234-0000");
        assert_eq!(one("track:parser"), "claude-code:abcd1234-0000");
        assert_eq!(one("docs PASS"), "codex:abcd9999-1111");
        assert_eq!(one("abcd99"), "codex:abcd9999-1111");
        // The same id on two harnesses, and a prefix of three sessions.
        assert!(matches!(resolve("abcd1234-0000", &all), Resolved::Ambiguous(v) if v.len() == 2));
        assert!(matches!(resolve("abcd", &all), Resolved::Ambiguous(v) if v.len() == 3));
        // Too short to be a prefix, unknown, or empty.
        assert_eq!(resolve("abc", &all), Resolved::NotFound);
        assert_eq!(resolve("track:none", &all), Resolved::NotFound);
        assert_eq!(resolve("  ", &all), Resolved::NotFound);
    }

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
