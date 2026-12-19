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

use std::path::{Path, PathBuf};

use foremain_core::event::{Event, EventKind, Outcome, Tool};
use serde_json::{Map, Value, json};

use crate::Rendered;
use crate::common::{self, first_bool, first_str, str_field};
use crate::files::{
    self, FileChange, FileState, FileWiring, Place, Refused, Scope, Status, WiredFile,
    WithoutRepository,
};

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
        roots: crate::harness::TranscriptRoots::Own(AGENT_DIR),
    }),
    delivery: Some(crate::harness::DeliveryHook {
        format: crate::harness::DeliveryFormat::Plain,
        extra_session_start_events: &[],
        first_turn_starts_session: false,
    }),
    claude_shaped_hook_input: false,
    account_dirs: None,
    session_account: None,
    wiring: crate::harness::Wiring::Files(WIRING),
};

/// pi's agent directory: `PI_CODING_AGENT_DIR`, else `~/.pi/agent`.
pub const AGENT_DIR: crate::harness::ConfigDir = crate::harness::ConfigDir {
    var: "PI_CODING_AGENT_DIR",
    under_home: ".pi/agent",
};

/// How `adapter install|uninstall|status pi` wires pi: the extension in
/// pi's extensions directory, and in a repository the `AGENTS.md` block. The
/// extension is per person, the block per repository, so outside a
/// repository the extension alone is wired.
pub const WIRING: FileWiring = FileWiring {
    files: &[WiredFile {
        scopes: &[Scope::Project],
        path: extension_path,
        change: |f, s, _| files::without_note(extension_change(f, s.install)),
        status: |f, _| extension_status(f),
        unreadable_is_absent: false,
    }],
    instructions: Some("AGENTS.md"),
    needs_repository: "AGENTS.md lives at a repository's root",
    needs_repository_fix: "pass --repo <dir> naming a git work tree",
    without_repository: Some(WithoutRepository {
        status: "AGENTS.md: not in a repository (run inside one, or pass --repo <dir>)",
        change: "not in a repository: AGENTS.md (the skills index) is left alone; run this inside each repository pi works in, or pass --repo <dir>",
    }),
    unplaced: Some(Refused {
        why: "neither PI_CODING_AGENT_DIR nor HOME is set",
        fix: "set HOME (or PI_CODING_AGENT_DIR), then re-run",
    }),
    refused: Refused {
        why: "foremAIn writes only its own files, and never replaces one",
        fix: "move that file away, then re-run",
    },
    installed_note: Some(|_, p| {
        format!(
            "\npi loads extensions when it starts: restart pi (or /reload) to use it.{}",
            legacy(p)
        )
    }),
    status_note: Some(|_, p| status_note(p)),
};

/// pi's extensions directory, under its agent directory ([`AGENT_DIR`]).
pub const EXTENSIONS_DIR: &str = "extensions";

/// pi's extensions directory, in its agent directory ([`AGENT_DIR`]).
fn extensions_dir(p: &Place<'_>) -> Result<PathBuf, String> {
    p.var(AGENT_DIR.var)
        .map(PathBuf::from)
        .or_else(|| p.home.map(|h| h.join(AGENT_DIR.under_home)))
        .map(|d| d.join(EXTENSIONS_DIR))
        .ok_or_else(|| "no pi agent directory".to_owned())
}

/// The extension file ([`EXTENSION_FILE`]) in pi's extensions directory.
fn extension_path(p: &Place<'_>) -> Result<PathBuf, String> {
    extensions_dir(p).map(|d| d.join(EXTENSION_FILE))
}

/// The note about the agent-bus extension when it is installed beside
/// foremAIn's ([`legacy_note`]); empty when it is not.
fn legacy(p: &Place<'_>) -> String {
    extensions_dir(p)
        .map(|d| d.join(LEGACY_EXTENSION_FILE))
        .ok()
        .filter(|f| (p.is_file)(f))
        .map_or_else(String::new, |f| legacy_note(&f))
}

/// The lines `adapter status pi` ends with: the agent-bus note, then the
/// extension API targeted.
fn status_note(p: &Place<'_>) -> String {
    let target = format!(
        "pi: extension API targeted: pi {TARGET_VERSION}; the git shim covers git run outside pi's bash tool (foremain adapter install git)"
    );
    match legacy(p).trim_start_matches('\n') {
        "" => target,
        note => format!("{note}\n{target}"),
    }
}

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

/// The event table in the shipped extension's header comment, rendered from
/// [`wiring`]: a pi event wired twice reads "first" on its first row and
/// "later" on its second. The shipped header contains exactly this table.
pub fn header_table() -> String {
    let row = |a: &str, b: &str| format!(" * | {a:<32} | {b:<16} |\n");
    let mut out = row("pi event", "foremAIn event");
    out.push_str(&format!(" * |{}|{}|\n", "-".repeat(34), "-".repeat(18)));
    let wires = wiring();
    for (i, (pi_event, kind)) in wires.iter().enumerate() {
        let twice = wires.iter().filter(|(e, _)| e == pi_event).count() > 1;
        let first = !wires[..i].iter().any(|(e, _)| e == pi_event);
        let name = match (twice, first) {
            (false, _) => (*pi_event).to_owned(),
            (true, true) => format!("first {pi_event}"),
            (true, false) => format!("later {pi_event}"),
        };
        out.push_str(&row(&name, kind.name()));
    }
    out
}

/// True when `text` is the extension foremAIn writes (any version).
pub fn is_ours(text: &str) -> bool {
    text.lines().next() == Some(EXTENSION_MARKER)
}

/// The file name of the agent-bus extension, which also delivers the bus
/// into pi.
pub const LEGACY_EXTENSION_FILE: &str = "agent-bus.ts";

/// The change `install` (or `uninstall`) makes to the extension file:
/// [`EXTENSION`] written (or the file removed). Refuses a file that is not
/// foremAIn's ([`is_ours`]).
pub fn extension_change(ext: &FileState, install: bool) -> Result<FileChange, String> {
    if let Some(t) = &ext.text
        && !is_ours(t)
    {
        return Err(format!(
            "{} exists and is not foremAIn's extension (its first line is not `{EXTENSION_MARKER}`)",
            ext.path.display()
        ));
    }
    Ok(FileChange {
        path: ext.path.clone(),
        before: ext.text.clone(),
        after: install.then(|| EXTENSION.to_owned()),
    })
}

/// What `status` says about the extension file: current, out of date, not
/// foremAIn's, or absent.
pub fn extension_status(ext: &FileState) -> Status {
    let path = ext.path.display();
    let (line, ok) = match ext.text.as_deref() {
        Some(EXTENSION) => (format!("{path}: current"), true),
        Some(t) if is_ours(t) => (
            format!("{path}: out of date (re-run: foremain adapter install pi --apply)"),
            false,
        ),
        Some(_) => (format!("{path}: not foremAIn's extension"), false),
        None => (format!("{path}: absent"), false),
    };
    Status {
        lines: vec![line],
        ok,
    }
}

/// What `install` and `status` say when `legacy`, the agent-bus extension
/// ([`LEGACY_EXTENSION_FILE`]), is installed beside foremAIn's.
pub fn legacy_note(legacy: &Path) -> String {
    format!(
        "\nnote: {} (the agent-bus extension) is also installed; it delivers the same bus events, so each would show twice. Move it out of the extensions directory once foremAIn's is in place.",
        legacy.display()
    )
}

#[cfg(test)]
mod tests {
    use foremain_core::guard::{GuardId, Refusal};

    use super::*;
    use crate::files::Step;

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

    fn ext(text: Option<&str>) -> FileState {
        FileState {
            path: "/a/extensions/foremain.ts".into(),
            text: text.map(str::to_owned),
        }
    }

    #[test]
    fn install_writes_the_extension_over_an_absent_empty_or_older_one() {
        let older = format!("{EXTENSION_MARKER}\nold\n");
        for before in [None, Some(older.as_str())] {
            let c = extension_change(&ext(before), true).unwrap();
            assert_eq!(c.path, Path::new("/a/extensions/foremain.ts"));
            assert_eq!(c.before.as_deref(), before);
            assert_eq!(c.after.as_deref(), Some(EXTENSION));
            assert!(c.changed());
        }
        let e = extension_change(&ext(Some("")), true).unwrap_err();
        assert!(e.contains("is not foremAIn's"), "{e}");
    }

    #[test]
    fn reinstall_changes_nothing_and_uninstall_removes_the_file() {
        let c = extension_change(&ext(Some(EXTENSION)), true).unwrap();
        assert!(!c.changed());
        let c = extension_change(&ext(Some(EXTENSION)), false).unwrap();
        assert_eq!((c.before.as_deref(), c.after), (Some(EXTENSION), None));
        assert!(!extension_change(&ext(None), false).unwrap().changed());
    }

    #[test]
    fn a_foreign_file_is_never_replaced_or_removed() {
        for install in [true, false] {
            let e = extension_change(&ext(Some("export default function () {}\n")), install)
                .unwrap_err();
            assert_eq!(
                e,
                "/a/extensions/foremain.ts exists and is not foremAIn's extension (its first line is not `// foremain: managed file`)"
            );
        }
    }

    #[test]
    fn status_lines_for_current_older_foreign_and_absent() {
        let older = format!("{EXTENSION_MARKER}\nold\n");
        let cases = [
            (Some(EXTENSION), "/a/extensions/foremain.ts: current", true),
            (
                Some(older.as_str()),
                "/a/extensions/foremain.ts: out of date (re-run: foremain adapter install pi --apply)",
                false,
            ),
            (
                Some("x\n"),
                "/a/extensions/foremain.ts: not foremAIn's extension",
                false,
            ),
            (None, "/a/extensions/foremain.ts: absent", false),
        ];
        for (text, line, ok) in cases {
            assert_eq!(
                extension_status(&ext(text)),
                Status {
                    lines: vec![line.to_owned()],
                    ok
                }
            );
        }
    }

    /// A place in project scope with home `/h`.
    fn at<'a>(
        root: Option<&'a Path>,
        env: &'a dyn Fn(&str) -> Option<String>,
        is_file: &'a dyn Fn(&Path) -> bool,
    ) -> Place<'a> {
        Place {
            is_file,
            ..Place::bare(Scope::Project, root, Some(Path::new("/h")), env)
        }
    }

    #[test]
    fn the_extension_is_in_the_agent_directory_from_its_variable_then_home() {
        let unset = |_: &str| None;
        let agent = |k: &str| (k == "PI_CODING_AGENT_DIR").then(|| "/a".to_owned());
        let empty = |k: &str| (k == "PI_CODING_AGENT_DIR").then(String::new);
        let no = |_: &Path| false;
        let path = WIRING.files[0].path;
        assert_eq!(
            path(&at(None, &unset, &no)),
            Ok(PathBuf::from("/h/.pi/agent/extensions/foremain.ts"))
        );
        assert_eq!(
            path(&at(Some(Path::new("/r")), &agent, &no)),
            Ok(PathBuf::from("/a/extensions/foremain.ts"))
        );
        assert_eq!(
            path(&at(None, &empty, &no)),
            Ok(PathBuf::from("/h/.pi/agent/extensions/foremain.ts"))
        );
        let homeless = Place {
            home: None,
            ..at(None, &unset, &no)
        };
        assert_eq!(path(&homeless), Err("no pi agent directory".to_owned()));
    }

    #[test]
    fn wiring_is_the_extension_then_agents_md_with_or_without_a_repository() {
        assert_eq!(WIRING.files.len(), 1);
        assert_eq!(WIRING.files[0].scopes, [Scope::Project]);
        assert!(!WIRING.files[0].unreadable_is_absent);
        assert_eq!(WIRING.instructions, Some("AGENTS.md"));
        assert_eq!(
            (WIRING.needs_repository, WIRING.needs_repository_fix),
            (
                "AGENTS.md lives at a repository's root",
                "pass --repo <dir> naming a git work tree"
            )
        );
        assert_eq!(
            WIRING.without_repository,
            Some(WithoutRepository {
                status: "AGENTS.md: not in a repository (run inside one, or pass --repo <dir>)",
                change: "not in a repository: AGENTS.md (the skills index) is left alone; run this inside each repository pi works in, or pass --repo <dir>",
            })
        );
        assert_eq!(
            WIRING.unplaced,
            Some(Refused {
                why: "neither PI_CODING_AGENT_DIR nor HOME is set",
                fix: "set HOME (or PI_CODING_AGENT_DIR), then re-run",
            })
        );
        assert_eq!(
            WIRING.refused,
            Refused {
                why: "foremAIn writes only its own files, and never replaces one",
                fix: "move that file away, then re-run",
            }
        );
    }

    #[test]
    fn the_notes_name_the_agent_bus_extension_only_when_it_is_a_file() {
        let unset = |_: &str| None;
        let no = |_: &Path| false;
        let agent_bus = |f: &Path| f == Path::new("/h/.pi/agent/extensions/agent-bus.ts");
        let restart = "\npi loads extensions when it starts: restart pi (or /reload) to use it.";
        let target = "pi: extension API targeted: pi 1.4; the git shim covers git run outside pi's bash tool (foremain adapter install git)";
        let installed = WIRING.installed_note.unwrap();
        let status = WIRING.status_note.unwrap();
        assert_eq!(installed(&[], &at(None, &unset, &no)), restart);
        assert_eq!(status(&[], &at(None, &unset, &no)), target);
        let note = legacy_note(Path::new("/h/.pi/agent/extensions/agent-bus.ts"));
        assert_eq!(
            installed(&[], &at(None, &unset, &agent_bus)),
            format!("{restart}{note}")
        );
        assert_eq!(
            status(&[], &at(None, &unset, &agent_bus)),
            format!("{}\n{target}", note.trim_start_matches('\n'))
        );
    }

    #[test]
    fn the_wired_file_changes_and_checks_the_extension() {
        let unset = |_: &str| None;
        let no = |_: &Path| false;
        let place = at(None, &unset, &no);
        let f = &WIRING.files[0];
        let step = Step {
            install: true,
            force_enable: false,
            scope: Scope::Project,
        };
        let (c, note) = (f.change)(&ext(None), step, &place).unwrap();
        assert_eq!(
            (c, note),
            (extension_change(&ext(None), true).unwrap(), String::new())
        );
        let older = format!("{EXTENSION_MARKER}\nold\n");
        let older = ext(Some(older.as_str()));
        assert_eq!((f.status)(&older, &place), extension_status(&older));
    }

    #[test]
    fn legacy_note_names_the_file() {
        assert_eq!(
            legacy_note(Path::new("/a/extensions/agent-bus.ts")),
            "\nnote: /a/extensions/agent-bus.ts (the agent-bus extension) is also installed; it delivers the same bus events, so each would show twice. Move it out of the extensions directory once foremAIn's is in place."
        );
    }

    /// The header's event table is the rendered one, with no row more.
    #[test]
    fn shipped_header_table_matches_the_render() {
        let shipped: Vec<&str> = EXTENSION
            .lines()
            .skip_while(|l| !l.starts_with(" * | pi event"))
            .take_while(|l| l.starts_with(" * |"))
            .collect();
        assert_eq!(shipped, header_table().lines().collect::<Vec<_>>());
    }
}
