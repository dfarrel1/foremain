//! The Claude Code adapter (design 4.3): the plugin's `hooks/hooks.json`
//! calls `foremain hook --harness claude-code <event>` with Claude Code's
//! hook JSON on standard input.
//!
//! | Claude Code hook | Core event |
//! |---|---|
//! | `SessionStart` | `session.start` |
//! | `UserPromptSubmit` | `prompt.submit` |
//! | `PreToolUse` | `tool.before` |
//! | `Stop` | `turn.end` |
//! | `PreCompact` | `context.compact` |
//! | `SessionEnd` | `session.end` |
//!
//! Output: a guard refusal exits 2 with its text on standard error, which
//! Claude Code shows to the model and blocks the tool call (design 13.3).
//! Added context is `hookSpecificOutput.additionalContext`; text for the
//! person is `systemMessage`; sending the agent back from `Stop` is
//! `{"decision":"block","reason":...}`.

use foremain_core::event::{Event, EventKind, Outcome, ShellCall, Tool};
use serde_json::Value;

use crate::Rendered;
use crate::common::{self, Context, Style, first_bool, first_str, str_field};

/// The harness name on the command line.
pub const HARNESS: &str = foremain_core::harness::Harness::ClaudeCode.name();

/// What foremAIn knows about this harness ([`crate::HarnessSpec`]).
pub const SPEC: crate::HarnessSpec = crate::HarnessSpec {
    harness: foremain_core::harness::Harness::ClaudeCode,
    program: "claude",
    target_version: None,
    pre_tool_matcher: Some(PRE_TOOL_MATCHER),
    parse_input,
    render,
    parsed_tools,
    transcript: Some(crate::TranscriptKind::Claude),
    skills_dir: None,
    scratch_root: Some(scratch_root),
    config_dir: Some(crate::harness::ConfigDir {
        var: "CLAUDE_CONFIG_DIR",
        under_home: ".claude",
    }),
    launch: Some(crate::harness::Launch {
        skip_permissions: "--dangerously-skip-permissions",
        session_id: Some("--session-id"),
        headless: |prompt, max_turns| {
            vec![
                "claude".into(),
                "-p".into(),
                prompt.into(),
                "--permission-mode".into(),
                "bypassPermissions".into(),
                "--max-turns".into(),
                max_turns.to_string(),
            ]
        },
        interactive: |name| vec!["claude".into(), "--name".into(), name.into()],
        review: review_argv,
        loop_turn: loop_argv,
        driven: driven_argv,
        driven_resumes: true,
    }),
    // File names, not hosts. no-personal: allow
    project_instructions: &["CLAUDE.md", "CLAUDE.local.md", ".claude/CLAUDE.md"], // no-personal: allow
    transcript_dir: Some(crate::harness::TranscriptDir {
        under_config: "projects",
        depth: (1, 1),
        session_id: crate::transcripts::claude_id_from_name,
        roots: crate::harness::TranscriptRoots::ClaudeAccounts,
    }),
    delivery: Some(crate::harness::DeliveryHook {
        format: crate::harness::DeliveryFormat::Plain,
        extra_session_start_events: &[],
        first_turn_starts_session: false,
    }),
    claude_shaped_hook_input: true,
    account_dirs: Some(".claude-acct-"),
    session_account: None,
    wiring: crate::harness::Wiring::Plugin(plugin_note),
};

/// What `adapter <verb> claude-code` prints: foremAIn is Claude Code's
/// plugin, so the command writes nothing.
fn plugin_note(verb: &str) -> String {
    format!(
        "claude-code: foremAIn is a Claude Code plugin rooted at the repository (.claude-plugin/, hooks in adapters/claude-code/plugin/hooks/, skills in skills/); enable it with Claude Code's /plugin command. `adapter {verb}` writes nothing for it."
    )
}

/// Tools a headless reviewer gets: reading and searching only.
pub const REVIEW_TOOLS: &str = "Read,Grep,Glob";

/// A `foremain review` turn: only [`REVIEW_TOOLS`], no MCP servers.
fn review_argv(t: &crate::harness::ReviewTurn<'_>) -> Vec<String> {
    let mut v: Vec<String> = vec![
        t.program.unwrap_or("claude").into(),
        "-p".into(),
        "--tools".into(),
        REVIEW_TOOLS.into(),
        "--strict-mcp-config".into(),
        "--max-budget-usd".into(),
        t.budget.into(),
    ];
    if let Some(m) = t.model {
        v.extend(["--model".into(), m.into()]);
    }
    v.push(t.prompt.into());
    v
}

/// A `foremain loop` turn: edits accepted without asking.
fn loop_argv(t: &crate::harness::LoopTurn<'_>) -> Vec<String> {
    vec![
        t.program.unwrap_or("claude").into(),
        "-p".into(),
        "--permission-mode".into(),
        "acceptEdits".into(),
        "--max-budget-usd".into(),
        t.max_budget_usd.to_string(),
        "--max-turns".into(),
        t.max_turns.to_string(),
        t.prompt.into(),
    ]
}

/// A driven turn: the session id is set on the first turn and resumed on
/// later ones; the mode is a permission mode.
fn driven_argv(t: &crate::harness::DrivenTurn<'_>) -> Vec<String> {
    use foremain_core::drive::Mode;
    let pm = match t.mode {
        Mode::Plan => "plan",
        Mode::Ask => "default",
        Mode::Edits => "acceptEdits",
    };
    let session = if t.resume { "--resume" } else { "--session-id" };
    vec![
        "claude".into(),
        "-p".into(),
        session.into(),
        t.session.into(),
        "--permission-mode".into(),
        pm.into(),
        "--max-turns".into(),
        t.max_turns.to_string(),
        "--max-budget-usd".into(),
        t.max_budget_usd.to_string(),
        t.text.into(),
    ]
}

/// Claude Code's per-session temp root: `${CLAUDE_CODE_TMPDIR:-/tmp}/claude-<uid>`.
fn scratch_root(env: &dyn Fn(&str) -> Option<String>, uid: u32) -> std::path::PathBuf {
    let base = env("CLAUDE_CODE_TMPDIR")
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "/tmp".into());
    std::path::Path::new(&base).join(format!("claude-{uid}"))
}

/// Claude Code's tools that write a file, and the input field naming it.
const WRITE_TOOLS: &[(&str, &str)] = &[
    ("Edit", "file_path"),
    ("Write", "file_path"),
    ("MultiEdit", "file_path"),
    ("NotebookEdit", "notebook_path"),
];

/// The `PreToolUse` matcher in the plugin's `hooks/hooks.json`.
pub const PRE_TOOL_MATCHER: &str = "Bash|Edit|Write|MultiEdit|NotebookEdit";

/// The tool names this adapter turns into a shell command or a file write.
pub fn parsed_tools() -> Vec<&'static str> {
    std::iter::once("Bash")
        .chain(WRITE_TOOLS.iter().map(|(t, _)| *t))
        .collect()
}

/// Claude Code's hook name for a core event.
pub fn hook_name(kind: EventKind) -> &'static str {
    match kind {
        EventKind::SessionStart => "SessionStart",
        EventKind::PromptSubmit => "UserPromptSubmit",
        EventKind::ToolBefore => "PreToolUse",
        EventKind::TurnEnd => "Stop",
        EventKind::ContextCompact => "PreCompact",
        EventKind::SessionEnd => "SessionEnd",
    }
}

/// How a `Bash` call will run: its `timeout` (milliseconds) and
/// `run_in_background`. `None` when the timeout is there but is not a whole
/// number of milliseconds: what cannot be read is not judged.
fn shell_call(input: &Value) -> Option<ShellCall> {
    let timeout_ms = match input.get("timeout") {
        None | Some(Value::Null) => None,
        Some(Value::Number(n)) => Some(n.as_u64()?),
        Some(Value::String(s)) => Some(s.trim().parse::<u64>().ok()?),
        Some(_) => return None,
    };
    let background = match input.get("run_in_background") {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => s.trim().eq_ignore_ascii_case("true"),
        _ => false,
    };
    Some(ShellCall {
        timeout_ms,
        background,
    })
}

/// Parse Claude Code's hook JSON for `kind`. Unknown fields are ignored;
/// empty input is an event with nothing known.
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
        let input = v.get("tool_input").cloned().unwrap_or(Value::Null);
        if name == "Bash" {
            ev.shell_call = shell_call(&input);
        }
        ev.tool = Some(if name == "Bash" {
            Tool::Shell {
                command: str_field(&input, "command").unwrap_or_default(),
            }
        } else if let Some((_, field)) = WRITE_TOOLS.iter().find(|(t, _)| *t == name) {
            match str_field(&input, field) {
                Some(path) => Tool::Write { tool: name, path },
                None => Tool::Other { name },
            }
        } else {
            Tool::Other { name }
        });
    }
    Ok(ev)
}

/// Claude Code's rules for its output: context on every event but
/// `SessionEnd`, `systemMessage` on every event, `decision: block` to send
/// the agent back.
const STYLE: Style = Style {
    hook_name,
    context: |k| {
        if k == EventKind::SessionEnd {
            Context::Dropped
        } else {
            Context::Added
        }
    },
    notices: |_| true,
    send_back: "block",
};

/// Render an outcome as Claude Code expects it for `kind`.
pub fn render(kind: EventKind, outcome: &Outcome) -> Rendered {
    common::render_claude_style(&STYLE, kind, outcome)
}

/// The Claude Code hook a core event is wired to, and its matcher, for the
/// plugin's `hooks/hooks.json` (design 4.3).
pub fn wiring() -> Vec<(&'static str, Option<&'static str>, EventKind)> {
    vec![
        ("SessionStart", None, EventKind::SessionStart),
        ("UserPromptSubmit", None, EventKind::PromptSubmit),
        ("PreToolUse", Some(PRE_TOOL_MATCHER), EventKind::ToolBefore),
        ("Stop", None, EventKind::TurnEnd),
        ("PreCompact", None, EventKind::ContextCompact),
        ("SessionEnd", None, EventKind::SessionEnd),
    ]
}

/// The plugin's time limit in seconds for a wired event: 660 for the end
/// of a turn, 10 for the rest.
fn plugin_timeout(kind: EventKind) -> u32 {
    if kind == EventKind::TurnEnd { 660 } else { 10 }
}

fn plugin_wiring() -> Vec<common::Wire> {
    wiring()
        .into_iter()
        .map(|(hook, matcher, kind)| (hook, matcher, kind, plugin_timeout(kind)))
        .collect()
}

/// Every command in the plugin's hooks starts with this.
const PLUGIN_PREFIX: &str = "foremain hook --harness claude-code --from-plugin ";

/// The `description` of the plugin's `hooks/hooks.json`.
const PLUGIN_DESCRIPTION: &str = "foremAIn: every event calls the foremain binary once; it runs every handler for that event (design 9).";

const PLUGIN_HOOKS: common::HooksFile = common::HooksFile {
    prefix: PLUGIN_PREFIX,
    wiring: plugin_wiring,
    named: false,
    drop_empty: false,
};

/// `adapters/claude-code/plugin/hooks/hooks.json`, rendered from
/// [`wiring`]. The shipped file equals it.
pub fn plugin_hooks_json() -> Value {
    let mut v = PLUGIN_HOOKS.ours();
    v["description"] = Value::from(PLUGIN_DESCRIPTION);
    v
}

#[cfg(test)]
mod tests {
    use foremain_core::guard::{GuardId, Refusal};

    use super::*;

    #[test]
    fn bash_and_write_tools_become_core_tools() {
        let e = parse_input(
            EventKind::ToolBefore,
            r#"{"session_id":"s","cwd":"/w","hook_event_name":"PreToolUse","tool_name":"Bash","tool_input":{"command":"git status"}}"#,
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
        let e = parse_input(
            EventKind::ToolBefore,
            r#"{"tool_name":"NotebookEdit","tool_input":{"notebook_path":"/w/n.ipynb"}}"#,
        )
        .unwrap();
        assert!(matches!(e.tool, Some(Tool::Write { ref path, .. }) if path == "/w/n.ipynb"));
        let e = parse_input(
            EventKind::ToolBefore,
            r#"{"tool_name":"Read","tool_input":{}}"#,
        )
        .unwrap();
        assert!(matches!(e.tool, Some(Tool::Other { .. })));
    }

    #[test]
    fn bash_timeout_and_background_are_read() {
        let call = |input: &str| {
            parse_input(
                EventKind::ToolBefore,
                &format!(r#"{{"tool_name":"Bash","tool_input":{input}}}"#),
            )
            .unwrap()
            .shell_call
        };
        assert_eq!(
            call(r#"{"command":"x","timeout":600000,"run_in_background":false}"#),
            Some(ShellCall {
                timeout_ms: Some(600_000),
                background: false
            })
        );
        assert_eq!(
            call(r#"{"command":"x","timeout":"300000","run_in_background":true}"#),
            Some(ShellCall {
                timeout_ms: Some(300_000),
                background: true
            })
        );
        assert_eq!(call(r#"{"command":"x"}"#), Some(ShellCall::default()));
        assert_eq!(call(r#"{"command":"x","timeout":"ten minutes"}"#), None);
        assert_eq!(call(r#"{"command":"x","timeout":-1}"#), None);
        let e = parse_input(
            EventKind::ToolBefore,
            r#"{"tool_name":"Write","tool_input":{"file_path":"/w/a"}}"#,
        )
        .unwrap();
        assert_eq!(e.shell_call, None);
    }

    #[test]
    fn bad_input_is_an_error_and_empty_input_is_not() {
        assert!(parse_input(EventKind::SessionStart, "{").is_err());
        assert!(parse_input(EventKind::SessionStart, "[]").is_err());
        assert!(parse_input(EventKind::SessionStart, "").is_ok());
        let e = parse_input(EventKind::TurnEnd, r#"{"stop_hook_active":true}"#).unwrap();
        assert!(e.continuing);
        let e = parse_input(EventKind::ContextCompact, r#"{"trigger":"auto"}"#).unwrap();
        assert_eq!(e.source.as_deref(), Some("auto"));
    }

    #[test]
    fn refusal_exits_2_on_stderr() {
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
        assert_eq!(r.stdout, "");
        assert_eq!(r.stderr, "Refused: x\n");
    }

    #[test]
    fn context_notices_and_send_back() {
        let o = Outcome {
            context: vec!["a".into(), "b".into()],
            notices: vec!["n".into()],
            ..Outcome::default()
        };
        let r = render(EventKind::SessionStart, &o);
        let v: Value = serde_json::from_str(&r.stdout).unwrap();
        assert_eq!(v["hookSpecificOutput"]["hookEventName"], "SessionStart");
        assert_eq!(v["hookSpecificOutput"]["additionalContext"], "a\n\nb");
        assert_eq!(v["systemMessage"], "n");
        let o = Outcome {
            send_back: Some("fix it".into()),
            ..Outcome::default()
        };
        let v: Value = serde_json::from_str(&render(EventKind::TurnEnd, &o).stdout).unwrap();
        assert_eq!(v["decision"], "block");
        assert_eq!(v["reason"], "fix it");
        assert_eq!(
            render(EventKind::SessionEnd, &Outcome::default()),
            Rendered::default()
        );
    }

    /// The plugin is rooted at the repository: its manifest names the hooks
    /// file, and Claude Code finds the skills in `skills/` by default.
    #[test]
    fn plugin_manifest_is_at_the_repo_root() {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
        let read = |rel: &str| -> Value {
            serde_json::from_str(&std::fs::read_to_string(format!("{root}/{rel}")).unwrap())
                .unwrap()
        };
        let plugin = read(".claude-plugin/plugin.json");
        assert_eq!(plugin["name"], "foremain");
        let hooks = plugin["hooks"].as_str().unwrap();
        assert_eq!(hooks, "./adapters/claude-code/plugin/hooks/hooks.json");
        assert!(std::path::Path::new(&format!("{root}/{hooks}")).is_file());
        let market = read(".claude-plugin/marketplace.json");
        assert_eq!(market["plugins"][0]["name"], "foremain");
        // The marketplace entry installs the plugin from the release tag of
        // this version (design 18.2), and the plugin carries the same version.
        let version = env!("CARGO_PKG_VERSION");
        let source = &market["plugins"][0]["source"];
        assert_eq!(source["source"], "github");
        assert_eq!(source["repo"], "dfarrel1/foremain");
        assert_eq!(source["ref"], format!("v{version}"));
        assert_eq!(plugin["version"], version);
        // foremain-lens installs from the same checkout as the marketplace,
        // with the committed foremain.wasm beside its hooks.
        let lens = &market["plugins"][1];
        assert_eq!(lens["name"], "foremain-lens");
        let dir = lens["source"].as_str().unwrap();
        assert_eq!(dir, "./adapters/claude-code/lens");
        assert_eq!(
            read(&format!("{dir}/.claude-plugin/plugin.json"))["version"],
            version
        );
        assert!(std::path::Path::new(&format!("{root}/{dir}/foremain.wasm")).is_file());
        let skills = std::fs::read_dir(format!("{root}/skills"))
            .unwrap()
            .filter(|e| e.as_ref().unwrap().path().join("SKILL.md").is_file())
            .count();
        assert!(
            skills > 0,
            "no skills/<name>/SKILL.md for the plugin to load"
        );
        assert!(
            !std::path::Path::new(&format!(
                "{root}/adapters/claude-code/plugin/.claude-plugin/plugin.json"
            ))
            .exists(),
            "a second plugin root would load without the skills"
        );
    }

    #[test]
    fn plugin_hooks_json_matches_the_wiring() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../adapters/claude-code/plugin/hooks/hooks.json"
        );
        let v: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        assert_eq!(v, plugin_hooks_json());
        assert!(PLUGIN_PREFIX.contains(&format!("--harness {HARNESS} ")));
    }
}
