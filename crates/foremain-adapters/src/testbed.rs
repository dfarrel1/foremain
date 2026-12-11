//! The `testbed` adapter: a harness that exists only in test builds
//! (feature `test-harness`) and proves the adapter contract. Everything a
//! harness supplies is here: this module with its [`SPEC`], plus a
//! `Harness` variant, its name, and its arm in [`crate::spec`]. The golden,
//! parity and `adapter` suites then run it as they run every harness.
//!
//! Hook input is Claude Code's (`session_id`, `cwd`, `hook_event_name`,
//! `tool_name`, `tool_input`), read by Claude Code's parser; output is
//! Claude Code's. One difference: testbed's shell tool cannot run a call in
//! the background, so a `Bash` call carries no
//! [`ShellCall`](foremain_core::event::ShellCall).
//!
//! `adapter install testbed` merges foremAIn's groups into
//! `.testbed/hooks.json` (with `--user`, `~/.testbed/hooks.json`), each
//! running `foremain hook --harness testbed <event>`, writes the `AGENTS.md`
//! block in a repository, and copies the skills into `~/.testbed/skills`.

use std::path::PathBuf;

use foremain_core::event::{Event, EventKind};
use serde_json::Value;

use crate::claude_code;
use crate::common::{HooksFile, Wire};
use crate::files::{self, FileChange, FileState, FileWiring, Place, Scope, Status, WiredFile};
use crate::harness::{DeliveryFormat, DeliveryHook, Harness, HarnessSpec, Wiring};

/// What foremAIn knows about this harness ([`HarnessSpec`]).
pub const SPEC: HarnessSpec = HarnessSpec {
    harness: Harness::Testbed,
    program: "testbed",
    // No real program, so no version's hook format to target.
    target_version: None,
    // The `PreToolUse` group has no matcher: every tool call reaches the hook.
    pre_tool_matcher: None,
    parse_input,
    render: claude_code::render,
    parsed_tools: claude_code::parsed_tools,
    // No session files to read.
    transcript: None,
    skills_dir: Some(SKILLS_DIR),
    scratch_root: None,
    config_dir: None,
    // foremAIn never starts testbed (`run`, `review`, `loop`, `drive`).
    launch: None,
    project_instructions: &["AGENTS.md"],
    transcript_dir: None,
    // Bus events reach a session as plain text, from `SessionStart` on.
    delivery: Some(DeliveryHook {
        format: DeliveryFormat::Plain,
        extra_session_start_events: &[],
        first_turn_starts_session: false,
    }),
    claude_shaped_hook_input: true,
    // One configuration, no accounts.
    account_dirs: None,
    session_account: None,
    wiring: Wiring::Files(WIRING),
};

/// How `adapter install|uninstall|status testbed` wires testbed: the hooks
/// file, and in a repository the `AGENTS.md` block.
pub const WIRING: FileWiring = FileWiring {
    files: &[WiredFile {
        scopes: &[Scope::Project, Scope::User],
        path: hooks_path,
        change: |f, s, _| files::without_note(hooks_change(f, s.install)),
        status: |f, _| hooks_status(f),
        unreadable_is_absent: false,
    }],
    instructions: Some("AGENTS.md"),
    needs_repository: "testbed project hooks and AGENTS.md live at a repository's root",
    needs_repository_fix: "run inside the repository, pass --repo <dir>, or pass --user",
    without_repository: None,
    unplaced: None,
    refused: files::UNPARSED,
    installed_note: None,
    status_note: None,
};

/// The hooks file, under a repository's root (project) or the home
/// directory (user).
pub const HOOKS_FILE: &str = ".testbed/hooks.json";

/// The user skills directory, under the home directory.
pub const SKILLS_DIR: &str = ".testbed/skills";

/// The command prefix of every foremAIn group in the hooks file; it is how
/// uninstall finds exactly its own groups.
pub const COMMAND_PREFIX: &str = "foremain hook --harness testbed ";

fn hooks_path(p: &Place<'_>) -> Result<PathBuf, String> {
    match p.root {
        Some(r) => Ok(r.join(HOOKS_FILE)),
        None => Ok(p.home()?.join(HOOKS_FILE)),
    }
}

/// Testbed's hook input for `kind`: Claude Code's, with no shell call
/// facts, since testbed's shell tool has no background mode.
pub fn parse_input(kind: EventKind, input: &str) -> Result<Event, String> {
    claude_code::parse_input(kind, input).map(|ev| Event {
        shell_call: None,
        ..ev
    })
}

/// Every core event, under Claude Code's hook name, with no matcher and a
/// 30 second time limit.
fn wiring() -> Vec<Wire> {
    EventKind::ALL
        .into_iter()
        .map(|k| (claude_code::hook_name(k), None, k, 30))
        .collect()
}

/// foremAIn's groups in the hooks file; an emptied `hooks` key is removed.
const HOOKS: HooksFile = HooksFile {
    prefix: COMMAND_PREFIX,
    wiring,
    named: false,
    drop_empty: true,
};

fn merge_ours(doc: &mut Value) -> Result<(), String> {
    HOOKS.merge(doc)
}

fn strip_ours(doc: &mut Value) {
    HOOKS.strip(doc);
}

fn wired_events(doc: &Value) -> (Vec<&'static str>, Vec<&'static str>) {
    HOOKS.wired(doc)
}

/// The change `install` (or `uninstall`) makes to the hooks file:
/// foremAIn's groups added (or removed), every other entry kept, the file's
/// own bytes kept when nothing changes, the file removed when uninstall
/// leaves it empty.
pub fn hooks_change(hooks: &FileState, install: bool) -> Result<FileChange, String> {
    files::json_change(hooks, install, merge_ours, strip_ours).map(|(c, _)| c)
}

/// What `status` says about the hooks file: `N of M events wired`, its
/// parse error, or that it is absent.
pub fn hooks_status(hooks: &FileState) -> Status {
    files::wired_status(hooks, files::parse_json_or_empty, wired_events).0
}

#[cfg(test)]
mod tests {
    use foremain_core::event::{ShellCall, Tool};

    use super::*;

    #[test]
    fn claude_code_input_without_shell_call_facts() {
        let input = r#"{"session_id":"s","cwd":"/w","hook_event_name":"PreToolUse","tool_name":"Bash","tool_input":{"command":"git status","timeout":600000}}"#;
        let claude = claude_code::parse_input(EventKind::ToolBefore, input).unwrap();
        assert_eq!(
            claude.shell_call,
            Some(ShellCall {
                timeout_ms: Some(600_000),
                background: false
            })
        );
        let ev = parse_input(EventKind::ToolBefore, input).unwrap();
        assert_eq!(ev.shell_call, None);
        assert_eq!(
            ev.tool,
            Some(Tool::Shell {
                command: "git status".into()
            })
        );
        assert_eq!(
            Event {
                shell_call: None,
                ..claude
            },
            ev
        );
    }

    #[test]
    fn install_wires_every_event_and_uninstall_removes_the_file() {
        let path = PathBuf::from("/r/.testbed/hooks.json");
        let absent = FileState {
            path: path.clone(),
            text: None,
        };
        assert_eq!(
            hooks_status(&absent).lines,
            ["/r/.testbed/hooks.json: absent"]
        );
        let installed = hooks_change(&absent, true).unwrap().after.unwrap();
        let wired = FileState {
            path,
            text: Some(installed.clone()),
        };
        let status = hooks_status(&wired);
        assert!(status.ok, "{status:?}");
        assert_eq!(
            status.lines,
            ["/r/.testbed/hooks.json: 6 of 6 events wired"]
        );
        let doc: Value = serde_json::from_str(&installed).unwrap();
        let group = &doc["hooks"]["PreToolUse"][0];
        assert_eq!(group.get("matcher"), None);
        assert_eq!(
            group["hooks"][0]["command"],
            "foremain hook --harness testbed tool.before"
        );
        assert_eq!(hooks_change(&wired, true).unwrap().after, Some(installed));
        assert_eq!(hooks_change(&wired, false).unwrap().after, None);
    }

    #[test]
    fn uninstall_keeps_entries_foremain_did_not_write() {
        let theirs =
            r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"mine"}]}]},"x":1}"#;
        let file = FileState {
            path: PathBuf::from("/h/.testbed/hooks.json"),
            text: Some(theirs.into()),
        };
        let installed = hooks_change(&file, true).unwrap().after.unwrap();
        let back = FileState {
            path: file.path.clone(),
            text: Some(installed),
        };
        let after: Value =
            serde_json::from_str(&hooks_change(&back, false).unwrap().after.unwrap()).unwrap();
        assert_eq!(after, serde_json::from_str::<Value>(theirs).unwrap());
    }
}
