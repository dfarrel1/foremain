//! The Gemini CLI adapter (design 4.3): `.gemini/settings.json` (or
//! `~/.gemini/settings.json` with `--user`) calls
//! `foremain hook --harness gemini <event>` with Gemini CLI's hook JSON on
//! standard input.
//!
//! | Gemini CLI hook | Core event |
//! |---|---|
//! | `SessionStart` | `session.start` |
//! | `BeforeAgent` | `prompt.submit` |
//! | `BeforeTool` | `tool.before` |
//! | `AfterAgent` | `turn.end` |
//! | `PreCompress` | `context.compact` |
//! | `SessionEnd` | `session.end` |
//!
//! Event names, payload fields and output shapes follow Gemini CLI's hook
//! reference (`docs/hooks/reference.md` in the 0.68 package).
//!
//! Output: a guard refusal exits 2 with its text on standard error, which
//! Gemini CLI shows to the model and blocks the tool call. Added context is
//! `hookSpecificOutput.additionalContext`; text for the person is
//! `systemMessage`; sending the agent back from `AfterAgent` is
//! `{"decision":"deny","reason":...}`.

use foremain_core::event::{Event, EventKind, Outcome, Tool};
use serde_json::{Map, Value, json};

use crate::Rendered;

/// The harness name on the command line.
pub const HARNESS: &str = "gemini";

/// The Gemini CLI version whose hook reference (`docs/hooks/reference.md`)
/// and tool names this adapter follows.
pub const TARGET_VERSION: &str = "0.68";

/// The command prefix every foremAIn entry in `.gemini/settings.json` starts
/// with. It is how `uninstall` finds exactly its own entries.
pub const COMMAND_PREFIX: &str = "foremain hook --harness gemini ";

/// Gemini CLI's shell tools and the input field naming the command.
const SHELL_TOOLS: &[(&str, &str)] = &[("run_shell_command", "command")];

/// Gemini CLI's tools that write a file, and the input fields naming it.
const WRITE_TOOLS: &[(&str, &[&str])] = &[
    ("write_file", &["file_path", "path"]),
    ("replace", &["file_path", "path"]),
];

/// The `BeforeTool` matcher: exactly the tools in [`SHELL_TOOLS`] and
/// [`WRITE_TOOLS`] (a test holds the three together).
pub const PRE_TOOL_MATCHER: &str = "^(run_shell_command|write_file|replace)$";

/// The tool names this adapter turns into a shell command or a file write.
pub fn parsed_tools() -> Vec<&'static str> {
    SHELL_TOOLS
        .iter()
        .map(|(t, _)| *t)
        .chain(WRITE_TOOLS.iter().map(|(t, _)| *t))
        .collect()
}

/// Gemini CLI's hook name for a core event.
pub fn hook_name(kind: EventKind) -> &'static str {
    match kind {
        EventKind::SessionStart => "SessionStart",
        EventKind::PromptSubmit => "BeforeAgent",
        EventKind::ToolBefore => "BeforeTool",
        EventKind::TurnEnd => "AfterAgent",
        EventKind::ContextCompact => "PreCompress",
        EventKind::SessionEnd => "SessionEnd",
    }
}

fn str_field(v: &Value, k: &str) -> Option<String> {
    v.get(k)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

/// Parse Gemini CLI's hook JSON for `kind`. Unknown fields are ignored; empty
/// input is an event with nothing known.
pub fn parse_input(kind: EventKind, input: &str) -> Result<Event, String> {
    let mut ev = Event::new(kind);
    if input.trim().is_empty() {
        return Ok(ev);
    }
    let v: Value =
        serde_json::from_str(input).map_err(|e| format!("hook input is not JSON: {e}"))?;
    if !v.is_object() {
        return Err("hook input is not a JSON object".into());
    }
    ev.session_id = str_field(&v, "session_id");
    ev.cwd = str_field(&v, "cwd");
    ev.transcript = str_field(&v, "transcript_path");
    ev.source = str_field(&v, "source").or_else(|| str_field(&v, "trigger"));
    ev.continuing = v
        .get("stop_hook_active")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if kind == EventKind::ToolBefore {
        let name = str_field(&v, "tool_name").unwrap_or_default();
        let tool_input = v.get("tool_input").cloned().unwrap_or(Value::Null);
        if let Some((_, field)) = SHELL_TOOLS.iter().find(|(t, _)| *t == name) {
            if let Some(dir) =
                str_field(&tool_input, "directory").or_else(|| str_field(&tool_input, "dir_path"))
            {
                ev.cwd = Some(match &ev.cwd {
                    Some(base) if !dir.starts_with('/') => {
                        format!("{}/{dir}", base.trim_end_matches('/'))
                    }
                    _ => dir,
                });
            }
            ev.tool = Some(Tool::Shell {
                command: str_field(&tool_input, field).unwrap_or_default(),
            });
        } else if let Some((_, fields)) = WRITE_TOOLS.iter().find(|(t, _)| *t == name) {
            let path = fields.iter().find_map(|f| str_field(&tool_input, f));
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

/// Render an outcome as Gemini CLI expects it for `kind`.
pub fn render(kind: EventKind, outcome: &Outcome) -> Rendered {
    if let Some(r) = &outcome.refusal {
        return Rendered {
            stdout: String::new(),
            stderr: format!("{}\n", r.text),
            exit: 2,
        };
    }
    let mut obj = Map::new();
    // `PreCompress` and `SessionEnd` read no `additionalContext`; what
    // foremAIn has to say there is shown to the person instead.
    let advisory = matches!(kind, EventKind::ContextCompact | EventKind::SessionEnd);
    if !outcome.context.is_empty() && !advisory {
        obj.insert(
            "hookSpecificOutput".into(),
            json!({
                "hookEventName": hook_name(kind),
                "additionalContext": outcome.context.join("\n\n"),
            }),
        );
    }
    if let Some(reason) = &outcome.send_back
        && kind == EventKind::TurnEnd
    {
        obj.insert("decision".into(), json!("deny"));
        obj.insert("reason".into(), json!(reason));
    }
    let mut shown: Vec<&str> = outcome.notices.iter().map(String::as_str).collect();
    if advisory {
        shown.extend(outcome.context.iter().map(String::as_str));
    }
    if !shown.is_empty() {
        obj.insert("systemMessage".into(), json!(shown.join("\n")));
    }
    if obj.is_empty() {
        return Rendered::default();
    }
    Rendered {
        stdout: format!("{}\n", Value::Object(obj)),
        stderr: String::new(),
        exit: 0,
    }
}

/// The Gemini CLI hook each core event is wired to, its matcher, and its
/// timeout in milliseconds (Gemini CLI uses milliseconds for `timeout`).
pub fn wiring() -> Vec<(&'static str, Option<&'static str>, EventKind, u32)> {
    vec![
        ("SessionStart", None, EventKind::SessionStart, 30_000),
        ("BeforeAgent", None, EventKind::PromptSubmit, 30_000),
        (
            "BeforeTool",
            Some(PRE_TOOL_MATCHER),
            EventKind::ToolBefore,
            30_000,
        ),
        ("AfterAgent", None, EventKind::TurnEnd, 60_000),
        ("PreCompress", None, EventKind::ContextCompact, 30_000),
        ("SessionEnd", None, EventKind::SessionEnd, 3_000),
    ]
}

/// The command a wired event runs.
pub fn command_for(kind: EventKind) -> String {
    format!("{COMMAND_PREFIX}{}", kind.name())
}

/// The `hooks` object foremAIn adds to `.gemini/settings.json`.
pub fn hooks_json() -> Value {
    let mut hooks = Map::new();
    for (hook, matcher, kind, timeout) in wiring() {
        let mut group = Map::new();
        if let Some(m) = matcher {
            group.insert("matcher".into(), json!(m));
        }
        group.insert(
            "hooks".into(),
            json!([{
                "name": format!("foremain-{}", kind.name()),
                "type": "command",
                "command": command_for(kind),
                "timeout": timeout,
            }]),
        );
        hooks.insert(hook.into(), Value::Array(vec![Value::Object(group)]));
    }
    json!({ "hooks": hooks })
}

fn is_ours(group: &Value) -> bool {
    group
        .get("hooks")
        .and_then(Value::as_array)
        .is_some_and(|hs| {
            hs.iter().any(|h| {
                h.get("command")
                    .and_then(Value::as_str)
                    .is_some_and(|c| c.starts_with(COMMAND_PREFIX))
            })
        })
}

/// Remove every foremAIn hook group from a parsed `.gemini/settings.json`,
/// preserving every foreign hook and every non-hook setting.
pub fn strip_ours(doc: &mut Value) {
    let Some(hooks) = doc.get_mut("hooks").and_then(Value::as_object_mut) else {
        return;
    };
    let mut emptied = Vec::new();
    for (event, groups) in hooks.iter_mut() {
        if let Some(arr) = groups.as_array_mut() {
            let before = arr.len();
            arr.retain(|g| !is_ours(g));
            if arr.is_empty() && before > 0 {
                emptied.push(event.clone());
            }
        }
    }
    for e in emptied {
        hooks.remove(&e);
    }
    if hooks.is_empty()
        && let Some(obj) = doc.as_object_mut()
    {
        obj.remove("hooks");
    }
}

/// Add foremAIn's hook groups to a parsed `.gemini/settings.json` (after
/// removing any earlier copy).
pub fn merge_ours(doc: &mut Value) -> Result<(), String> {
    if !doc.is_object() {
        return Err("the file is not a JSON object".into());
    }
    strip_ours(doc);
    let obj = doc.as_object_mut().expect("checked object");
    let hooks = obj
        .entry("hooks")
        .or_insert_with(|| Value::Object(Map::new()));
    let Some(hooks) = hooks.as_object_mut() else {
        return Err("its \"hooks\" key is not an object".into());
    };
    let ours = hooks_json();
    for (event, groups) in ours["hooks"].as_object().expect("built object") {
        let slot = hooks
            .entry(event.clone())
            .or_insert_with(|| Value::Array(Vec::new()));
        let Some(arr) = slot.as_array_mut() else {
            return Err(format!("its \"hooks.{event}\" key is not an array"));
        };
        arr.extend(groups.as_array().expect("built array").iter().cloned());
    }
    Ok(())
}

/// Which wired events a parsed `.gemini/settings.json` carries foremAIn's
/// current entry for, and which it lacks.
pub fn wired_events(doc: &Value) -> (Vec<&'static str>, Vec<&'static str>) {
    let (mut have, mut lack) = (Vec::new(), Vec::new());
    for (hook, matcher, kind, _) in wiring() {
        let ok = doc["hooks"][hook].as_array().is_some_and(|arr| {
            arr.iter().any(|g| {
                g.get("matcher").and_then(Value::as_str) == matcher
                    && g["hooks"].as_array().is_some_and(|hs| {
                        hs.iter()
                            .any(|h| h["command"].as_str() == Some(command_for(kind).as_str()))
                    })
            })
        });
        if ok { have.push(hook) } else { lack.push(hook) }
    }
    (have, lack)
}

#[cfg(test)]
mod tests {
    use foremain_core::guard::{GuardId, Refusal};

    use super::*;

    #[test]
    fn shell_and_write_tools_become_core_tools() {
        let e = parse_input(
            EventKind::ToolBefore,
            r#"{"session_id":"g1","cwd":"/w","hook_event_name":"BeforeTool","tool_name":"run_shell_command","tool_input":{"command":"git status"}}"#,
        )
        .unwrap();
        assert_eq!(e.session_id.as_deref(), Some("g1"));
        assert_eq!(e.cwd.as_deref(), Some("/w"));
        assert_eq!(
            e.tool,
            Some(Tool::Shell {
                command: "git status".into()
            })
        );
        let e = parse_input(
            EventKind::ToolBefore,
            r#"{"cwd":"/w","tool_name":"write_file","tool_input":{"file_path":"/w/a.rs"}}"#,
        )
        .unwrap();
        assert!(matches!(e.tool, Some(Tool::Write { ref path, .. }) if path == "/w/a.rs"));
        let e = parse_input(
            EventKind::ToolBefore,
            r#"{"cwd":"/w","tool_name":"replace","tool_input":{"path":"/w/b.rs"}}"#,
        )
        .unwrap();
        assert!(matches!(e.tool, Some(Tool::Write { ref path, .. }) if path == "/w/b.rs"));
        let e = parse_input(
            EventKind::ToolBefore,
            r#"{"tool_name":"read_file","tool_input":{}}"#,
        )
        .unwrap();
        assert!(matches!(e.tool, Some(Tool::Other { .. })));
    }

    #[test]
    fn refusal_context_and_send_back() {
        let o = Outcome {
            refusal: Some(Refusal {
                guard: GuardId::DestructiveGit,
                what: "x".into(),
                text: "Refused: x".into(),
            }),
            ..Outcome::default()
        };
        let r = render(EventKind::ToolBefore, &o);
        assert_eq!(
            (r.exit, r.stdout.as_str(), r.stderr.as_str()),
            (2, "", "Refused: x\n")
        );

        let o = Outcome {
            context: vec!["a".into(), "b".into()],
            notices: vec!["n".into()],
            ..Outcome::default()
        };
        let v: Value = serde_json::from_str(&render(EventKind::PromptSubmit, &o).stdout).unwrap();
        assert_eq!(v["hookSpecificOutput"]["hookEventName"], "BeforeAgent");
        assert_eq!(v["hookSpecificOutput"]["additionalContext"], "a\n\nb");
        assert_eq!(v["systemMessage"], "n");

        let o = Outcome {
            send_back: Some("fix tests".into()),
            ..Outcome::default()
        };
        let v: Value = serde_json::from_str(&render(EventKind::TurnEnd, &o).stdout).unwrap();
        assert_eq!(v["decision"], "deny");
        assert_eq!(v["reason"], "fix tests");

        // PreCompress reads only systemMessage.
        let o = Outcome {
            context: vec!["leave a handoff".into()],
            ..Outcome::default()
        };
        let v: Value = serde_json::from_str(&render(EventKind::ContextCompact, &o).stdout).unwrap();
        assert_eq!(v["systemMessage"], "leave a handoff");
        assert!(v.get("hookSpecificOutput").is_none());
    }

    #[test]
    fn merge_and_strip_keep_foreign_settings() {
        let mut doc = json!({
            "selectedAuthType": "oauth-personal",
            "hooks": {
                "BeforeAgent": [{"hooks": [{"type": "command", "command": "custom-hook"}]}]
            }
        });
        let orig = doc.clone();
        merge_ours(&mut doc).unwrap();
        merge_ours(&mut doc).unwrap();
        assert_eq!(doc["selectedAuthType"], "oauth-personal");
        assert_eq!(doc["hooks"]["BeforeAgent"].as_array().unwrap().len(), 2);
        let (have, lack) = wired_events(&doc);
        assert_eq!(have.len(), 6);
        assert_eq!(lack, Vec::<&str>::new());
        strip_ours(&mut doc);
        assert_eq!(doc, orig);
    }

    #[test]
    fn shipped_settings_json_matches_wiring() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../adapters/gemini/settings.json"
        );
        let v: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        assert_eq!(v, hooks_json());
    }
}
