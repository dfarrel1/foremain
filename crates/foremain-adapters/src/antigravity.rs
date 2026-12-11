//! The Antigravity (`agy`) adapter: `.agents/hooks.json` (project) or
//! `~/.gemini/config/hooks.json` (user) calls
//! `foremain hook --harness antigravity <event>` with Antigravity's
//! camelCase protojson payload on standard input.
//!
//! | Antigravity hook | Core event |
//! |---|---|
//! | `SessionStart` | `session.start` |
//! | `PreInvocation` | `prompt.submit` |
//! | `PreToolUse` | `tool.before` |
//! | `Stop` | `turn.end` |
//!
//! Output: Antigravity reads a JSON object from standard output on exit 0.
//! When foremAIn has nothing to say it prints nothing at all:
//! - `PreToolUse`: `{"decision":"deny","reason":...}` to refuse, otherwise
//!   empty output, which leaves the call to agy's own permission system.
//!   foremAIn never returns `"allow"`: in Antigravity that approves the tool
//!   call past the person's own permission prompt (design 10: the harness's
//!   permission system stays the first line). Never `{}` either: agy 1.5.21
//!   treats `{}` and `{"decision":""}` from a `PreToolUse` hook as a refusal
//!   with no reason, so `{}` would block every matched call. Measured with
//!   `agy -p --mode accept-edits` and a probe hook: empty output and
//!   `{"decision":"ask"}` let a write proceed; `{}` and `{"decision":""}`
//!   denied it.
//! - `SessionStart` / `PreInvocation`: `{"injectSteps":[{"systemMessage":{"systemMessage":...}}]}`.
//!   `PreInvocation` runs before every model call of a turn
//!   (`invocationNum` 0, 1, ...), not once per prompt.
//! - `Stop`: `{"decision":"continue","reason":...}` to send the agent back.
//!
//! Event names, payload fields and output shapes are those of agy's own
//! hook reference (`agy-customizations/docs/hooks.md`) and of payloads
//! recorded from agy 1.5.21 (`tests/fixtures/antigravity/1.5.21/`): shell
//! commands arrive as `run_command` (`CommandLine`), file writes as
//! `write_file` (`Path`, `Content`, `Overwrite`) and `edit_file` (`Path`,
//! `Target`, `Replacement`); reads as `read_file`, which is not wired.

use foremain_core::event::{Event, EventKind, Outcome, Tool};
use serde_json::{Map, Value, json};

use crate::Rendered;
use crate::common::{self, first_bool, first_str, str_field};

/// The harness name on the command line.
pub const HARNESS: &str = foremain_core::harness::Harness::Antigravity.name();

/// What foremAIn knows about this harness ([`crate::HarnessSpec`]).
pub const SPEC: crate::HarnessSpec = crate::HarnessSpec {
    harness: foremain_core::harness::Harness::Antigravity,
    program: "agy",
    target_version: Some(TARGET_VERSION),
    pre_tool_matcher: Some(PRE_TOOL_MATCHER),
    parse_input,
    render,
    parsed_tools,
    transcript: None,
    skills_dir: Some(".gemini/config/skills"),
    scratch_root: None,
    config_dir: None,
    launch: None,
    project_instructions: &["AGENTS.md"],
    transcript_dir: None,
    delivery: None,
    claude_shaped_hook_input: false,
    account_dirs: None,
    session_account: None,
};

/// The agy version whose hook reference and tool names this adapter follows.
pub const TARGET_VERSION: &str = "1.5.21";

/// The top-level named hook key foremAIn owns in `hooks.json`.
pub const HOOK_KEY: &str = "foremain";

/// The MCP server entry foremAIn owns in `mcp_config.json`.
pub const MCP_SERVER_KEY: &str = "foremain-bus";

/// The command prefix every foremAIn entry in `hooks.json` starts with.
pub const COMMAND_PREFIX: &str = "foremain hook --harness antigravity ";

/// Antigravity tools that write a file, and the argument fields naming it.
const WRITE_TOOLS: &[(&str, &[&str])] = &[
    ("write_file", &["Path", "path"]),
    ("edit_file", &["Path", "path"]),
];

/// Tool matcher regex wired on `PreToolUse`: agy's shell tool and its two
/// file-writing tools.
pub const PRE_TOOL_MATCHER: &str = "^(run_command|write_file|edit_file)$";

/// The tool names this adapter turns into a shell command or a file write.
pub fn parsed_tools() -> Vec<&'static str> {
    std::iter::once("run_command")
        .chain(WRITE_TOOLS.iter().map(|(t, _)| *t))
        .collect()
}

/// Antigravity's hook name for a core event. agy has no compaction or
/// session-end hook; those two names are never wired (see [`wiring`]).
pub fn hook_name(kind: EventKind) -> &'static str {
    match kind {
        EventKind::SessionStart => "SessionStart",
        EventKind::PromptSubmit => "PreInvocation",
        EventKind::ToolBefore => "PreToolUse",
        EventKind::TurnEnd => "Stop",
        EventKind::ContextCompact => "PreCompact",
        EventKind::SessionEnd => "SessionEnd",
    }
}

/// Parse Antigravity's camelCase hook JSON for `kind`. Unknown fields are
/// ignored; empty input is an event with nothing known.
pub fn parse_input(kind: EventKind, input: &str) -> Result<Event, String> {
    let mut ev = Event::new(kind);
    let Some(v) = common::object(input)? else {
        return Ok(ev);
    };
    ev.session_id = first_str(&v, &["conversationId", "session_id"]);
    ev.cwd = str_field(&v, "cwd").or_else(|| {
        v.get("workspacePaths")
            .and_then(Value::as_array)
            .and_then(|a| a.first())
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    });
    ev.transcript = first_str(&v, &["transcriptPath", "transcript_path"]);
    ev.continuing = first_bool(&v, &["continuationActive", "continuation_active"]);
    if kind == EventKind::ToolBefore {
        let tc = v.get("toolCall").unwrap_or(&Value::Null);
        let name = str_field(tc, "name").unwrap_or_default();
        let args = tc.get("args").unwrap_or(&Value::Null);
        if name == "run_command" {
            let cmd = first_str(args, &["CommandLine", "command"]).unwrap_or_default();
            if let Some(cwd) = str_field(args, "Cwd") {
                ev.cwd = Some(cwd);
            }
            ev.tool = Some(Tool::Shell { command: cmd });
        } else if let Some((_, fields)) = WRITE_TOOLS.iter().find(|(t, _)| *t == name) {
            let path = fields.iter().find_map(|f| str_field(args, f));
            ev.tool = Some(match path {
                Some(path) => Tool::Write { tool: name, path },
                None => Tool::Other { name },
            });
        } else {
            ev.tool = Some(Tool::Other { name });
        }
    }
    Ok(ev)
}

/// Render an outcome as Antigravity expects it for `kind`: a JSON object
/// when foremAIn has something to say, otherwise nothing (see the module
/// docs for why never `{}`).
pub fn render(kind: EventKind, outcome: &Outcome) -> Rendered {
    let val = match kind {
        // Never "allow" and never `{}` (see the module docs).
        EventKind::ToolBefore => outcome
            .refusal
            .as_ref()
            .map(|r| json!({ "decision": "deny", "reason": r.text })),
        EventKind::SessionStart | EventKind::PromptSubmit => {
            let parts: Vec<&str> = outcome
                .notices
                .iter()
                .chain(&outcome.context)
                .map(String::as_str)
                .collect();
            (!parts.is_empty()).then(|| {
                json!({
                    "injectSteps": [{
                        "systemMessage": {
                            "systemMessage": parts.join("\n\n"),
                        }
                    }]
                })
            })
        }
        EventKind::TurnEnd => outcome
            .send_back
            .as_ref()
            .map(|reason| json!({ "decision": "continue", "reason": reason })),
        EventKind::ContextCompact | EventKind::SessionEnd => None,
    };
    val.map_or_else(Rendered::default, |v| Rendered {
        stdout: format!("{v}\n"),
        stderr: String::new(),
        exit: 0,
    })
}

/// The command a wired event runs.
pub fn command_for(kind: EventKind) -> String {
    format!("{COMMAND_PREFIX}{}", kind.name())
}

/// The events wired in Antigravity's `hooks.json`.
pub fn wiring() -> Vec<(&'static str, EventKind, u32)> {
    vec![
        ("SessionStart", EventKind::SessionStart, 30),
        ("PreInvocation", EventKind::PromptSubmit, 30),
        ("PreToolUse", EventKind::ToolBefore, 30),
        ("Stop", EventKind::TurnEnd, 30),
    ]
}

/// The `"foremain"` hook entry written into `hooks.json`, built from
/// [`wiring`]: flat hook lists, except `PreToolUse`, whose hooks sit in a
/// group with the matcher.
pub fn hook_entry() -> Value {
    let mut entry = Map::new();
    for (hook, kind, timeout) in wiring() {
        let h = json!({ "type": "command", "command": command_for(kind), "timeout": timeout });
        let list = if kind == EventKind::ToolBefore {
            json!([{ "matcher": PRE_TOOL_MATCHER, "hooks": [h] }])
        } else {
            json!([h])
        };
        entry.insert(hook.into(), list);
    }
    Value::Object(entry)
}

/// A full standalone `hooks.json` document containing only foremAIn's entry.
pub fn hooks_json() -> Value {
    json!({ HOOK_KEY: hook_entry() })
}

/// Remove only foremAIn's top-level `"foremain"` hook entry from `hooks.json`.
pub fn strip_hooks(doc: &mut Value) {
    if let Some(obj) = doc.as_object_mut() {
        obj.remove(HOOK_KEY);
    }
}

/// The `"enabled"` value of foremAIn's entry in `hooks.json`: `Some(false)`
/// when the person turned the entry off, `None` when it is unset (agy's
/// default is on) or the entry is absent.
pub fn enabled(doc: &Value) -> Option<bool> {
    doc.get(HOOK_KEY)?.get("enabled")?.as_bool()
}

/// What [`merge_hooks`] did with a person's `"enabled": false`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Disabled {
    /// The entry was not turned off.
    No,
    /// It was turned off and stays off.
    Kept,
    /// It was turned off and `force_enable` turned it back on.
    Cleared,
}

/// Insert or update foremAIn's top-level `"foremain"` entry in `hooks.json`,
/// preserving every other named hook untouched. A person's
/// `"enabled": false` on the entry is kept unless `force_enable`.
pub fn merge_hooks(doc: &mut Value, force_enable: bool) -> Result<Disabled, String> {
    let off = enabled(doc) == Some(false);
    let Some(obj) = doc.as_object_mut() else {
        return Err("the file is not a JSON object".into());
    };
    let mut entry = hook_entry();
    if off && !force_enable {
        entry["enabled"] = Value::Bool(false);
    }
    obj.insert(HOOK_KEY.into(), entry);
    Ok(match (off, force_enable) {
        (false, _) => Disabled::No,
        (true, false) => Disabled::Kept,
        (true, true) => Disabled::Cleared,
    })
}

/// Which wired events `hooks.json` carries under `"foremain"`, and which it lacks.
pub fn wired_events(doc: &Value) -> (Vec<&'static str>, Vec<&'static str>) {
    let (mut have, mut lack) = (Vec::new(), Vec::new());
    let entry = &doc[HOOK_KEY];
    for (hook, kind, _) in wiring() {
        let want_cmd = command_for(kind);
        let ok = if hook == "PreToolUse" {
            entry[hook].as_array().is_some_and(|arr| {
                arr.iter().any(|g| {
                    g.get("matcher").and_then(Value::as_str) == Some(PRE_TOOL_MATCHER)
                        && g["hooks"].as_array().is_some_and(|hs| {
                            hs.iter()
                                .any(|h| h["command"].as_str() == Some(want_cmd.as_str()))
                        })
                })
            })
        } else {
            entry[hook].as_array().is_some_and(|hs| {
                hs.iter()
                    .any(|h| h["command"].as_str() == Some(want_cmd.as_str()))
            })
        };
        if ok { have.push(hook) } else { lack.push(hook) }
    }
    (have, lack)
}

/// Insert or update `"foremain-bus"` in `mcp_config.json`, preserving all
/// foreign MCP servers.
pub fn merge_mcp(doc: &mut Value, binary: &str) -> Result<(), String> {
    let Some(obj) = doc.as_object_mut() else {
        return Err("the file is not a JSON object".into());
    };
    let servers = obj
        .entry("mcpServers")
        .or_insert_with(|| Value::Object(Map::new()));
    let Some(servers) = servers.as_object_mut() else {
        return Err("its \"mcpServers\" key is not an object".into());
    };
    servers.insert(
        MCP_SERVER_KEY.into(),
        json!({
            "command": binary,
            "args": ["bus", "mcp"],
        }),
    );
    Ok(())
}

/// Remove only `"foremain-bus"` from `mcp_config.json`.
pub fn strip_mcp(doc: &mut Value) {
    let Some(servers) = doc.get_mut("mcpServers").and_then(Value::as_object_mut) else {
        return;
    };
    servers.remove(MCP_SERVER_KEY);
    if servers.is_empty()
        && let Some(obj) = doc.as_object_mut()
    {
        obj.remove("mcpServers");
    }
}

/// True when `mcp_config.json` wires `"foremain-bus"`.
pub fn mcp_wired(doc: &Value) -> bool {
    doc["mcpServers"][MCP_SERVER_KEY]
        .get("args")
        .and_then(Value::as_array)
        .is_some_and(|a| {
            a.iter().filter_map(Value::as_str).collect::<Vec<_>>() == vec!["bus", "mcp"]
        })
}

#[cfg(test)]
mod tests {
    use foremain_core::guard::{GuardId, Refusal};

    use super::*;

    #[test]
    fn parses_run_command_and_file_writes() {
        let e = parse_input(
            EventKind::ToolBefore,
            r#"{"conversationId":"c-1","cwd":"/w","hookEventName":"PreToolUse","toolCall":{"id":"t1","name":"run_command","args":{"CommandLine":"git reset --hard"}}}"#,
        )
        .unwrap();
        assert_eq!(e.session_id.as_deref(), Some("c-1"));
        assert_eq!(e.cwd.as_deref(), Some("/w"));
        assert_eq!(
            e.tool,
            Some(Tool::Shell {
                command: "git reset --hard".into()
            })
        );

        let e = parse_input(
            EventKind::ToolBefore,
            r#"{"conversationId":"c-1","workspacePaths":["/ws"],"toolCall":{"name":"write_file","args":{"Path":"/ws/a.rs"}}}"#,
        )
        .unwrap();
        assert_eq!(e.cwd.as_deref(), Some("/ws"));
        assert!(matches!(e.tool, Some(Tool::Write { ref path, .. }) if path == "/ws/a.rs"));

        let e = parse_input(
            EventKind::ToolBefore,
            r#"{"toolCall":{"name":"edit_file","args":{"Path":"/ws/b.rs"}}}"#,
        )
        .unwrap();
        assert!(matches!(e.tool, Some(Tool::Write { ref path, .. }) if path == "/ws/b.rs"));

        let e = parse_input(
            EventKind::ToolBefore,
            r#"{"toolCall":{"name":"read_file","args":{"Path":"/ws/b.rs"}}}"#,
        )
        .unwrap();
        assert!(matches!(e.tool, Some(Tool::Other { .. })));

        let e = parse_input(
            EventKind::TurnEnd,
            r#"{"conversationId":"c-1","continuation_active":true}"#,
        )
        .unwrap();
        assert!(e.continuing);
    }

    #[test]
    fn matcher_covers_exactly_the_tools_parsed() {
        let re = PRE_TOOL_MATCHER
            .trim_start_matches("^(")
            .trim_end_matches(")$");
        let mut wired: Vec<&str> = re.split('|').collect();
        wired.sort_unstable();
        let mut parsed: Vec<&str> = WRITE_TOOLS.iter().map(|(t, _)| *t).collect();
        parsed.push("run_command");
        parsed.sort_unstable();
        assert_eq!(wired, parsed);
    }

    #[test]
    fn renders_decisions_context_and_stop() {
        let o = Outcome {
            refusal: Some(Refusal {
                guard: GuardId::DestructiveGit,
                what: "x".into(),
                text: "Refused: x".into(),
            }),
            ..Outcome::default()
        };
        let r = render(EventKind::ToolBefore, &o);
        assert_eq!(r.exit, 0);
        let v: Value = serde_json::from_str(&r.stdout).unwrap();
        assert_eq!(v["decision"], "deny");
        assert_eq!(v["reason"], "Refused: x");

        // No refusal prints nothing: never "allow" (that skips the person's
        // prompt) and never `{}` (agy 1.5.21 reads that as a refusal).
        for kind in EventKind::ALL {
            assert_eq!(render(kind, &Outcome::default()), Rendered::default());
        }

        let o = Outcome {
            context: vec!["bus msg".into()],
            notices: vec!["cold start".into()],
            ..Outcome::default()
        };
        let r = render(EventKind::SessionStart, &o);
        let v: Value = serde_json::from_str(&r.stdout).unwrap();
        assert_eq!(
            v["injectSteps"][0]["systemMessage"]["systemMessage"],
            "cold start\n\nbus msg"
        );

        let o = Outcome {
            send_back: Some("check red".into()),
            ..Outcome::default()
        };
        let r = render(EventKind::TurnEnd, &o);
        let v: Value = serde_json::from_str(&r.stdout).unwrap();
        assert_eq!(v["decision"], "continue");
        assert_eq!(v["reason"], "check red");
    }

    #[test]
    fn merge_and_strip_preserve_foreign_hooks_and_mcp() {
        let mut hooks = json!({"my-hook": {"Stop": [{"type": "command", "command": "echo hi"}]}});
        let orig = hooks.clone();
        assert_eq!(merge_hooks(&mut hooks, false).unwrap(), Disabled::No);
        let (have, lack) = wired_events(&hooks);
        assert_eq!(have.len(), 4);
        assert_eq!(lack, Vec::<&str>::new());
        strip_hooks(&mut hooks);
        assert_eq!(hooks, orig);

        let mut mcp = json!({"mcpServers": {"other": {"command": "other-mcp"}}});
        let orig_mcp = mcp.clone();
        merge_mcp(&mut mcp, "foremain").unwrap();
        assert!(mcp_wired(&mcp));
        strip_mcp(&mut mcp);
        assert_eq!(mcp, orig_mcp);
        assert!(!mcp_wired(&mcp));
    }

    #[test]
    fn a_disabled_entry_stays_disabled_unless_forced() {
        let mut doc = hooks_json();
        doc[HOOK_KEY]["enabled"] = json!(false);
        doc[HOOK_KEY]["PreToolUse"][0]["matcher"] = json!("old");
        assert_eq!(enabled(&doc), Some(false));

        let mut kept = doc.clone();
        assert_eq!(merge_hooks(&mut kept, false).unwrap(), Disabled::Kept);
        assert_eq!(enabled(&kept), Some(false));
        let (have, lack) = wired_events(&kept);
        assert_eq!((have.len(), lack.len()), (4, 0), "entries refreshed");

        let mut forced = doc.clone();
        assert_eq!(merge_hooks(&mut forced, true).unwrap(), Disabled::Cleared);
        assert_eq!(enabled(&forced), None);
        assert_eq!(forced, hooks_json());

        let mut fresh = json!({});
        assert_eq!(merge_hooks(&mut fresh, false).unwrap(), Disabled::No);
        assert_eq!(enabled(&fresh), None);
    }

    #[test]
    fn shipped_hooks_json_matches_wiring() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../adapters/antigravity/hooks.json"
        );
        let v: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        assert_eq!(v, hooks_json());
    }
}
