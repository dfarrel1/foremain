//! The Codex CLI adapter (design 4.3): `.codex/hooks.json` calls
//! `foremain hook --harness codex <event>` with Codex's hook JSON on
//! standard input.
//!
//! Target: Codex CLI [`TARGET_VERSION`]: the hooks reference, and payloads
//! recorded from that version for every wired event
//! (`tests/fixtures/codex/0.172.0/`). Hooks load from `$CODEX_HOME/hooks.json`
//! (user, `~/.codex` by default), `.codex/hooks.json` (a trusted project) or
//! `/etc/codex/hooks.json`; Codex runs a hook only after the person trusts it
//! with `/hooks` (trust is recorded per hook hash), and foremAIn never passes
//! `--dangerously-bypass-hook-trust`.
//!
//! | Codex hook | Core event | Notes |
//! |---|---|---|
//! | `SessionStart` | `session.start` | `source`: startup, resume, clear, compact, fork |
//! | `UserPromptSubmit` | `prompt.submit` | |
//! | `PreToolUse` | `tool.before` | `Bash` (shell and unified exec) and `apply_patch` |
//! | `Stop` | `turn.end` | stdout must be JSON or empty |
//! | `PreCompact` | `context.compact` | no added context: text goes to `systemMessage` |
//! | `SessionEnd` | `session.end` | advisory; Codex allows it at most 3 seconds |
//!
//! Codex events foremAIn does not wire: `PermissionRequest`, `PostToolUse`,
//! `PostCompact`, `SubagentStart`, `SubagentStop`, `PreModelRequest`,
//! `PostModelRequest`, `Interrupt`; none carries a core event.
//!
//! Output: a guard refusal exits 2 with its text on standard error, which
//! Codex treats as a block for `PreToolUse`. Added context is
//! `hookSpecificOutput.additionalContext`; text for the person is
//! `systemMessage`; sending the agent back from `Stop` is
//! `{"decision":"block","reason":...}`, which Codex turns into a
//! continuation prompt.

use std::path::PathBuf;

use foremain_core::event::{Event, EventKind, Outcome, Tool};
use serde_json::Value;

use crate::Rendered;
use crate::common::{self, Context, HooksFile, Style, first_bool, first_str, str_field};
use crate::files::{self, FileChange, FileState, FileWiring, Place, Scope, Status, WiredFile};

/// The harness name on the command line.
pub const HARNESS: &str = foremain_core::harness::Harness::Codex.name();

/// What foremAIn knows about this harness ([`crate::HarnessSpec`]).
pub const SPEC: crate::HarnessSpec = crate::HarnessSpec {
    harness: foremain_core::harness::Harness::Codex,
    program: "codex",
    target_version: Some(TARGET_VERSION),
    pre_tool_matcher: Some(PRE_TOOL_MATCHER),
    parse_input,
    render,
    parsed_tools,
    transcript: Some(crate::TranscriptKind::Codex),
    skills_dir: Some(".agents/skills"),
    scratch_root: None,
    config_dir: Some(crate::harness::ConfigDir {
        var: "CODEX_HOME",
        under_home: ".codex",
    }),
    launch: Some(crate::harness::Launch {
        skip_permissions: "--dangerously-bypass-approvals-and-sandbox",
        session_id: None,
        headless: |prompt, _| {
            vec![
                "codex".into(),
                "exec".into(),
                "--dangerously-bypass-approvals-and-sandbox".into(),
                prompt.into(),
            ]
        },
        interactive: |_| vec!["codex".into()],
        review: review_argv,
        loop_turn: loop_argv,
        driven: driven_argv,
        driven_resumes: false,
    }),
    project_instructions: &["AGENTS.md"],
    transcript_dir: Some(crate::harness::TranscriptDir {
        under_config: "sessions",
        depth: (0, 4),
        session_id: crate::transcripts::codex_id_from_name,
        roots: crate::harness::TranscriptRoots::Own(crate::harness::ConfigDir {
            var: "CODEX_HOME",
            under_home: ".codex",
        }),
    }),
    delivery: Some(crate::harness::DeliveryHook {
        format: crate::harness::DeliveryFormat::Plain,
        extra_session_start_events: &[],
        first_turn_starts_session: false,
    }),
    claude_shaped_hook_input: true,
    account_dirs: Some(".codex-acct-"),
    session_account: Some("codex"),
    wiring: crate::harness::Wiring::Files(WIRING),
};

/// How `adapter install|uninstall|status codex` wires Codex: `hooks.json`,
/// and in a repository the `AGENTS.md` block. User-level install writes no
/// instruction block (skills reach Codex through `~/.agents/skills`).
pub const WIRING: FileWiring = FileWiring {
    files: &[WiredFile {
        scopes: &[Scope::Project, Scope::User],
        path: hooks_path,
        change: |f, s, _| files::without_note(hooks_change(f, s.install)),
        status: |f, _| hooks_status(f),
        unreadable_is_absent: false,
    }],
    instructions: Some("AGENTS.md"),
    needs_repository: "Codex project hooks and AGENTS.md live at a repository's root",
    needs_repository_fix: "run inside the repository, pass --repo <dir>, or pass --user for ~/.codex/hooks.json",
    without_repository: None,
    unplaced: None,
    refused: files::UNPARSED,
    installed_note: Some(|_, _| format!("\n{TRUST_NOTE}")),
    status_note: Some(|_, _| status_note()),
};

/// What Codex asks before foremAIn's hooks run. foremAIn never bypasses it.
pub const TRUST_NOTE: &str = "Codex runs these hooks only after you trust them: start codex and approve them with /hooks (a project's hooks also need the project trusted). foremAIn never passes --dangerously-bypass-hook-trust.";

/// The line `adapter status codex` ends with.
fn status_note() -> String {
    format!("codex: hook format targeted: Codex {TARGET_VERSION}; {TRUST_NOTE}")
}

/// The hooks file: the project's `.codex/hooks.json`, or with `--user`
/// `$CODEX_HOME/hooks.json` (`~/.codex` when `CODEX_HOME` is unset).
fn hooks_path(p: &Place<'_>) -> Result<PathBuf, String> {
    if let Some(r) = p.root {
        return Ok(r.join(PROJECT_HOOKS_FILE));
    }
    let home = match p.var("CODEX_HOME") {
        Some(h) => PathBuf::from(h),
        None => p.home()?.join(".codex"),
    };
    Ok(home.join(USER_HOOKS_FILE))
}

/// A `foremain review` turn: the sandbox is `read-only`.
fn review_argv(t: &crate::harness::ReviewTurn<'_>) -> Vec<String> {
    let mut v: Vec<String> = vec![
        t.program.unwrap_or("codex").into(),
        "exec".into(),
        "--sandbox".into(),
        "read-only".into(),
        "--ephemeral".into(),
        "-C".into(),
        t.dir.display().to_string(),
    ];
    if let Some(m) = t.model {
        v.extend(["-m".into(), m.into()]);
    }
    v.push(t.prompt.into());
    v
}

/// A `foremain loop` turn: the sandbox is `workspace-write`.
fn loop_argv(t: &crate::harness::LoopTurn<'_>) -> Vec<String> {
    vec![
        t.program.unwrap_or("codex").into(),
        "exec".into(),
        "--sandbox".into(),
        "workspace-write".into(),
        "--ephemeral".into(),
        "-C".into(),
        t.dir.display().to_string(),
        t.prompt.into(),
    ]
}

/// A driven turn: `workspace-write` for edits, else `read-only`. It starts
/// afresh each time; Codex sessions are not resumed.
fn driven_argv(t: &crate::harness::DrivenTurn<'_>) -> Vec<String> {
    let sandbox = if t.mode == foremain_core::drive::Mode::Edits {
        "workspace-write"
    } else {
        "read-only"
    };
    vec![
        "codex".into(),
        "exec".into(),
        "--sandbox".into(),
        sandbox.into(),
        "-C".into(),
        t.dir.into(),
        t.text.into(),
    ]
}

/// The Codex version whose hook format this adapter targets.
pub const TARGET_VERSION: &str = "0.172";

/// The command prefix every foremAIn entry in `.codex/hooks.json` starts
/// with. It is how `uninstall` finds exactly its own entries.
pub const COMMAND_PREFIX: &str = "foremain hook --harness codex ";

/// The `PreToolUse` matcher in `.codex/hooks.json`. Codex reports its shell
/// and unified-exec tools as `Bash` in hook input.
pub const PRE_TOOL_MATCHER: &str = "^(Bash|apply_patch)$";

/// The tool names this adapter turns into a shell command or a file write,
/// as the matcher selects them. `shell`, `exec_command` and `local_shell`
/// are also read, as older Codex versions named their shell tools, but the
/// matcher does not pass them.
pub fn parsed_tools() -> Vec<&'static str> {
    vec!["Bash", "apply_patch"]
}

/// Codex's hook name for a core event.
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

/// Quote one word for a POSIX shell, only when it needs it.
pub fn shell_quote(w: &str) -> String {
    if !w.is_empty()
        && w.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./=:@%+,^".contains(c))
    {
        return w.to_owned();
    }
    format!("'{}'", w.replace('\'', r"'\''"))
}

/// The shell command line of a Codex shell tool call. Codex sends a string;
/// older shell tools sent an argv array, where `[bash, -lc, script]` carries
/// the script and any other array is quoted word by word.
fn shell_command(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(a) => {
            let words: Vec<&str> = a.iter().filter_map(Value::as_str).collect();
            match words.as_slice() {
                [sh, flag, script]
                    if matches!(sh.rsplit('/').next(), Some("bash" | "sh" | "zsh" | "dash"))
                        && matches!(*flag, "-c" | "-lc" | "-cl") =>
                {
                    (*script).to_owned()
                }
                _ => words
                    .iter()
                    .map(|w| shell_quote(w))
                    .collect::<Vec<_>>()
                    .join(" "),
            }
        }
        _ => String::new(),
    }
}

/// Every file an `apply_patch` envelope writes: `*** Add File:`,
/// `*** Update File:`, `*** Delete File:` and `*** Move to:` lines, in order,
/// without repeats.
pub fn patch_paths(patch: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in patch.lines() {
        let line = line.trim_end();
        let rest = [
            "*** Add File:",
            "*** Update File:",
            "*** Delete File:",
            "*** Move to:",
        ]
        .iter()
        .find_map(|p| line.strip_prefix(p));
        if let Some(p) = rest.map(str::trim).filter(|p| !p.is_empty())
            && !out.iter().any(|o| o == p)
        {
            out.push(p.to_owned());
        }
    }
    out
}

/// Parse Codex's hook JSON for `kind`. Unknown fields are ignored; empty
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
        let input = v.get("tool_input").cloned().unwrap_or(Value::Null);
        // A shell call may name its own directory; the command runs there.
        if let Some(dir) = str_field(&input, "workdir") {
            ev.cwd = Some(common::join_workdir(ev.cwd.as_deref(), dir));
        }
        let command = input.get("command").map_or_else(String::new, shell_command);
        ev.tool = Some(match name.as_str() {
            "Bash" | "shell" | "exec_command" | "local_shell" => Tool::Shell {
                command: if command.is_empty() {
                    str_field(&input, "cmd").unwrap_or_default()
                } else {
                    command
                },
            },
            "apply_patch" => {
                let text = if command.is_empty() {
                    str_field(&input, "input").unwrap_or_default()
                } else {
                    command
                };
                let paths = patch_paths(&text);
                if paths.is_empty() {
                    Tool::Other { name }
                } else {
                    Tool::Writes { tool: name, paths }
                }
            }
            _ => Tool::Other { name },
        });
    }
    Ok(ev)
}

/// Codex's rules for its output: added context only at session start and
/// prompt submit; before compaction it is shown to the person instead, so it
/// is not lost; `systemMessage` on every wired event but `PreToolUse` and
/// `SessionEnd`; `decision: block` to send the agent back.
const STYLE: Style = Style {
    hook_name,
    context: |k| match k {
        EventKind::SessionStart | EventKind::PromptSubmit => Context::Added,
        EventKind::ContextCompact => Context::Shown,
        EventKind::ToolBefore | EventKind::TurnEnd | EventKind::SessionEnd => Context::Dropped,
    },
    notices: |k| !matches!(k, EventKind::ToolBefore | EventKind::SessionEnd),
    send_back: "block",
};

/// Render an outcome as Codex expects it for `kind`.
pub fn render(kind: EventKind, outcome: &Outcome) -> Rendered {
    common::render_claude_style(&STYLE, kind, outcome)
}

/// The Codex hook each core event is wired to, its matcher, and its time
/// limit in seconds.
pub fn wiring() -> Vec<(&'static str, Option<&'static str>, EventKind, u32)> {
    vec![
        ("SessionStart", None, EventKind::SessionStart, 30),
        ("UserPromptSubmit", None, EventKind::PromptSubmit, 30),
        (
            "PreToolUse",
            Some(PRE_TOOL_MATCHER),
            EventKind::ToolBefore,
            30,
        ),
        ("Stop", None, EventKind::TurnEnd, 660),
        ("PreCompact", None, EventKind::ContextCompact, 30),
        ("SessionEnd", None, EventKind::SessionEnd, 3),
    ]
}

/// foremAIn's groups in `.codex/hooks.json`.
const HOOKS: HooksFile = HooksFile {
    prefix: COMMAND_PREFIX,
    wiring,
    named: false,
    drop_empty: false,
};

/// The command a wired event runs.
pub fn command_for(kind: EventKind) -> String {
    HOOKS.command(kind)
}

/// The `hooks` object foremAIn adds to `.codex/hooks.json`: one matcher
/// group per wired event.
pub fn hooks_json() -> Value {
    HOOKS.ours()
}

/// Remove every foremAIn matcher group from a parsed hooks file, dropping
/// event arrays that become empty. Entries foremAIn did not write are kept
/// as they were.
pub fn strip_ours(doc: &mut Value) {
    HOOKS.strip(doc);
}

/// Add foremAIn's matcher groups to a parsed hooks file (after removing any
/// earlier copy). Errors when the file is not shaped like a hooks file.
pub fn merge_ours(doc: &mut Value) -> Result<(), String> {
    HOOKS.merge(doc)
}

/// Which wired events a parsed hooks file carries foremAIn's current group
/// for, and which it lacks.
pub fn wired_events(doc: &Value) -> (Vec<&'static str>, Vec<&'static str>) {
    HOOKS.wired(doc)
}

/// Where Codex's hooks live under a repository's root (project).
pub const PROJECT_HOOKS_FILE: &str = ".codex/hooks.json";

/// Where Codex's hooks live under its home, `$CODEX_HOME` or `~/.codex`
/// (user).
pub const USER_HOOKS_FILE: &str = "hooks.json";

/// The change `install` (or `uninstall`) makes to `hooks.json`: foremAIn's
/// matcher groups added (or removed), every other entry kept, the file's own
/// bytes kept when nothing changes, and the file removed when uninstall
/// leaves only an empty `hooks` object. Blank text is not valid JSON.
pub fn hooks_change(hooks: &FileState, install: bool) -> Result<FileChange, String> {
    let mut doc = match &hooks.text {
        Some(t) => files::parse_json(&hooks.path, t)?,
        None => serde_json::json!({}),
    };
    if install {
        merge_ours(&mut doc).map_err(|e| format!("{}: {e}", hooks.path.display()))?;
    } else {
        strip_ours(&mut doc);
    }
    let empty = doc.as_object().is_some_and(|o| {
        o.iter()
            .all(|(k, v)| k == "hooks" && v.as_object().is_some_and(serde_json::Map::is_empty))
    });
    Ok(FileChange {
        path: hooks.path.clone(),
        before: hooks.text.clone(),
        after: files::json_after(hooks.text.as_deref(), &doc, install, empty),
    })
}

/// What `status` says about `hooks.json`: its wired events, its parse error,
/// or that it is absent.
pub fn hooks_status(hooks: &FileState) -> Status {
    files::wired_status(hooks, files::parse_json, wired_events).0
}

#[cfg(test)]
mod tests {
    use foremain_core::guard::{GuardId, Refusal};
    use serde_json::json;

    use super::*;

    #[test]
    fn shell_and_patch_tools_become_core_tools() {
        let e = parse_input(
            EventKind::ToolBefore,
            r#"{"session_id":"s","cwd":"/w","hook_event_name":"PreToolUse","model":"m","turn_id":"t","tool_name":"Bash","tool_use_id":"u","tool_input":{"command":"git status"}}"#,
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
        let patch = "*** Begin Patch\n*** Add File: a.txt\n+x\n*** Update File: src/b.rs\n*** Move to: src/c.rs\n@@\n-y\n+z\n*** Delete File: d.txt\n*** End Patch\n";
        let input = json!({"tool_name": "apply_patch", "tool_input": {"command": patch}});
        let e = parse_input(EventKind::ToolBefore, &input.to_string()).unwrap();
        assert_eq!(
            e.tool,
            Some(Tool::Writes {
                tool: "apply_patch".into(),
                paths: vec![
                    "a.txt".into(),
                    "src/b.rs".into(),
                    "src/c.rs".into(),
                    "d.txt".into()
                ]
            })
        );
        let e = parse_input(
            EventKind::ToolBefore,
            r#"{"tool_name":"mcp__x__y","tool_input":{}}"#,
        )
        .unwrap();
        assert!(matches!(e.tool, Some(Tool::Other { .. })));
    }

    #[test]
    fn argv_shell_calls_and_workdir() {
        let e = parse_input(
            EventKind::ToolBefore,
            r#"{"cwd":"/w","tool_name":"Bash","tool_input":{"command":["bash","-lc","git reset --hard"],"workdir":"sub"}}"#,
        )
        .unwrap();
        assert_eq!(e.cwd.as_deref(), Some("/w/sub"));
        assert_eq!(
            e.tool,
            Some(Tool::Shell {
                command: "git reset --hard".into()
            })
        );
        let e = parse_input(
            EventKind::ToolBefore,
            r#"{"cwd":"/w","tool_name":"Bash","tool_input":{"command":["git","commit","-m","a b"],"workdir":"/x"}}"#,
        )
        .unwrap();
        assert_eq!(e.cwd.as_deref(), Some("/x"));
        assert_eq!(
            e.tool,
            Some(Tool::Shell {
                command: "git commit -m 'a b'".into()
            })
        );
    }

    #[test]
    fn bad_input_is_an_error_and_empty_input_is_not() {
        assert!(parse_input(EventKind::SessionStart, "{").is_err());
        assert!(parse_input(EventKind::SessionStart, "[]").is_err());
        assert!(parse_input(EventKind::SessionStart, "").is_ok());
        let e = parse_input(
            EventKind::TurnEnd,
            r#"{"stop_hook_active":true,"last_assistant_message":null}"#,
        )
        .unwrap();
        assert!(e.continuing);
        let e = parse_input(EventKind::SessionStart, r#"{"source":"resume"}"#).unwrap();
        assert_eq!(e.source.as_deref(), Some("resume"));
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
        assert_eq!(
            (r.exit, r.stdout.as_str(), r.stderr.as_str()),
            (2, "", "Refused: x\n")
        );
    }

    #[test]
    fn context_notices_and_send_back() {
        let o = Outcome {
            context: vec!["a".into(), "b".into()],
            notices: vec!["n".into()],
            ..Outcome::default()
        };
        let v: Value = serde_json::from_str(&render(EventKind::PromptSubmit, &o).stdout).unwrap();
        assert_eq!(v["hookSpecificOutput"]["hookEventName"], "UserPromptSubmit");
        assert_eq!(v["hookSpecificOutput"]["additionalContext"], "a\n\nb");
        assert_eq!(v["systemMessage"], "n");
        // Before compaction the context is shown to the person.
        let v: Value = serde_json::from_str(&render(EventKind::ContextCompact, &o).stdout).unwrap();
        assert!(v.get("hookSpecificOutput").is_none());
        assert_eq!(v["systemMessage"], "n\na\nb");
        let o = Outcome {
            send_back: Some("fix it".into()),
            notices: vec!["red".into()],
            ..Outcome::default()
        };
        let v: Value = serde_json::from_str(&render(EventKind::TurnEnd, &o).stdout).unwrap();
        assert_eq!(v["decision"], "block");
        assert_eq!(v["reason"], "fix it");
        assert_eq!(v["systemMessage"], "red");
        // Stop with nothing to say prints nothing (valid: empty, exit 0).
        assert_eq!(
            render(EventKind::TurnEnd, &Outcome::default()),
            Rendered::default()
        );
        assert_eq!(render(EventKind::SessionEnd, &o), Rendered::default());
    }

    #[test]
    fn merge_and_strip_keep_foreign_entries() {
        let mut doc: Value = serde_json::from_str(
            r#"{"description":"mine","hooks":{"SessionStart":[{"hooks":[{"type":"command","command":"abus deliver --hook claude-code"}]}],"PostToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"x"}]}]}}"#,
        )
        .unwrap();
        let orig = doc.clone();
        merge_ours(&mut doc).unwrap();
        merge_ours(&mut doc).unwrap();
        assert_eq!(doc["hooks"]["SessionStart"].as_array().unwrap().len(), 2);
        let (have, lack) = wired_events(&doc);
        assert_eq!(have.len(), 6);
        assert_eq!(lack, Vec::<&str>::new());
        strip_ours(&mut doc);
        assert_eq!(doc, orig);
        assert_eq!(wired_events(&doc).0.len(), 0);
        let mut bad = json!({"hooks": []});
        assert!(merge_ours(&mut bad).is_err());
    }

    #[test]
    fn shipped_hooks_json_matches_the_wiring() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../adapters/codex/hooks.json"
        );
        let v: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        assert_eq!(v, hooks_json());
    }

    fn hooks(text: Option<&str>) -> FileState {
        FileState {
            path: "/r/.codex/hooks.json".into(),
            text: text.map(str::to_owned),
        }
    }

    const FOREIGN: &str = r#"{"hooks":{"SessionStart":[{"hooks":[{"type":"command","command":"abus deliver --hook claude-code"}]}]}}"#;

    #[test]
    fn install_writes_an_absent_file_as_pretty_json() {
        let c = hooks_change(&hooks(None), true).unwrap();
        assert_eq!(c.path, std::path::Path::new("/r/.codex/hooks.json"));
        assert_eq!(c.before, None);
        assert_eq!(c.after, Some(files::pretty_json(&hooks_json())));
        assert!(c.changed());
    }

    #[test]
    fn install_into_an_empty_object_or_beside_foreign_entries() {
        let c = hooks_change(&hooks(Some("{}")), true).unwrap();
        assert_eq!(c.after, Some(files::pretty_json(&hooks_json())));
        let installed = hooks_change(&hooks(Some(FOREIGN)), true)
            .unwrap()
            .after
            .unwrap();
        let doc: Value = serde_json::from_str(&installed).unwrap();
        assert_eq!(doc["hooks"]["SessionStart"].as_array().unwrap().len(), 2);
        assert_eq!(wired_events(&doc).1, Vec::<&str>::new());
        let removed = hooks_change(&hooks(Some(&installed)), false)
            .unwrap()
            .after
            .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&removed).unwrap(),
            serde_json::from_str::<Value>(FOREIGN).unwrap()
        );
    }

    #[test]
    fn uninstall_removes_a_file_left_with_only_an_empty_hooks_object() {
        let installed = files::pretty_json(&hooks_json());
        let c = hooks_change(&hooks(Some(&installed)), false).unwrap();
        assert_eq!(
            (c.before.as_deref(), c.after),
            (Some(installed.as_str()), None)
        );
        assert!(!hooks_change(&hooks(None), false).unwrap().changed());
        let mut other = hooks_json();
        other["x"] = Value::from(1);
        let c = hooks_change(&hooks(Some(&other.to_string())), false).unwrap();
        let left = json!({"hooks": {}, "x": 1});
        assert_eq!(c.after, Some(files::pretty_json(&left)));
        for kept in [r#"{"hooks":{}}"#, r#"{"hooks":{},"x":1}"#] {
            let c = hooks_change(&hooks(Some(kept)), false).unwrap();
            assert_eq!(c.after.as_deref(), Some(kept));
        }
    }

    #[test]
    fn reinstall_keeps_the_persons_formatting() {
        let compact = hooks_json().to_string();
        let c = hooks_change(&hooks(Some(&compact)), true).unwrap();
        assert_eq!(c.after.as_deref(), Some(compact.as_str()));
        assert!(!c.changed());
    }

    #[test]
    fn install_refuses_blank_invalid_or_misshapen_json() {
        for text in ["", "{ not json"] {
            let e = hooks_change(&hooks(Some(text)), true).unwrap_err();
            assert!(
                e.starts_with("/r/.codex/hooks.json is not valid JSON: "),
                "{e}"
            );
        }
        let e = hooks_change(&hooks(Some("[]")), true).unwrap_err();
        assert_eq!(e, "/r/.codex/hooks.json: the file is not a JSON object");
        let e = hooks_change(&hooks(Some(r#"{"hooks":[]}"#)), true).unwrap_err();
        assert_eq!(
            e,
            "/r/.codex/hooks.json: its \"hooks\" key is not an object"
        );
    }

    #[test]
    fn status_lines_for_wired_missing_absent_and_invalid() {
        let s = hooks_status(&hooks(Some(&hooks_json().to_string())));
        assert_eq!(
            s,
            Status {
                lines: vec!["/r/.codex/hooks.json: 6 of 6 events wired".into()],
                ok: true
            }
        );
        let s = hooks_status(&hooks(Some(FOREIGN)));
        assert_eq!(
            s,
            Status {
                lines: vec![
                    "/r/.codex/hooks.json: 0 of 6 events wired (missing: SessionStart, UserPromptSubmit, PreToolUse, Stop, PreCompact, SessionEnd)".into()
                ],
                ok: false
            }
        );
        let s = hooks_status(&hooks(None));
        assert_eq!(
            s,
            Status {
                lines: vec!["/r/.codex/hooks.json: absent".into()],
                ok: false
            }
        );
        for text in ["", "{"] {
            let s = hooks_status(&hooks(Some(text)));
            assert!(!s.ok);
            assert_eq!(s.lines.len(), 1);
            assert!(
                s.lines[0].starts_with("/r/.codex/hooks.json is not valid JSON: "),
                "{:?}",
                s.lines
            );
        }
    }
}
