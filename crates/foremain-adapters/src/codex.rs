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

use foremain_core::event::{Event, EventKind, Outcome, Tool};
use serde_json::{Map, Value, json};

use crate::Rendered;

/// The harness name on the command line.
pub const HARNESS: &str = "codex";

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

fn str_field(v: &Value, k: &str) -> Option<String> {
    v.get(k)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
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
        let input = v.get("tool_input").cloned().unwrap_or(Value::Null);
        // A shell call may name its own directory; the command runs there.
        if let Some(dir) = str_field(&input, "workdir") {
            ev.cwd = Some(match &ev.cwd {
                Some(base) if !dir.starts_with('/') => {
                    format!("{}/{dir}", base.trim_end_matches('/'))
                }
                _ => dir,
            });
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

/// Render an outcome as Codex expects it for `kind`.
pub fn render(kind: EventKind, outcome: &Outcome) -> Rendered {
    if let Some(r) = &outcome.refusal {
        return Rendered {
            stdout: String::new(),
            stderr: format!("{}\n", r.text),
            exit: 2,
        };
    }
    let mut obj = Map::new();
    let mut notices = outcome.notices.clone();
    if !outcome.context.is_empty() {
        match kind {
            EventKind::SessionStart | EventKind::PromptSubmit => {
                obj.insert(
                    "hookSpecificOutput".into(),
                    json!({
                        "hookEventName": hook_name(kind),
                        "additionalContext": outcome.context.join("\n\n"),
                    }),
                );
            }
            // Codex takes no added context before compaction; show it to
            // the person instead, so it is not lost.
            EventKind::ContextCompact => notices.extend(outcome.context.iter().cloned()),
            _ => {}
        }
    }
    if let Some(reason) = &outcome.send_back
        && kind == EventKind::TurnEnd
    {
        obj.insert("decision".into(), json!("block"));
        obj.insert("reason".into(), json!(reason));
    }
    // `systemMessage` is a common field of every wired event except
    // `PreToolUse` and `SessionEnd`.
    if !notices.is_empty() && !matches!(kind, EventKind::ToolBefore | EventKind::SessionEnd) {
        obj.insert("systemMessage".into(), json!(notices.join("\n")));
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

/// The command a wired event runs.
pub fn command_for(kind: EventKind) -> String {
    format!("{COMMAND_PREFIX}{}", kind.name())
}

/// The `hooks` object foremAIn adds to `.codex/hooks.json`: one matcher
/// group per wired event.
pub fn hooks_json() -> Value {
    let mut hooks = Map::new();
    for (hook, matcher, kind, timeout) in wiring() {
        let mut group = Map::new();
        if let Some(m) = matcher {
            group.insert("matcher".into(), json!(m));
        }
        group.insert(
            "hooks".into(),
            json!([{"type": "command", "command": command_for(kind), "timeout": timeout}]),
        );
        hooks.insert(hook.into(), Value::Array(vec![Value::Object(group)]));
    }
    json!({ "hooks": hooks })
}

/// True when a matcher group carries a foremAIn command.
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

/// Remove every foremAIn matcher group from a parsed hooks file, dropping
/// event arrays that become empty. Entries foremAIn did not write are kept
/// as they were.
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
}

/// Add foremAIn's matcher groups to a parsed hooks file (after removing any
/// earlier copy). Errors when the file is not shaped like a hooks file.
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

/// Which wired events a parsed hooks file carries foremAIn's current entry
/// for, and which it lacks.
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
}
