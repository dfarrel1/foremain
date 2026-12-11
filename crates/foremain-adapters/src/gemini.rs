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
use serde_json::Value;

use crate::Rendered;
use crate::common::{self, Context, HooksFile, Style, first_bool, first_str, str_field};

/// The harness name on the command line.
pub const HARNESS: &str = foremain_core::harness::Harness::Gemini.name();

/// What foremAIn knows about this harness ([`crate::HarnessSpec`]).
pub const SPEC: crate::HarnessSpec = crate::HarnessSpec {
    harness: foremain_core::harness::Harness::Gemini,
    program: "gemini",
    target_version: Some(TARGET_VERSION),
    pre_tool_matcher: Some(PRE_TOOL_MATCHER),
    parse_input,
    render,
    parsed_tools,
    transcript: None,
    skills_dir: Some(".agents/skills"),
    scratch_root: None,
    config_dir: None,
    launch: None,
    project_instructions: &["GEMINI.md"],
    transcript_dir: None,
    delivery: Some(crate::harness::DeliveryHook {
        format: crate::harness::DeliveryFormat::GeminiAdditionalContext,
        extra_session_start_events: &[],
        first_turn_starts_session: false,
    }),
    claude_shaped_hook_input: false,
    account_dirs: None,
    session_account: None,
};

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

/// Parse Gemini CLI's hook JSON for `kind`. Unknown fields are ignored; empty
/// input is an event with nothing known.
pub fn parse_input(kind: EventKind, input: &str) -> Result<Event, String> {
    let mut ev = Event::new(kind);
    let Some(v) = common::object(input)? else {
        return Ok(ev);
    };
    ev.session_id = str_field(&v, "session_id");
    ev.cwd = str_field(&v, "cwd");
    ev.transcript = str_field(&v, "transcript_path");
    ev.source = first_str(&v, &["source", "trigger"]);
    ev.continuing = first_bool(&v, &["stop_hook_active"]);
    if kind == EventKind::ToolBefore {
        let name = str_field(&v, "tool_name").unwrap_or_default();
        let tool_input = v.get("tool_input").cloned().unwrap_or(Value::Null);
        if let Some((_, field)) = SHELL_TOOLS.iter().find(|(t, _)| *t == name) {
            if let Some(dir) = first_str(&tool_input, &["directory", "dir_path"]) {
                ev.cwd = Some(common::join_workdir(ev.cwd.as_deref(), dir));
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

/// Gemini CLI's rules for its output: `PreCompress` and `SessionEnd` read
/// no added context, so what foremAIn has to say there is shown to the
/// person; `systemMessage` on every event; `decision: deny` sends the agent
/// back from `AfterAgent`.
const STYLE: Style = Style {
    hook_name,
    context: |k| match k {
        EventKind::ContextCompact | EventKind::SessionEnd => Context::Shown,
        EventKind::SessionStart
        | EventKind::PromptSubmit
        | EventKind::ToolBefore
        | EventKind::TurnEnd => Context::Added,
    },
    notices: |_| true,
    send_back: "deny",
};

/// Render an outcome as Gemini CLI expects it for `kind`.
pub fn render(kind: EventKind, outcome: &Outcome) -> Rendered {
    common::render_claude_style(&STYLE, kind, outcome)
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

/// foremAIn's hook groups in `.gemini/settings.json`; each hook is named
/// `foremain-<event>`, and an emptied `hooks` key is removed.
const HOOKS: HooksFile = HooksFile {
    prefix: COMMAND_PREFIX,
    wiring,
    named: true,
    drop_empty: true,
};

/// The command a wired event runs.
pub fn command_for(kind: EventKind) -> String {
    HOOKS.command(kind)
}

/// The `hooks` object foremAIn adds to `.gemini/settings.json`.
pub fn hooks_json() -> Value {
    HOOKS.ours()
}

/// Remove every foremAIn hook group from a parsed `.gemini/settings.json`,
/// preserving every foreign hook and every non-hook setting.
pub fn strip_ours(doc: &mut Value) {
    HOOKS.strip(doc);
}

/// Add foremAIn's hook groups to a parsed `.gemini/settings.json` (after
/// removing any earlier copy).
pub fn merge_ours(doc: &mut Value) -> Result<(), String> {
    HOOKS.merge(doc)
}

/// Which wired events a parsed `.gemini/settings.json` carries foremAIn's
/// current entry for, and which it lacks.
pub fn wired_events(doc: &Value) -> (Vec<&'static str>, Vec<&'static str>) {
    HOOKS.wired(doc)
}

#[cfg(test)]
mod tests {
    use foremain_core::guard::{GuardId, Refusal};
    use serde_json::json;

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
