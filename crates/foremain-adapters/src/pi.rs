//! The pi adapter (design 4.3, 5.1): the extension `adapters/pi/foremain.ts`,
//! installed in pi's extensions directory, forwards pi's events to
//! `foremain hook --harness pi <event>` with the JSON below on standard
//! input, and acts on the JSON this module prints.
//!
//! Target: pi [`TARGET_VERSION`] and its TypeScript extension API.
//!
//! | pi extension event | Core event | Notes |
//! |---|---|---|
//! | first `before_agent_start` of a session | `session.start` | pi's `session_start` fires before any prompt exists, so the context goes with the first prompt instead |
//! | later `before_agent_start` | `prompt.submit` | |
//! | `tool_call` | `tool.before` | `bash` (`command`), `write` and `edit` (`path`) |
//! | `agent_end` | `turn.end` | a send-back becomes a follow-up user message |
//! | `session_before_compact` | `context.compact` | context goes in as a message on the next turn |
//! | `session_shutdown` | `session.end` | |
//!
//! Input (written by the extension, Claude Code's field names so bus
//! delivery reads it unchanged): `session_id`, `cwd`, `hook_event_name` (the
//! pi event), `tool_name`, `tool_input` (pi's own tool input), and
//! `stop_hook_active` (the agent is running because foremAIn sent it back).
//!
//! Output: one JSON object on standard output, or nothing.
//! `{"block": true, "reason": ...}` refuses a tool call (also exit 2, with the
//! text on standard error); `{"message": ...}` is added to the agent's
//! context; `{"notify": ...}` is shown to the person; `{"sendBack": ...}`
//! sends the agent back to work at the end of its turn.

use foremain_core::event::{Event, EventKind, Outcome, Tool};
use serde_json::{Map, Value, json};

use crate::Rendered;
use crate::common::{self, first_bool, first_str, str_field};

/// The harness name on the command line.
pub const HARNESS: &str = foremain_core::harness::Harness::Pi.name();

/// What foremAIn knows about this harness ([`crate::HarnessSpec`]).
pub const SPEC: crate::HarnessSpec = crate::HarnessSpec {
    harness: foremain_core::harness::Harness::Pi,
    program: "pi",
    target_version: Some(TARGET_VERSION),
    pre_tool_matcher: None,
    parse_input,
    render,
    parsed_tools,
    transcript: Some(crate::TranscriptKind::Pi),
    skills_dir: Some(".agents/skills"),
    scratch_root: None,
    config_dir: None,
    launch: None,
    project_instructions: &["AGENTS.md"],
    transcript_dir: Some(crate::harness::TranscriptDir {
        under_config: "sessions",
        depth: (1, 1),
        session_id: crate::transcripts::pi_id_from_name,
    }),
    delivery: Some(crate::harness::DeliveryHook {
        format: crate::harness::DeliveryFormat::Plain,
        extra_session_start_events: &[],
        first_turn_starts_session: false,
    }),
    claude_shaped_hook_input: false,
    account_dirs: None,
    session_account: None,
};

/// The pi version whose extension API this adapter targets.
pub const TARGET_VERSION: &str = "1.4";

/// The extension, as shipped. `foremain adapter install pi` writes exactly
/// this file.
pub const EXTENSION: &str = include_str!("../../../adapters/pi/foremain.ts");

/// The extension's file name in pi's extensions directory.
pub const EXTENSION_FILE: &str = "foremain.ts";

/// The first line of the shipped extension; a file without it at
/// [`EXTENSION_FILE`] is not foremAIn's and is never replaced.
pub const EXTENSION_MARKER: &str = "// foremain: managed file";

/// pi's file-writing tools.
const WRITE_TOOLS: &[&str] = &["write", "edit"];

/// The tool names this adapter turns into a shell command or a file write.
/// pi has no matcher: the extension forwards every `tool_call`.
pub fn parsed_tools() -> Vec<&'static str> {
    std::iter::once("bash")
        .chain(WRITE_TOOLS.iter().copied())
        .collect()
}

/// Parse the extension's JSON for `kind`. Unknown fields are ignored; empty
/// input is an event with nothing known.
pub fn parse_input(kind: EventKind, input: &str) -> Result<Event, String> {
    let mut ev = Event::new(kind);
    let Some(v) = common::object(input)? else {
        return Ok(ev);
    };
    ev.session_id = str_field(&v, "session_id");
    ev.cwd = str_field(&v, "cwd");
    ev.transcript = str_field(&v, "session_file");
    ev.source = str_field(&v, "reason");
    ev.continuing = first_bool(&v, &["stop_hook_active"]);
    if kind == EventKind::ToolBefore {
        let name = str_field(&v, "tool_name").unwrap_or_default();
        let input = v.get("tool_input").cloned().unwrap_or(Value::Null);
        ev.tool = Some(if name == "bash" {
            Tool::Shell {
                command: str_field(&input, "command").unwrap_or_default(),
            }
        } else if WRITE_TOOLS.contains(&name.as_str()) {
            match first_str(&input, &["path", "file_path"]) {
                Some(path) => Tool::Write { tool: name, path },
                None => Tool::Other { name },
            }
        } else {
            Tool::Other { name }
        });
    }
    Ok(ev)
}

/// Render an outcome as the extension reads it.
pub fn render(kind: EventKind, outcome: &Outcome) -> Rendered {
    if let Some(r) = &outcome.refusal {
        return Rendered {
            stdout: format!("{}\n", json!({"block": true, "reason": r.text})),
            stderr: format!("{}\n", r.text),
            exit: 2,
        };
    }
    let mut obj = Map::new();
    if !outcome.context.is_empty() && kind != EventKind::SessionEnd {
        obj.insert("message".into(), json!(outcome.context.join("\n\n")));
    }
    if let Some(reason) = &outcome.send_back
        && kind == EventKind::TurnEnd
    {
        obj.insert("sendBack".into(), json!(reason));
    }
    if !outcome.notices.is_empty() {
        obj.insert("notify".into(), json!(outcome.notices.join("\n")));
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

/// The pi event each core event is forwarded from, as the extension wires
/// it (the order the extension's handlers appear in).
pub fn wiring() -> Vec<(&'static str, EventKind)> {
    vec![
        ("before_agent_start", EventKind::SessionStart),
        ("before_agent_start", EventKind::PromptSubmit),
        ("tool_call", EventKind::ToolBefore),
        ("agent_end", EventKind::TurnEnd),
        ("session_before_compact", EventKind::ContextCompact),
        ("session_shutdown", EventKind::SessionEnd),
    ]
}

/// True when `text` is the extension foremAIn writes (any version).
pub fn is_ours(text: &str) -> bool {
    text.lines().next() == Some(EXTENSION_MARKER)
}

#[cfg(test)]
mod tests {
    use foremain_core::guard::{GuardId, Refusal};

    use super::*;

    #[test]
    fn bash_write_and_edit_become_core_tools() {
        let e = parse_input(
            EventKind::ToolBefore,
            r#"{"session_id":"s","cwd":"/w","hook_event_name":"tool_call","tool_name":"bash","tool_input":{"command":"git status","timeout":5}}"#,
        )
        .unwrap();
        assert_eq!(e.session_id.as_deref(), Some("s"));
        assert_eq!(e.cwd.as_deref(), Some("/w"));
        assert_eq!(
            e.tool,
            Some(Tool::Shell {
                command: "git status".into()
            })
        );
        for t in ["write", "edit"] {
            let e = parse_input(
                EventKind::ToolBefore,
                &json!({"tool_name": t, "tool_input": {"path": "src/a.rs", "edits": []}})
                    .to_string(),
            )
            .unwrap();
            assert_eq!(
                e.tool,
                Some(Tool::Write {
                    tool: t.into(),
                    path: "src/a.rs".into()
                })
            );
        }
        let e = parse_input(
            EventKind::ToolBefore,
            r#"{"tool_name":"read","tool_input":{"path":"x"}}"#,
        )
        .unwrap();
        assert!(matches!(e.tool, Some(Tool::Other { .. })));
        let e = parse_input(
            EventKind::ToolBefore,
            r#"{"tool_name":"edit","tool_input":{}}"#,
        )
        .unwrap();
        assert!(matches!(e.tool, Some(Tool::Other { .. })));
    }

    #[test]
    fn bad_input_is_an_error_and_empty_input_is_not() {
        assert!(parse_input(EventKind::SessionStart, "{").is_err());
        assert!(parse_input(EventKind::SessionStart, "[]").is_err());
        assert!(parse_input(EventKind::SessionStart, "").is_ok());
        let e = parse_input(EventKind::TurnEnd, r#"{"stop_hook_active":true}"#).unwrap();
        assert!(e.continuing);
        let e = parse_input(EventKind::SessionEnd, r#"{"reason":"quit"}"#).unwrap();
        assert_eq!(e.source.as_deref(), Some("quit"));
    }

    #[test]
    fn refusal_blocks_in_json_and_by_exit_code() {
        let o = Outcome {
            refusal: Some(Refusal {
                guard: GuardId::DestructiveGit,
                what: "x".into(),
                text: "Refused: x".into(),
            }),
            ..Outcome::default()
        };
        let r = render(EventKind::ToolBefore, &o);
        assert_eq!(r.exit, 2);
        assert_eq!(r.stderr, "Refused: x\n");
        let v: Value = serde_json::from_str(&r.stdout).unwrap();
        assert_eq!(v, json!({"block": true, "reason": "Refused: x"}));
    }

    #[test]
    fn message_notify_and_send_back() {
        let o = Outcome {
            context: vec!["a".into(), "b".into()],
            notices: vec!["n".into()],
            ..Outcome::default()
        };
        let v: Value = serde_json::from_str(&render(EventKind::PromptSubmit, &o).stdout).unwrap();
        assert_eq!(v, json!({"message": "a\n\nb", "notify": "n"}));
        let o = Outcome {
            send_back: Some("fix it".into()),
            ..Outcome::default()
        };
        let v: Value = serde_json::from_str(&render(EventKind::TurnEnd, &o).stdout).unwrap();
        assert_eq!(v, json!({"sendBack": "fix it"}));
        // A send-back means nothing outside the end of a turn.
        assert_eq!(render(EventKind::PromptSubmit, &o), Rendered::default());
        assert_eq!(
            render(EventKind::SessionEnd, &Outcome::default()),
            Rendered::default()
        );
    }

    /// The shipped extension forwards every wired pi event with the core
    /// event this module expects, reads every output key this module
    /// writes, and starts with the marker `install` and `uninstall` look for.
    #[test]
    fn shipped_extension_matches_the_wiring() {
        assert!(is_ours(EXTENSION));
        for (pi_event, kind) in wiring() {
            assert!(
                EXTENSION.contains(&format!("pi.on(\"{pi_event}\"")),
                "extension does not handle {pi_event}"
            );
            assert!(
                EXTENSION.contains(&format!("\"{}\"", kind.name())),
                "extension never sends {}",
                kind.name()
            );
        }
        for key in ["block", "reason", "message", "notify", "sendBack"] {
            assert!(EXTENSION.contains(&format!("out.{key}")), "{key}");
        }
        for var in ["FOREMAIN_HARNESS", "FOREMAIN_SESSION_ID"] {
            assert!(EXTENSION.contains(var), "{var}");
        }
        assert!(EXTENSION.contains("\"--harness\", \"pi\""));
    }
}
