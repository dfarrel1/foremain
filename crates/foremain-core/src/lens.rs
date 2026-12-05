//! Harness-neutral `lens` data model (no I/O, compiles to native and wasm32):
//! per-session redacted activity events, live view state, and formatting.
//!
//! Every adapted harness (`claude-code`, `codex`, `gemini`, `antigravity`, ...)
//! emits one [`LensEvent`] JSONL line per hook call into
//! `${XDG_STATE_HOME}/foremain/sessions/<harness>-<id>.events.jsonl`.
//! Both the terminal side-pane (`foremain lens`) and web/WASM front ends read
//! the exact same event schema.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::ask::Ask;
use crate::event::{Event, EventKind, Outcome, Tool};
use crate::session::{SessionRecord, rfc3339};

/// Schema version carried by every [`LensEvent`].
pub const EVENT_SCHEMA_VERSION: u32 = 1;

/// Maximum characters kept in a single redacted tool/detail string.
pub const MAX_TEXT: usize = 240;

/// One harness-neutral activity event recorded when a hook runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct LensEvent {
    /// On-disk schema version (`1`).
    pub schema_version: u32,
    /// Unix timestamp in seconds.
    pub ts: i64,
    /// Harness name (`claude-code`, `codex`, `gemini`, `antigravity`, ...).
    pub harness: String,
    /// Harness session identifier.
    pub session_id: String,
    /// Core event kind (`session.start`, `prompt.submit`, `tool.before`, ...).
    pub kind: String,
    /// Working directory of the event.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub cwd: String,
    /// Current branch, when inside a repository.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// Active track name, when on `track/<name>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track: Option<String>,
    /// Short redacted description of the tool call (for `tool.before`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    /// Guard/hook outcome (`allow`, `deny`, `send-back`, `info`).
    pub decision: String,
    /// Optional redacted detail (refusal reason, send-back reason, notice).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// Snapshot rendered by `foremain lens --once`, `--json`, or the TUI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LensSnapshot {
    /// Unix timestamp of the snapshot.
    pub now: i64,
    /// Active sessions known to the registry.
    pub sessions: Vec<SessionRecord>,
    /// Open asks waiting on a person.
    pub open_asks: Vec<Ask>,
    /// Recent activity events, newest last.
    pub events: Vec<LensEvent>,
    /// Latest optional guide narration (empty unless `--guide` was requested).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub narration: Option<String>,
}

/// Well-known secret prefixes redacted before any event hits disk.
const SECRET_PREFIXES: &[&str] = &[
    "sk-ant-", "sk-proj-", "sk-", "ghp_", "gho_", "ghu_", "ghs_", "ghr_", "AIza", "AKIA", "ASIA",
    "xoxb-", "xoxp-", "op_",
];

/// Redact obvious credential tokens and private-key headers, and bound length.
pub fn redact(input: &str) -> String {
    if input.contains("BEGIN ") && input.contains("PRIVATE KEY") {
        return "[withheld: private key]".to_owned();
    }
    let mut out = Vec::new();
    let mut redact_next = false;
    for raw in input.split_whitespace() {
        if redact_next {
            out.push("[withheld]".to_owned());
            redact_next = false;
            continue;
        }
        let lower = raw.to_ascii_lowercase();
        if let Some(masked) = mask_url_password(raw) {
            out.push(masked);
            continue;
        }
        if is_secret_flag(&lower) {
            out.push(raw.to_owned());
            redact_next = true;
            continue;
        }
        if lower == "bearer" || lower == "authorization:" {
            out.push(raw.to_owned());
            redact_next = true;
            continue;
        }
        if let Some((k, v)) = raw.split_once('=') {
            let sensitive_key = is_secret_name(&k.to_ascii_lowercase());
            if (sensitive_key
                && !v.is_empty()
                && !v.starts_with("op://")
                && !v.starts_with("bao://")
                && !v.starts_with("bw://"))
                || has_secret_prefix(v)
            {
                out.push(format!("{k}=[withheld]"));
                continue;
            }
        }
        if has_secret_prefix(raw) {
            out.push("[withheld]".to_owned());
        } else {
            out.push(raw.to_owned());
        }
    }
    truncate(&out.join(" "), MAX_TEXT)
}

/// A variable or option name that names a credential.
fn is_secret_name(name: &str) -> bool {
    [
        "token", "secret", "password", "passwd", "api_key", "apikey", "api-key",
    ]
    .iter()
    .any(|k| name.contains(k))
}

/// A long option whose next word is a credential (`--password x`,
/// `--token x`). Options written `--password=x` go through the `=` rule.
fn is_secret_flag(lower: &str) -> bool {
    lower.starts_with("--") && !lower.contains('=') && is_secret_name(lower)
}

/// `scheme://user:password@host...` with the password withheld.
fn mask_url_password(word: &str) -> Option<String> {
    let (scheme, rest) = word.split_once("://")?;
    let at = rest.find('@')?;
    let slash = rest.find('/').unwrap_or(rest.len());
    if at > slash {
        return None;
    }
    let (user, _password) = rest[..at].split_once(':')?;
    Some(format!("{scheme}://{user}:[withheld]{}", &rest[at..]))
}

fn has_secret_prefix(s: &str) -> bool {
    let trimmed = s.trim_matches(|c: char| matches!(c, '"' | '\'' | ',' | ';' | ')' | '('));
    SECRET_PREFIXES
        .iter()
        .any(|p| trimmed.starts_with(p) && trimmed.len() > p.len() + 4)
}

fn truncate(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_owned();
    }
    let cut: String = s.chars().take(max_chars.saturating_sub(1)).collect();
    format!("{cut}…")
}

/// Build a redacted [`LensEvent`] from a core [`Event`] and its [`Outcome`].
#[allow(clippy::too_many_arguments)]
pub fn from_hook(
    now: i64,
    harness: &str,
    session_id: &str,
    cwd: &str,
    branch: Option<String>,
    track: Option<String>,
    event: &Event,
    outcome: &Outcome,
) -> LensEvent {
    let tool = event.tool.as_ref().map(|t| match t {
        Tool::Shell { command } => format!("shell: {}", redact(command)),
        Tool::Write { tool, path } => format!("write({tool}): {}", redact(path)),
        Tool::Writes { tool, paths } => format!("writes({tool}): {}", redact(&paths.join(", "))),
        Tool::Other { name } => format!("tool: {}", redact(name)),
    });
    let (decision, detail) = if let Some(r) = &outcome.refusal {
        (
            "deny".to_owned(),
            Some(redact(&format!("{}: {}", r.guard.id(), r.what))),
        )
    } else if let Some(reason) = &outcome.send_back {
        ("send-back".to_owned(), Some(redact(reason)))
    } else if event.kind == EventKind::ToolBefore {
        ("allow".to_owned(), None)
    } else {
        let notice = outcome.notices.first().map(|n| redact(n));
        ("info".to_owned(), notice)
    };
    LensEvent {
        schema_version: EVENT_SCHEMA_VERSION,
        ts: now,
        harness: harness.to_owned(),
        session_id: session_id.to_owned(),
        kind: event.kind.name().to_owned(),
        cwd: cwd.to_owned(),
        branch,
        track,
        tool,
        decision,
        detail,
    }
}

/// Parse a JSONL event stream, silently skipping blank or corrupt lines.
pub fn parse_events(text: &str) -> Vec<LensEvent> {
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| serde_json::from_str::<LensEvent>(l).ok())
        .collect()
}

/// Format one [`LensEvent`] as a compact single line for TUI or plain text.
pub fn format_event(ev: &LensEvent) -> String {
    let ts = rfc3339(ev.ts);
    let time = ts.get(11..19).unwrap_or(&ts);
    let tag = match ev.decision.as_str() {
        "deny" => "DENY",
        "send-back" => "RETRY",
        "allow" => "OK",
        _ => "INFO",
    };
    let short_id: String = ev.session_id.chars().take(8).collect();
    let body = match (&ev.tool, &ev.detail) {
        (Some(t), Some(d)) => format!("{t} — {d}"),
        (Some(t), None) => t.clone(),
        (None, Some(d)) => format!("{} — {d}", ev.kind),
        (None, None) => ev.kind.clone(),
    };
    format!("{time} [{tag:<5}] {}/{short_id} {body}", ev.harness)
}

/// Render a [`LensSnapshot`] as clean plain text (for `--once` and tests).
pub fn render_text(snap: &LensSnapshot) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "foremAIn lens — {} session(s), {} open ask(s), {} event(s)\n",
        snap.sessions.len(),
        snap.open_asks.len(),
        snap.events.len()
    ));
    if !snap.sessions.is_empty() {
        out.push_str("\nSessions:\n");
        for s in &snap.sessions {
            let short_id: String = s.session_id.chars().take(8).collect();
            let track = s.track.as_deref().unwrap_or("-");
            out.push_str(&format!(
                "  {:<12} {:<8} {:<10} track={track}\n",
                s.harness,
                short_id,
                format!("{:?}", s.state).to_ascii_lowercase()
            ));
        }
    }
    if !snap.open_asks.is_empty() {
        out.push_str("\nNeeds you (asks):\n");
        for a in &snap.open_asks {
            out.push_str(&format!("  {} [{}] {}\n", a.id, a.harness, a.title));
        }
    }
    if let Some(n) = &snap.narration {
        out.push_str("\nGuide:\n");
        for line in n.lines() {
            out.push_str(&format!("  {line}\n"));
        }
    }
    out.push_str("\nActivity:\n");
    if snap.events.is_empty() {
        out.push_str("  (no hook events yet)\n");
    } else {
        for ev in &snap.events {
            out.push_str(&format!("  {}\n", format_event(ev)));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use crate::guard::{GuardId, Refusal};

    use super::*;

    #[test]
    fn redacts_tokens_and_preserves_secret_references() {
        assert_eq!(
            redact("export API_KEY=sk-ant-1234567890abcdef"),
            "export API_KEY=[withheld]"
        );
        assert_eq!(
            redact("export API_KEY=op://vault/item/field"),
            "export API_KEY=op://vault/item/field"
        );
        assert_eq!(
            redact("export DB_PASS=bao://secret/db/pass"),
            "export DB_PASS=bao://secret/db/pass"
        );
        assert_eq!(
            redact("curl -H 'Authorization: Bearer secret123' https://x"), // gitleaks:allow (a test of redaction)
            "curl -H 'Authorization: Bearer [withheld] https://x"
        );
        assert_eq!(
            redact("-----BEGIN OPENSSH PRIVATE KEY-----\nabc"),
            "[withheld: private key]"
        );
        assert_eq!(
            redact("mysql --password hunter2 --user app"),
            "mysql --password [withheld] --user app"
        );
        assert_eq!(
            redact("tool --api-key=abc123 run"),
            "tool --api-key=[withheld] run"
        );
        assert_eq!(
            redact("git clone https://bot:s3cr3t@example.com/r.git"), // trufflehog:ignore (made-up credential for the redaction test)
            "git clone https://bot:[withheld]@example.com/r.git"
        );
        assert_eq!(
            redact("git clone https://example.com/a@b"),
            "git clone https://example.com/a@b"
        );
    }

    #[test]
    fn hook_event_round_trips_and_formats() {
        let mut ev = Event::new(EventKind::ToolBefore);
        ev.tool = Some(Tool::Shell {
            command: "git reset --hard".into(),
        });
        let outcome = Outcome {
            refusal: Some(Refusal {
                guard: GuardId::DestructiveGit,
                what: "git reset --hard".into(),
                text: "Refused".into(),
            }),
            ..Outcome::default()
        };
        let le = from_hook(
            1_800_000_000,
            "antigravity",
            "conv-123456789",
            "/repo",
            Some("track/foo".into()),
            Some("foo".into()),
            &ev,
            &outcome,
        );
        let line = serde_json::to_string(&le).unwrap();
        let parsed = parse_events(&format!("{line}\nnot-json\n"));
        assert_eq!(parsed, vec![le.clone()]);
        let fmt = format_event(&le);
        assert!(fmt.contains("[DENY ]"), "{fmt}");
        assert!(fmt.contains("antigravity/conv-123"), "{fmt}");
        assert!(fmt.contains("shell: git reset --hard"), "{fmt}");
    }
}
