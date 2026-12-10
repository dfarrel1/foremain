//! One reader per harness store (design 35.2): read-only, tolerant (a line
//! that does not parse is skipped), each turning a session file into a
//! [`Session`]. Discovery finds the files and says which stores were found,
//! read or skipped.

use foremain_adapters::{Harness, HarnessExt as _};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde_json::{Value, json};

use super::habits;
use super::model::{
    ModelCall, Session, ToolCall, ToolKind, added_lines, collapse, patch_added_lines, text_flags,
};
use crate::usage::Activity;

/// A person's prompt that is not one: harness-injected context, an
/// interruption, a continuation preamble.
fn real_prompt(text: &str) -> bool {
    let t = text.trim_start();
    !(t.is_empty()
        || t.starts_with('<')
        || t.starts_with("[Request interrupted")
        || t.starts_with("This session is being continued")
        || t.starts_with("Caveat:"))
}

fn ts_of(v: &Value) -> Option<i64> {
    let s = v.get("timestamp")?.as_str()?;
    foremain_core::time::Timestamp::parse(s).map(|t| t.unix)
}

fn str_of<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

fn u(v: &Value, k: &str) -> u64 {
    v.get(k).and_then(Value::as_u64).unwrap_or(0)
}

/// Text of a tool result's content (string or text parts).
fn result_text(c: &Value) -> String {
    match c {
        Value::String(s) => s.clone(),
        Value::Array(a) => a
            .iter()
            .filter_map(|x| x.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// A guard hook refused the call: foremAIn's refusal ends with its one-shot
/// override line (13.3); its predecessor's with `AGENT_ALLOW_...=1`.
fn refused_by_foremain(text: &str) -> bool {
    text.contains("FOREMAIN_ALLOW=")
        || (text.contains("PreToolUse") && text.contains("AGENT_ALLOW_"))
}

fn tool_of(name: &str, input: &Value) -> (ToolKind, &'static str) {
    let msg = json!({"content": [{"type": "tool_use", "name": name, "input": input}]});
    let activity = Activity::of_message(&msg).name();
    let kind = match name {
        "Bash" => ToolKind::Shell {
            cmd: collapse(input.get("command").and_then(Value::as_str).unwrap_or("")),
        },
        "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => {
            let (tests, weakened) = claude_test_edits(name, input);
            ToolKind::Edit {
                lines: claude_edit_lines(name, input),
                tests,
                weakened,
            }
        }
        _ => ToolKind::Other,
    };
    (kind, activity)
}

/// Lines a Claude Code edit tool added (counted, never kept).
fn claude_edit_lines(name: &str, input: &Value) -> u64 {
    let pair = |v: &Value| {
        added_lines(
            v.get("old_string").and_then(Value::as_str).unwrap_or(""),
            v.get("new_string").and_then(Value::as_str).unwrap_or(""),
        )
    };
    match name {
        "Write" => str_of(input, "content").lines().count() as u64,
        "MultiEdit" => input
            .get("edits")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(pair)
            .sum(),
        "NotebookEdit" => str_of(input, "new_source").lines().count() as u64,
        _ => pair(input),
    }
}

/// Test files a Claude Code edit tool changed, and how many of those
/// changes weaken a test (counted, never kept).
fn claude_test_edits(name: &str, input: &Value) -> (u32, u32) {
    let path = input
        .get("file_path")
        .or_else(|| input.get("notebook_path"))
        .and_then(Value::as_str)
        .unwrap_or("");
    if !habits::is_test_path(path) {
        return (0, 0);
    }
    let weak = |v: &Value| {
        habits::weakens_test(
            v.get("old_string").and_then(Value::as_str).unwrap_or(""),
            v.get("new_string")
                .or_else(|| v.get("content"))
                .and_then(Value::as_str)
                .unwrap_or(""),
        )
    };
    let weakened = match name {
        "MultiEdit" => input
            .get("edits")
            .and_then(Value::as_array)
            .is_some_and(|a| a.iter().any(weak)),
        _ => weak(input),
    };
    (1, u32::from(weakened))
}

fn patch_edit(patch: &str) -> ToolKind {
    let (tests, weakened) = habits::patch_test_edits(patch);
    ToolKind::Edit {
        lines: patch_added_lines(patch),
        tests: u32::try_from(tests).unwrap_or(u32::MAX),
        weakened: u32::try_from(weakened).unwrap_or(u32::MAX),
    }
}

fn shell_tool(cmd: &str, start: i64, call: Option<usize>) -> ToolCall {
    ToolCall {
        start,
        end: None,
        activity: Activity::of_shell(cmd).name(),
        kind: ToolKind::Shell { cmd: collapse(cmd) },
        failed: false,
        refused: false,
        call,
    }
}

/// Read one Claude Code transcript. `subagent` drops its prompts: a
/// subagent's brief is not its person speaking.
#[allow(clippy::too_many_lines, clippy::many_single_char_names)]
pub fn claude(text: &str, file_id: &str, subagent: bool) -> Session {
    let mut s = Session::new("claude-code", file_id);
    let mut keys: HashMap<String, usize> = HashMap::new();
    let mut uses: HashMap<String, usize> = HashMap::new();
    let mut last_agent: Option<i64> = None;
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let Some(ts) = ts_of(&v) else { continue };
        if let Some(id) = v.get("sessionId").and_then(Value::as_str)
            && s.id == file_id
            && !id.is_empty()
        {
            id.clone_into(&mut s.id);
        }
        let Some(m) = v.get("message") else { continue };
        let content = m.get("content");
        match str_of(&v, "type") {
            "assistant" => {
                let model = str_of(m, "model");
                if model == "<synthetic>" {
                    let text = content
                        .and_then(Value::as_array)
                        .and_then(|a| a.first())
                        .and_then(|c| c.get("text"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    if crate::sessions::accounts::claude_limit_notice(text).is_some() {
                        s.limits.push(ts);
                    }
                    continue;
                }
                last_agent = Some(ts);
                let key = format!("{}/{}", str_of(&v, "requestId"), str_of(m, "id"));
                let idx = *keys.entry(key).or_insert_with(|| {
                    s.calls.push(ModelCall {
                        ts,
                        model: model.to_owned(),
                        ..ModelCall::default()
                    });
                    s.calls.len() - 1
                });
                if let Some(us) = m.get("usage") {
                    let c = &mut s.calls[idx];
                    c.has_tokens = true;
                    c.input = u(us, "input_tokens");
                    c.cache_write = u(us, "cache_creation_input_tokens");
                    c.cache_read = u(us, "cache_read_input_tokens");
                    c.output = u(us, "output_tokens");
                }
                let a = Activity::of_message(m).name();
                let c = &mut s.calls[idx];
                if c.activity.is_none() || c.activity == Some("status") {
                    c.activity = Some(a);
                }
                for b in content.and_then(Value::as_array).into_iter().flatten() {
                    if str_of(b, "type") == "text" {
                        let f = text_flags(str_of(b, "text"));
                        if f != 0 {
                            s.texts.push((ts, f));
                        }
                    }
                    if str_of(b, "type") != "tool_use" {
                        continue;
                    }
                    let (kind, activity) =
                        tool_of(str_of(b, "name"), b.get("input").unwrap_or(&Value::Null));
                    s.tools.push(ToolCall {
                        start: ts,
                        end: None,
                        kind,
                        activity,
                        failed: false,
                        refused: false,
                        call: Some(idx),
                    });
                    uses.insert(str_of(b, "id").to_owned(), s.tools.len() - 1);
                }
            }
            "user" => {
                let mut had_result = false;
                if let Some(parts) = content.and_then(Value::as_array) {
                    for b in parts {
                        if str_of(b, "type") != "tool_result" {
                            continue;
                        }
                        had_result = true;
                        if let Some(&i) = uses.get(str_of(b, "tool_use_id")) {
                            let t = &mut s.tools[i];
                            t.end = Some(ts);
                            t.failed = b.get("is_error").and_then(Value::as_bool).unwrap_or(false);
                            let text = result_text(b.get("content").unwrap_or(&Value::Null));
                            t.refused = refused_by_foremain(&text);
                        }
                    }
                }
                if had_result {
                    last_agent = Some(ts);
                    continue;
                }
                if subagent
                    || v.get("isMeta").and_then(Value::as_bool) == Some(true)
                    || v.get("isSidechain").and_then(Value::as_bool) == Some(true)
                {
                    continue;
                }
                let text = match content {
                    Some(Value::String(t)) => t.clone(),
                    Some(c) => result_text(c),
                    None => String::new(),
                };
                if text.trim_start().starts_with("[Request interrupted") {
                    last_agent = None;
                    continue;
                }
                if !real_prompt(&text) {
                    continue;
                }
                if let Some(a) = last_agent.take()
                    && ts > a
                {
                    s.waits.push((a, ts));
                }
            }
            _ => {}
        }
    }
    s
}

/// Shell commands inside a Codex `exec` script: each
/// `exec_command({cmd:"..."})` string literal.
fn exec_script_commands(js: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = js;
    while let Some(i) = rest.find("exec_command(") {
        rest = &rest[i + "exec_command(".len()..];
        let Some(j) = rest.find("cmd") else { break };
        let after = rest[j + 3..]
            .trim_start()
            .trim_start_matches(':')
            .trim_start();
        let Some(q) = after
            .chars()
            .next()
            .filter(|c| matches!(c, '"' | '\'' | '`'))
        else {
            continue;
        };
        let mut cmd = String::new();
        let mut esc = false;
        for ch in after[1..].chars() {
            if esc {
                cmd.push(match ch {
                    'n' => '\n',
                    't' => '\t',
                    c => c,
                });
                esc = false;
            } else if ch == '\\' {
                esc = true;
            } else if ch == q {
                break;
            } else {
                cmd.push(ch);
            }
        }
        out.push(cmd);
    }
    out
}

fn codex_exit_failed(text: &str) -> bool {
    for key in ["exit_code:", "Exit code:", "\"exit_code\":"] {
        if let Some(i) = text.find(key) {
            let n: String = text[i + key.len()..]
                .trim_start()
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '-')
                .collect();
            if let Ok(n) = n.parse::<i64>() {
                return n != 0;
            }
        }
    }
    text.starts_with("Script failed") || text.contains("\nScript error:")
}

/// Read one Codex rollout file.
#[allow(clippy::too_many_lines, clippy::many_single_char_names)]
pub fn codex(text: &str, file_id: &str) -> Session {
    let mut s = Session::new("codex", file_id);
    let mut model = String::new();
    let mut by_call: HashMap<String, Vec<usize>> = HashMap::new();
    let mut responses: HashMap<String, usize> = HashMap::new();
    let mut token_counts: Vec<(i64, Value)> = Vec::new();
    let mut has_records = false;
    let mut last_end: Option<i64> = None;
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let Some(ts) = ts_of(&v) else { continue };
        let p = v.get("payload").unwrap_or(&Value::Null);
        match (str_of(&v, "type"), str_of(p, "type")) {
            ("session_meta", _) => {
                let id = str_of(p, "id");
                if !id.is_empty() {
                    id.clone_into(&mut s.id);
                }
            }
            ("turn_context", _) => {
                if let Some(m) = p.get("model").and_then(Value::as_str) {
                    m.clone_into(&mut model);
                }
            }
            ("event_msg", "thread_settings_applied") => {
                if let Some(m) = p.pointer("/thread_settings/model").and_then(Value::as_str) {
                    m.clone_into(&mut model);
                }
            }
            ("token_usage_record", _) => {
                has_records = true;
                let us = p.get("usage").unwrap_or(&Value::Null);
                let id = str_of(p, "response_id").to_owned();
                let call = codex_call(ts, &model, us);
                match responses.get(&id) {
                    Some(&i) if !id.is_empty() => s.calls[i] = call,
                    _ => {
                        s.calls.push(call);
                        responses.insert(id, s.calls.len() - 1);
                    }
                }
            }
            ("event_msg", "token_count") => {
                if let Some(last) = p.pointer("/info/last_token_usage") {
                    token_counts.push((ts, last.clone()));
                }
            }
            ("event_msg", "user_message") => {
                let text = str_of(p, "message");
                if real_prompt(text)
                    && let Some(a) = last_end.take()
                    && ts > a
                {
                    s.waits.push((a, ts));
                }
            }
            ("event_msg", "task_complete") => last_end = Some(ts),
            ("event_msg", "agent_message") => {
                let f = text_flags(str_of(p, "message"));
                if f != 0 {
                    s.texts.push((ts, f));
                }
            }
            ("response_item", "function_call") => {
                let name = str_of(p, "name");
                let args: Value =
                    serde_json::from_str(str_of(p, "arguments")).unwrap_or(Value::Null);
                let cmd = match (args.get("cmd"), args.get("command")) {
                    (Some(Value::String(c)), _) | (None, Some(Value::String(c))) => Some(c.clone()),
                    (None, Some(Value::Array(a))) => Some(
                        a.iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join(" "),
                    ),
                    _ => None,
                };
                let tool = match (name, cmd) {
                    ("exec_command" | "shell" | "shell_command" | "local_shell", Some(c)) => {
                        let c = c
                            .strip_prefix("bash -lc ")
                            .or_else(|| c.strip_prefix("bash -c "))
                            .map_or(c.clone(), |x| {
                                x.trim_matches(|ch| ch == '\'' || ch == '"').to_owned()
                            });
                        shell_tool(&c, ts, None)
                    }
                    ("apply_patch", _) => ToolCall {
                        start: ts,
                        end: None,
                        kind: patch_edit(
                            args.get("input")
                                .or_else(|| args.get("patch"))
                                .and_then(Value::as_str)
                                .unwrap_or_else(|| str_of(p, "arguments")),
                        ),
                        activity: "edit",
                        failed: false,
                        refused: false,
                        call: None,
                    },
                    _ => ToolCall {
                        start: ts,
                        end: None,
                        kind: ToolKind::Other,
                        activity: "tooling",
                        failed: false,
                        refused: false,
                        call: None,
                    },
                };
                s.tools.push(tool);
                by_call
                    .entry(str_of(p, "call_id").to_owned())
                    .or_default()
                    .push(s.tools.len() - 1);
            }
            ("response_item", "custom_tool_call") => {
                let input = str_of(p, "input");
                let mut idxs = Vec::new();
                if input.contains("apply_patch") || input.contains("*** Begin Patch") {
                    s.tools.push(ToolCall {
                        start: ts,
                        end: None,
                        kind: patch_edit(input),
                        activity: "edit",
                        failed: false,
                        refused: false,
                        call: None,
                    });
                    idxs.push(s.tools.len() - 1);
                }
                for c in exec_script_commands(input) {
                    s.tools.push(shell_tool(&c, ts, None));
                    idxs.push(s.tools.len() - 1);
                }
                by_call
                    .entry(str_of(p, "call_id").to_owned())
                    .or_default()
                    .extend(idxs);
            }
            ("response_item", "function_call_output" | "custom_tool_call_output") => {
                let text = match p.get("output") {
                    Some(Value::String(t)) => t.clone(),
                    Some(o) => result_text(o),
                    None => String::new(),
                };
                for &i in by_call.get(str_of(p, "call_id")).into_iter().flatten() {
                    let t = &mut s.tools[i];
                    t.end = Some(ts);
                    t.refused = refused_by_foremain(&text);
                    t.failed = t.refused || codex_exit_failed(&text);
                }
            }
            _ => {}
        }
    }
    if !has_records {
        for (ts, last) in token_counts {
            s.calls.push(codex_call(ts, &model, &last));
        }
    }
    s
}

fn codex_call(ts: i64, model: &str, us: &Value) -> ModelCall {
    let all = u(us, "input_tokens");
    let read = u(us, "cached_input_tokens");
    let write = u(us, "cache_write_input_tokens");
    ModelCall {
        ts,
        model: model.to_owned(),
        has_tokens: true,
        input: all.saturating_sub(read + write),
        cache_write: write,
        cache_read: read,
        output: u(us, "output_tokens"),
        activity: None,
    }
}

/// Read one pi session file.
#[allow(clippy::too_many_lines, clippy::many_single_char_names)]
pub fn pi(text: &str, file_id: &str) -> Session {
    let mut s = Session::new("pi", file_id);
    let mut uses: HashMap<String, usize> = HashMap::new();
    let mut last_agent: Option<i64> = None;
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let Some(ts) = ts_of(&v) else { continue };
        if str_of(&v, "type") == "session" {
            let id = str_of(&v, "id");
            if !id.is_empty() {
                id.clone_into(&mut s.id);
            }
            continue;
        }
        if str_of(&v, "type") != "message" {
            continue;
        }
        let m = v.get("message").unwrap_or(&Value::Null);
        match str_of(m, "role") {
            "user" => {
                let text = result_text(m.get("content").unwrap_or(&Value::Null));
                if real_prompt(&text)
                    && let Some(a) = last_agent.take()
                    && ts > a
                {
                    s.waits.push((a, ts));
                }
            }
            "assistant" => {
                last_agent = Some(ts);
                let provider = str_of(m, "provider");
                let model = if matches!(provider, "ollama" | "lmstudio" | "llama.cpp" | "local") {
                    format!("local/{}", str_of(m, "model"))
                } else {
                    str_of(m, "model").to_owned()
                };
                let us = m.get("usage");
                s.calls.push(ModelCall {
                    ts,
                    model,
                    has_tokens: us.is_some(),
                    input: us.map_or(0, |x| u(x, "input")),
                    cache_write: us.map_or(0, |x| u(x, "cacheWrite")),
                    cache_read: us.map_or(0, |x| u(x, "cacheRead")),
                    output: us.map_or(0, |x| u(x, "output")),
                    activity: None,
                });
                let ci = s.calls.len() - 1;
                for b in m
                    .get("content")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    if str_of(b, "type") == "text" {
                        let f = text_flags(str_of(b, "text"));
                        if f != 0 {
                            s.texts.push((ts, f));
                        }
                    }
                    if str_of(b, "type") != "toolCall" {
                        continue;
                    }
                    let args = b.get("arguments").unwrap_or(&Value::Null);
                    let tool = match str_of(b, "name") {
                        "bash" => shell_tool(str_of(args, "command"), ts, Some(ci)),
                        "edit" | "write" => ToolCall {
                            start: ts,
                            end: None,
                            kind: {
                                let new = if args.get("content").is_some() {
                                    str_of(args, "content")
                                } else {
                                    str_of(args, "newText")
                                };
                                let old = str_of(args, "oldText");
                                let is_test = habits::is_test_path(str_of(args, "path"));
                                ToolKind::Edit {
                                    lines: added_lines(old, new),
                                    tests: u32::from(is_test),
                                    weakened: u32::from(is_test && habits::weakens_test(old, new)),
                                }
                            },
                            activity: "edit",
                            failed: false,
                            refused: false,
                            call: Some(ci),
                        },
                        "read" => ToolCall {
                            start: ts,
                            end: None,
                            kind: ToolKind::Other,
                            activity: "read",
                            failed: false,
                            refused: false,
                            call: Some(ci),
                        },
                        _ => ToolCall {
                            start: ts,
                            end: None,
                            kind: ToolKind::Other,
                            activity: "tooling",
                            failed: false,
                            refused: false,
                            call: Some(ci),
                        },
                    };
                    if s.calls[ci].activity.is_none() {
                        s.calls[ci].activity = Some(tool.activity);
                    }
                    s.tools.push(tool);
                    uses.insert(str_of(b, "id").to_owned(), s.tools.len() - 1);
                }
                if s.calls[ci].activity.is_none() {
                    s.calls[ci].activity = Some("status");
                }
            }
            "toolResult" => {
                last_agent = Some(ts);
                if let Some(&i) = uses.get(str_of(m, "toolCallId")) {
                    let text = result_text(m.get("content").unwrap_or(&Value::Null));
                    let t = &mut s.tools[i];
                    t.end = Some(ts);
                    t.refused = refused_by_foremain(&text);
                    t.failed =
                        t.refused || m.get("isError").and_then(Value::as_bool).unwrap_or(false);
                }
            }
            _ => {}
        }
    }
    s
}

/// Where each store lives on this computer.
#[derive(Debug, Clone)]
pub struct Homes {
    /// The home directory.
    pub home: PathBuf,
    /// `CLAUDE_CONFIG_DIR`, else `~/.claude`.
    pub claude: PathBuf,
    /// `CODEX_HOME`, else `~/.codex`.
    pub codex: PathBuf,
    /// `HERMES_HOME`, else `~/.hermes`.
    pub hermes: PathBuf,
}

impl Homes {
    /// From these variables.
    pub fn from_vars(vars: &foremain_sys::ctx::Vars) -> Option<Self> {
        let home = PathBuf::from(vars.raw("HOME")?);
        let dir = |h: Harness, under: &str| {
            h.config_dir(&|k| vars.get(k).map(str::to_owned))
                .unwrap_or_else(|| home.join(under))
        };
        Some(Self {
            claude: dir(Harness::ClaudeCode, ".claude"),
            codex: dir(Harness::Codex, ".codex"),
            hermes: dir(Harness::Hermes, ".hermes"),
            home,
        })
    }

    /// Rooted at one directory, for tests.
    pub fn at(home: &Path) -> Self {
        Self {
            claude: home.join(".claude"),
            codex: home.join(".codex"),
            hermes: home.join(".hermes"),
            home: home.to_path_buf(),
        }
    }
}

/// The reader for a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// Claude Code main transcript.
    Claude,
    /// Claude Code subagent transcript.
    ClaudeSubagent,
    /// Codex rollout.
    Codex,
    /// pi session.
    Pi,
}

/// One harness's store, as discovery found it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Store {
    /// Harness name.
    pub harness: &'static str,
    /// Files to read, with their reader.
    pub files: Vec<(PathBuf, Format)>,
    /// Why it was not read, when it was not.
    pub skipped: Option<String>,
}

fn modified(p: &Path) -> Option<i64> {
    let t = std::fs::metadata(p).ok()?.modified().ok()?;
    let d = t.duration_since(SystemTime::UNIX_EPOCH).ok()?;
    i64::try_from(d.as_secs()).ok()
}

fn children(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut v: Vec<PathBuf> = rd.filter_map(Result::ok).map(|e| e.path()).collect();
    v.sort();
    v
}

fn jsonl_since(dir: &Path, since: i64, out: &mut Vec<PathBuf>) {
    for p in children(dir) {
        if p.extension().is_some_and(|e| e == "jsonl") && modified(&p).is_some_and(|m| m >= since) {
            out.push(p);
        }
    }
}

/// Find every store. A file last changed before `since` holds no event in
/// the window and is not opened.
pub fn discover(h: &Homes, since: i64) -> Vec<Store> {
    let mut stores = Vec::new();

    let projects = h.claude.join("projects");
    let mut files = Vec::new();
    if projects.is_dir() {
        for proj in children(&projects) {
            let mut main = Vec::new();
            jsonl_since(&proj, since, &mut main);
            files.extend(main.into_iter().map(|p| (p, Format::Claude)));
            for sess in children(&proj).into_iter().filter(|p| p.is_dir()) {
                let mut sub = Vec::new();
                jsonl_since(&sess.join("subagents"), since, &mut sub);
                files.extend(sub.into_iter().map(|p| (p, Format::ClaudeSubagent)));
            }
        }
    }
    stores.push(Store {
        harness: "claude-code",
        skipped: (!projects.is_dir()).then(|| "not found".to_owned()),
        files,
    });

    let sessions = h.codex.join("sessions");
    let mut files = Vec::new();
    if sessions.is_dir() {
        for y in children(&sessions) {
            for m in children(&y) {
                for d in children(&m) {
                    let mut f = Vec::new();
                    jsonl_since(&d, since, &mut f);
                    files.extend(f.into_iter().map(|p| (p, Format::Codex)));
                }
            }
        }
    }
    stores.push(Store {
        harness: "codex",
        skipped: (!sessions.is_dir()).then(|| "not found".to_owned()),
        files,
    });

    let pi = h.home.join(".pi/agent/sessions");
    let mut files = Vec::new();
    for d in children(&pi) {
        let mut f = Vec::new();
        jsonl_since(&d, since, &mut f);
        files.extend(f.into_iter().map(|p| (p, Format::Pi)));
    }
    stores.push(Store {
        harness: "pi",
        skipped: (!pi.is_dir()).then(|| "not found".to_owned()),
        files,
    });

    // Found and not read by this version (design 35.11, AU4).
    let later: [(&'static str, PathBuf); 5] = [
        ("gemini", h.home.join(".gemini/tmp")),
        ("hermes", h.hermes.join("state.db")),
        ("cursor-agent", h.home.join(".cursor/chats")),
        ("openclaw", h.home.join(".openclaw")),
        ("grok", h.home.join(".grok")),
    ];
    for (harness, path) in later {
        if path.exists() {
            stores.push(Store {
                harness,
                files: Vec::new(),
                skipped: Some("no reader yet".to_owned()),
            });
        }
    }
    stores
}

/// Drop the lines whose `"timestamp"` is before `not_before`, without
/// parsing them: a line goes only when its first and its last
/// `"timestamp":` value are both older (the top-level one is one of the
/// two in every store read here). A line with no timestamp is kept.
fn recent_lines(text: &str, not_before: i64) -> String {
    let cut = foremain_core::time::utc_seconds(not_before);
    let cut = cut.get(..19).unwrap_or("");
    let value = |line: &str, i: usize| -> Option<bool> {
        let rest = line[i + 12..].trim_start_matches([' ', '"']);
        let ts = rest.get(..19)?;
        (ts.as_bytes()[4] == b'-').then(|| ts < cut)
    };
    let mut out = String::with_capacity(text.len() / 2);
    for line in text.lines() {
        let key = "\"timestamp\":";
        let old = match (line.find(key), line.rfind(key)) {
            (Some(a), Some(b)) => value(line, a) == Some(true) && value(line, b) == Some(true),
            _ => false,
        };
        if !old {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

/// Read one file with its reader, skipping lines older than `not_before`.
/// The file id is its stem, used when the file names no session.
pub fn read(path: &Path, format: Format, not_before: i64) -> std::io::Result<Session> {
    let bytes = std::fs::read(path)?;
    let text = recent_lines(&String::from_utf8_lossy(&bytes), not_before);
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    Ok(match format {
        Format::Claude => claude(&text, stem, false),
        Format::ClaudeSubagent => {
            let parent = path
                .parent()
                .and_then(Path::parent)
                .and_then(|p| p.file_name())
                .and_then(|s| s.to_str())
                .unwrap_or(stem);
            let mut s = claude(&text, parent, true);
            s.waits.clear();
            s
        }
        Format::Codex => codex(&text, stem),
        Format::Pi => pi(&text, stem),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_calls_tools_waits_and_limits() {
        let t = r#"{"type":"user","sessionId":"s1","timestamp":"2026-12-01T10:00:00Z","message":{"role":"user","content":"fix the build"}}
{"type":"assistant","sessionId":"s1","requestId":"r1","timestamp":"2026-12-01T10:00:05Z","message":{"id":"m1","model":"claude-opus-5-5","content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"cargo  test"}}],"usage":{"input_tokens":10,"cache_creation_input_tokens":100,"cache_read_input_tokens":1000,"output_tokens":5}}}
{"type":"user","sessionId":"s1","timestamp":"2026-12-01T10:02:05Z","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","is_error":true,"content":"Exit code 101"}]}}
{"type":"assistant","sessionId":"s1","requestId":"r2","timestamp":"2026-12-01T10:02:10Z","message":{"id":"m2","model":"claude-opus-5-5","content":[{"type":"text","text":"done"}],"usage":{"input_tokens":1,"output_tokens":2}}}
{"type":"user","sessionId":"s1","timestamp":"2026-12-01T10:30:10Z","message":{"role":"user","content":"<command-name>/clear</command-name>"}}
{"type":"user","sessionId":"s1","timestamp":"2026-12-01T10:32:10Z","message":{"role":"user","content":"thanks"}}
{"type":"assistant","sessionId":"s1","timestamp":"2026-12-01T10:33:00Z","message":{"id":"x","model":"<synthetic>","content":[{"type":"text","text":"You've hit your session limit · resets 1pm"}]}}
not json"#;
        let s = claude(t, "file", false);
        assert_eq!(s.id, "s1");
        assert_eq!(s.calls.len(), 2);
        assert_eq!(s.calls[0].cache_read, 1000);
        assert_eq!(s.calls[0].activity, Some("build-test"));
        assert_eq!(s.calls[1].activity, Some("status"));
        assert_eq!(s.tools.len(), 1);
        assert_eq!(s.tools[0].shell(), Some("cargo test"));
        assert_eq!(s.tools[0].duration(), Some(120));
        assert!(s.tools[0].failed);
        assert_eq!(s.waits, vec![(t0(10, 2, 10), t0(10, 32, 10))]);
        assert_eq!(s.limits.len(), 1);
    }

    fn t0(h: i64, m: i64, sec: i64) -> i64 {
        foremain_core::time::Timestamp::parse("2026-12-01T00:00:00Z")
            .unwrap()
            .unix
            + h * 3600
            + m * 60
            + sec
    }

    #[test]
    fn codex_tokens_commands_and_refusals() {
        let t = r#"{"timestamp":"2026-12-01T10:00:00Z","type":"session_meta","payload":{"id":"cx1"}}
{"timestamp":"2026-12-01T10:00:00Z","type":"turn_context","payload":{"model":"gpt-5.5"}}
{"timestamp":"2026-12-01T10:00:01Z","type":"event_msg","payload":{"type":"user_message","message":"go"}}
{"timestamp":"2026-12-01T10:00:02Z","type":"response_item","payload":{"type":"function_call","name":"exec_command","arguments":"{\"cmd\":\"git reset --hard\"}","call_id":"c1"}}
{"timestamp":"2026-12-01T10:00:03Z","type":"response_item","payload":{"type":"function_call_output","call_id":"c1","output":"Refused. FOREMAIN_ALLOW=destructive-git <command>"}}
{"timestamp":"2026-12-01T10:00:04Z","type":"response_item","payload":{"type":"custom_tool_call","name":"exec","call_id":"c2","input":"const r = await tools.exec_command({cmd:\"cargo test -p x\",max_output_tokens:2000});"}}
{"timestamp":"2026-12-01T10:01:04Z","type":"response_item","payload":{"type":"custom_tool_call_output","call_id":"c2","output":[{"type":"input_text","text":"exit_code: 101"}]}}
{"timestamp":"2026-12-01T10:01:05Z","type":"token_usage_record","payload":{"response_id":"r1","usage":{"input_tokens":1000,"cached_input_tokens":800,"cache_write_input_tokens":0,"output_tokens":50}}}
{"timestamp":"2026-12-01T10:01:06Z","type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":1000}}}}
{"timestamp":"2026-12-01T10:01:07Z","type":"event_msg","payload":{"type":"task_complete"}}
{"timestamp":"2026-12-01T10:11:07Z","type":"event_msg","payload":{"type":"user_message","message":"again"}}"#;
        let s = codex(t, "f");
        assert_eq!(s.id, "cx1");
        assert_eq!(s.calls.len(), 1);
        assert_eq!((s.calls[0].input, s.calls[0].cache_read), (200, 800));
        assert_eq!(s.calls[0].model, "gpt-5.5");
        assert_eq!(s.tools.len(), 2);
        assert!(s.tools[0].refused);
        assert_eq!(s.tools[1].shell(), Some("cargo test -p x"));
        assert!(s.tools[1].failed);
        assert_eq!(s.tools[1].duration(), Some(60));
        assert_eq!(s.waits.len(), 1);
    }

    #[test]
    fn pi_messages() {
        let t = r#"{"type":"session","id":"p1","timestamp":"2026-12-01T10:00:00Z"}
{"type":"message","timestamp":"2026-12-01T10:00:01Z","message":{"role":"user","content":[{"type":"text","text":"hi"}]}}
{"type":"message","timestamp":"2026-12-01T10:00:02Z","message":{"role":"assistant","provider":"ollama","model":"qwen","content":[{"type":"toolCall","id":"a","name":"bash","arguments":{"command":"ls"}}],"usage":{"input":5,"output":1,"cacheRead":0,"cacheWrite":0}}}
{"type":"message","timestamp":"2026-12-01T10:00:04Z","message":{"role":"toolResult","toolCallId":"a","isError":false,"content":[{"type":"text","text":"x"}]}}"#;
        let s = pi(t, "f");
        assert_eq!(s.id, "p1");
        assert_eq!(s.calls[0].model, "local/qwen");
        assert_eq!(s.calls[0].activity, Some("read"));
        assert_eq!(s.tools[0].duration(), Some(2));
    }

    #[test]
    fn old_lines_are_dropped_before_parsing() {
        let t = "{\"timestamp\":\"2026-11-01T00:00:00.000Z\",\"a\":1}\n{\"timestamp\":\"2026-12-02T00:00:00Z\",\"a\":2}\n{\"x\":3}\n";
        let cut = foremain_core::time::Timestamp::parse("2026-12-01T00:00:00Z")
            .unwrap()
            .unix;
        assert_eq!(
            recent_lines(t, cut),
            "{\"timestamp\":\"2026-12-02T00:00:00Z\",\"a\":2}\n{\"x\":3}\n"
        );
    }

    #[test]
    fn exec_scripts_yield_their_commands() {
        let js = "await tools.exec_command({cmd:\"a \\\"b\\\"\"}); await tools.exec_command({ cmd: 'c' });";
        assert_eq!(
            exec_script_commands(js),
            vec!["a \"b\"".to_owned(), "c".to_owned()]
        );
    }
}
