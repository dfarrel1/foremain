//! Harness session-store readers (design 4.2, 12): read-only and tolerant.
//! A line that does not parse is skipped, never an error.
//!
//! - Claude Code: `~/.claude/projects/<dir>/<session-id>.jsonl`.
//! - Codex CLI: `~/.codex/sessions/YYYY/MM/DD/rollout-<time>-<id>.jsonl`.
//! - pi: `~/.pi/agent/sessions/<directory slug>/<time>_<id>.jsonl`: a
//!   `session` header line (`id`, `cwd`), then `message` lines whose
//!   `message` has a `role` and a `content` array of `text` parts.
//!
//! The person's prompts exclude meta lines, sidechains (subagents), text that
//! starts with `<` (harness-injected context) and the "session is being
//! continued" preamble; replies are an assistant message's visible text.

use foremain_core::recover::Permission;
use foremain_core::time::Timestamp;
use serde_json::Value;

/// What a transcript says about its session.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Transcript {
    /// Session id recorded in the transcript (Codex: `session_meta`).
    pub session_id: Option<String>,
    /// Title, when the harness recorded one.
    pub title: Option<String>,
    /// First working directory recorded.
    pub first_cwd: Option<String>,
    /// Number of the person's prompts.
    pub prompts: usize,
    /// The person's last prompt, whitespace collapsed.
    pub last_prompt: String,
    /// The last visible reply, trimmed.
    pub last_said: String,
    /// Time of the last real exchange (Unix seconds, 0 when unknown).
    pub spoke: i64,
    /// Last timestamp on any line (as written).
    pub last_ts: Option<String>,
    /// The permission mode last recorded.
    pub permission: Permission,
}

fn ts(v: &Value) -> i64 {
    v.get("timestamp")
        .and_then(Value::as_str)
        .and_then(Timestamp::parse)
        .map_or(0, |t| t.unix)
}

fn person_text(t: &str) -> Option<String> {
    let trimmed = t.trim();
    if trimmed.is_empty()
        || t.trim_start().starts_with('<')
        || t.starts_with("This session is being continued")
    {
        return None;
    }
    Some(t.split_whitespace().collect::<Vec<_>>().join(" "))
}

fn text_parts(c: &Value, kind: &str) -> String {
    match c {
        Value::String(s) => s.clone(),
        Value::Array(a) => a
            .iter()
            .filter(|x| x.get("type").and_then(Value::as_str) == Some(kind))
            .filter_map(|x| x.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join(" "),
        _ => String::new(),
    }
}

/// Read a Claude Code transcript (or the tail of one: pass `partial` when
/// `text` starts mid-file, so the first, cut line is dropped).
pub fn claude(text: &str, partial: bool) -> Transcript {
    let mut t = Transcript::default();
    let mut custom = false;
    for (n, line) in text.lines().enumerate() {
        if partial && n == 0 {
            continue;
        }
        let Ok(d) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let kind = d.get("type").and_then(Value::as_str).unwrap_or("");
        if matches!(kind, "summary" | "custom-title" | "ai-title") {
            let s = |k: &str| d.get(k).and_then(Value::as_str).map(str::to_owned);
            // A title a person set (`/rename`) wins over any later automatic one.
            if let Some(x) = s("customTitle") {
                custom = true;
                t.title = Some(x);
            } else if !custom && let Some(x) = s("aiTitle").or_else(|| s("summary")) {
                t.title = Some(x);
            }
        }
        if let Some(x) = d.get("timestamp").and_then(Value::as_str) {
            t.last_ts = Some(x.to_owned());
        }
        if d.get("isSidechain").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        if t.first_cwd.is_none()
            && let Some(c) = d
                .get("cwd")
                .and_then(Value::as_str)
                .filter(|c| !c.is_empty())
        {
            t.first_cwd = Some(c.to_owned());
        }
        if let Some(m) = d
            .get("permissionMode")
            .and_then(Value::as_str)
            .filter(|m| !m.is_empty())
        {
            t.permission.mode = Some(m.to_owned());
        }
        let content = d.get("message").and_then(|m| m.get("content"));
        match kind {
            "user" if d.get("isMeta").and_then(Value::as_bool) != Some(true) => {
                if let Some(p) = content
                    .map(|c| text_parts(c, "text"))
                    .as_deref()
                    .and_then(person_text)
                {
                    t.last_prompt = p;
                    t.prompts += 1;
                    let at = ts(&d);
                    if at != 0 {
                        t.spoke = at;
                    }
                }
            }
            "assistant" => {
                for x in content.and_then(Value::as_array).into_iter().flatten() {
                    if x.get("type").and_then(Value::as_str) == Some("text")
                        && let Some(s) = x
                            .get("text")
                            .and_then(Value::as_str)
                            .filter(|s| !s.trim().is_empty())
                    {
                        s.trim().clone_into(&mut t.last_said);
                        let at = ts(&d);
                        if at != 0 {
                            t.spoke = at;
                        }
                    }
                }
            }
            _ => {}
        }
    }
    t
}

fn policy_word(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::String(s) => Some(s.clone()),
        Value::Object(o) => o
            .get("mode")
            .or_else(|| o.get("type"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        _ => None,
    }
}

/// Read a Codex CLI rollout file.
pub fn codex(text: &str) -> Transcript {
    let mut t = Transcript::default();
    for line in text.lines() {
        let Ok(line_v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if let Some(x) = line_v.get("timestamp").and_then(Value::as_str) {
            t.last_ts = Some(x.to_owned());
        }
        let payload = line_v.get("payload").unwrap_or(&Value::Null);
        let field = |k: &str| {
            payload
                .get(k)
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        };
        match line_v.get("type").and_then(Value::as_str).unwrap_or("") {
            "session_meta" => {
                t.session_id = field("id").or(t.session_id);
                if t.first_cwd.is_none() {
                    t.first_cwd = field("cwd");
                }
            }
            "turn_context" => {
                if t.first_cwd.is_none() {
                    t.first_cwd = field("cwd");
                }
                if let Some(a) = policy_word(payload.get("approval_policy")) {
                    t.permission.approval = Some(a);
                }
                if let Some(b) = policy_word(payload.get("sandbox_policy")) {
                    t.permission.sandbox = Some(b);
                }
            }
            "response_item" if payload.get("type").and_then(Value::as_str) == Some("message") => {
                let content = payload.get("content").unwrap_or(&Value::Null);
                match payload.get("role").and_then(Value::as_str) {
                    Some("user") => {
                        if let Some(x) = person_text(&text_parts(content, "input_text")) {
                            t.last_prompt = x;
                            t.prompts += 1;
                            let at = ts(&line_v);
                            if at != 0 {
                                t.spoke = at;
                            }
                        }
                    }
                    Some("assistant") => {
                        let x = text_parts(content, "output_text");
                        if !x.trim().is_empty() {
                            x.trim().clone_into(&mut t.last_said);
                            let at = ts(&line_v);
                            if at != 0 {
                                t.spoke = at;
                            }
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    t
}

/// Read a pi session file.
pub fn pi(text: &str, partial: bool) -> Transcript {
    let mut t = Transcript::default();
    for (i, line) in text.lines().enumerate() {
        if partial && i == 0 {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if let Some(x) = v.get("timestamp").and_then(Value::as_str) {
            t.last_ts = Some(x.to_owned());
        }
        let field = |k: &str| {
            v.get(k)
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        };
        match v.get("type").and_then(Value::as_str).unwrap_or("") {
            "session" => {
                t.session_id = field("id").or(t.session_id);
                if t.first_cwd.is_none() {
                    t.first_cwd = field("cwd");
                }
            }
            "message" => {
                let m = v.get("message").unwrap_or(&Value::Null);
                let content = m.get("content").unwrap_or(&Value::Null);
                let at = ts(&v);
                match m.get("role").and_then(Value::as_str) {
                    Some("user") => {
                        if let Some(x) = person_text(&text_parts(content, "text")) {
                            t.last_prompt = x;
                            t.prompts += 1;
                            if at != 0 {
                                t.spoke = at;
                            }
                        }
                    }
                    Some("assistant") => {
                        let x = text_parts(content, "text");
                        if !x.trim().is_empty() {
                            x.trim().clone_into(&mut t.last_said);
                            if at != 0 {
                                t.spoke = at;
                            }
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    t
}

/// The session id in a pi session file name (`<time>_<id>.jsonl`).
pub fn pi_id_from_name(name: &str) -> Option<&str> {
    let stem = name.strip_suffix(".jsonl")?;
    let id = stem.rsplit_once('_')?.1;
    (!id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')).then_some(id)
}

/// The session id in a Codex rollout file name
/// (`rollout-2026-11-12T10-00-00-<uuid>.jsonl`).
pub fn codex_id_from_name(name: &str) -> Option<&str> {
    let stem = name.strip_prefix("rollout-")?.strip_suffix(".jsonl")?;
    // The id is the trailing UUID: 36 characters.
    let id = stem.get(stem.len().checked_sub(36)?..)?;
    (id.len() == 36 && id.chars().all(|c| c.is_ascii_hexdigit() || c == '-')).then_some(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pi_reads_header_prompts_and_replies() {
        let text = [
            r#"{"type":"session","version":3,"id":"0198abcd-1111-2222","timestamp":"2026-11-12T10:00:00.000Z","cwd":"/w/repo"}"#,
            r#"{"type":"model_change","id":"a1","parentId":null,"timestamp":"2026-11-12T10:00:01.000Z","provider":"ollama","modelId":"m"}"#,
            r#"{"type":"message","id":"a2","parentId":"a1","timestamp":"2026-11-12T10:00:02.000Z","message":{"role":"user","content":[{"type":"text","text":"fix   the build"}],"timestamp":1}}"#,
            r#"{"type":"message","id":"a3","parentId":"a2","timestamp":"2026-11-12T10:00:05.000Z","message":{"role":"assistant","content":[{"type":"thinking","thinking":"x"},{"type":"text","text":" Done. "},{"type":"toolCall","id":"t","name":"bash","arguments":{}}]}}"#,
            r#"{"type":"message","id":"a4","parentId":"a3","timestamp":"2026-11-12T10:00:06.000Z","message":{"role":"toolResult","toolCallId":"t","content":[{"type":"text","text":"ok"}]}}"#,
            "not json",
            r#"{"type":"message","id":"a5","parentId":"a4","timestamp":"2026-11-12T10:00:07.000Z","message":{"role":"custom","customType":"foremain","content":"bus"}}"#,
        ]
        .join("\n");
        let t = pi(&text, false);
        assert_eq!(t.session_id.as_deref(), Some("0198abcd-1111-2222"));
        assert_eq!(t.first_cwd.as_deref(), Some("/w/repo"));
        assert_eq!((t.prompts, t.last_prompt.as_str()), (1, "fix the build"));
        assert_eq!(t.last_said, "Done.");
        assert_eq!(t.last_ts.as_deref(), Some("2026-11-12T10:00:07.000Z"));
        assert!(t.spoke > 0);
        // A tail that starts mid-line drops its first, cut line.
        let tail = &text[text.find("\"message\"").unwrap()..];
        assert_eq!(pi(tail, true).session_id, None);
        assert_eq!(
            pi_id_from_name("2026-11-12T10-00-00-000Z_0198abcd-1111-2222.jsonl"),
            Some("0198abcd-1111-2222")
        );
        assert_eq!(pi_id_from_name("x.json"), None);
    }

    #[test]
    fn claude_reads_prompts_replies_and_mode() {
        let text = r#"{"type":"permission-mode","permissionMode":"default","sessionId":"s"}
{"type":"user","message":{"role":"user","content":"<command-name>/clear</command-name>"},"timestamp":"2027-01-15T07:00:00.000Z","cwd":"/w"}
{"type":"user","message":{"role":"user","content":"fix   the build"},"timestamp":"2027-01-15T07:01:00.000Z","cwd":"/w","permissionMode":"acceptEdits"}
{"type":"assistant","message":{"content":[{"type":"thinking","thinking":"x"},{"type":"text","text":" Fixed. "}]},"timestamp":"2027-01-15T07:02:00.000Z"}
{"type":"user","message":{"role":"user","content":[{"type":"tool_result","content":"ok"}]},"timestamp":"2027-01-15T07:03:00.000Z"}
{"type":"user","isSidechain":true,"message":{"role":"user","content":"sub prompt"},"timestamp":"2027-01-15T07:04:00.000Z"}
{"type":"user","isMeta":true,"message":{"role":"user","content":"meta"}}
not json
{"type":"ai-title","aiTitle":"Build fix","sessionId":"s"}"#;
        let t = claude(text, false);
        assert_eq!(t.last_prompt, "fix the build");
        assert_eq!(t.prompts, 1);
        assert_eq!(t.last_said, "Fixed.");
        assert_eq!(t.permission.mode.as_deref(), Some("acceptEdits"));
        assert_eq!(t.first_cwd.as_deref(), Some("/w"));
        assert_eq!(t.title.as_deref(), Some("Build fix"));
        assert_eq!(
            t.spoke,
            Timestamp::parse("2027-01-15T07:02:00Z").unwrap().unix
        );
        assert_eq!(
            claude(text, true).permission.mode.as_deref(),
            Some("acceptEdits")
        );
        let renamed = r#"{"type":"custom-title","customTitle":"release prep","sessionId":"s"}
{"type":"ai-title","aiTitle":"Changelog and version bump","sessionId":"s"}"#;
        assert_eq!(
            claude(renamed, false).title.as_deref(),
            Some("release prep"),
            "a title a person set wins over a later automatic one"
        );
    }

    #[test]
    fn codex_reads_rollout() {
        let text = r#"{"timestamp":"2027-01-15T07:00:00.000Z","type":"session_meta","payload":{"id":"0193a1b2-c3d4-7e8f-9a0b-1c2d3e4f5a6b","cwd":"/w","originator":"codex_cli_rs","cli_version":"0.167.0"}}
{"timestamp":"2027-01-15T07:00:01.000Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"<environment_context>x</environment_context>"}]}}
{"timestamp":"2027-01-15T07:00:02.000Z","type":"turn_context","payload":{"cwd":"/w","approval_policy":"on-request","sandbox_policy":{"mode":"workspace-write"},"model":"m"}}
{"timestamp":"2027-01-15T07:00:03.000Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"add a test"}]}}
{"timestamp":"2027-01-15T07:00:09.000Z","type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Added."}]}}"#;
        let t = codex(text);
        assert_eq!(
            t.session_id.as_deref(),
            Some("0193a1b2-c3d4-7e8f-9a0b-1c2d3e4f5a6b")
        );
        assert_eq!(
            (t.prompts, t.last_prompt.as_str(), t.last_said.as_str()),
            (1, "add a test", "Added.")
        );
        assert_eq!(t.permission.approval.as_deref(), Some("on-request"));
        assert_eq!(t.permission.sandbox.as_deref(), Some("workspace-write"));
        assert_eq!(
            codex_id_from_name(
                "rollout-2027-01-15T07-00-00-0193a1b2-c3d4-7e8f-9a0b-1c2d3e4f5a6b.jsonl"
            ),
            Some("0193a1b2-c3d4-7e8f-9a0b-1c2d3e4f5a6b")
        );
        assert_eq!(codex_id_from_name("x.jsonl"), None);
    }
}
