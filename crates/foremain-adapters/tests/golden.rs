//! Golden outputs: every adapter's render of a fixed set of outcomes for
//! every core event, and its parse of a fixed set of inputs, compared byte
//! for byte with `tests/golden/<harness>/*.txt`, one directory per harness
//! in `Harness::ALL`. A refactor of the adapters must leave
//! these files unchanged; a deliberate output change updates them with
//! `FOREMAIN_UPDATE_GOLDEN=1 cargo test -p foremain-adapters --test golden --features test-harness`
//! (the feature adds the test-only `testbed` harness to `Harness::ALL`;
//! without it `tests/golden/testbed/` is not read).

use foremain_adapters::HarnessExt as _;
use std::fmt::Write as _;
use std::path::PathBuf;

use foremain_adapters::Harness;
use foremain_core::event::{EventKind, Outcome};
use foremain_core::guard::{GuardId, Refusal};

fn outcomes() -> Vec<(&'static str, Outcome)> {
    let refusal = Refusal {
        guard: GuardId::DestructiveGit,
        what: "git reset --hard".into(),
        text: "Refused: git reset --hard.".into(),
    };
    vec![
        ("empty", Outcome::default()),
        (
            "refusal",
            Outcome {
                refusal: Some(refusal.clone()),
                ..Outcome::default()
            },
        ),
        (
            "context",
            Outcome {
                context: vec!["ctx one".into(), "ctx two".into()],
                ..Outcome::default()
            },
        ),
        (
            "notices",
            Outcome {
                notices: vec!["note one".into(), "note two".into()],
                ..Outcome::default()
            },
        ),
        (
            "send_back",
            Outcome {
                send_back: Some("check is red".into()),
                ..Outcome::default()
            },
        ),
        (
            "everything",
            Outcome {
                refusal: None,
                context: vec!["ctx".into()],
                notices: vec!["note".into()],
                send_back: Some("again".into()),
            },
        ),
        (
            "refusal_and_context",
            Outcome {
                refusal: Some(refusal),
                context: vec!["ctx".into()],
                notices: vec!["note".into()],
                send_back: Some("again".into()),
            },
        ),
    ]
}

fn inputs() -> Vec<(&'static str, &'static str)> {
    vec![
        ("empty", ""),
        ("not_json", "{"),
        ("array", "[]"),
        (
            "claude_bash",
            r#"{"session_id":"s","cwd":"/w","transcript_path":"/t.jsonl","source":"resume","tool_name":"Bash","tool_input":{"command":"git status"}}"#,
        ),
        (
            "claude_write",
            r#"{"session_id":"s","cwd":"/w","tool_name":"Write","tool_input":{"file_path":"/w/a"}}"#,
        ),
        (
            "codex_patch",
            r#"{"session_id":"s","cwd":"/w","tool_name":"apply_patch","tool_input":{"command":"*** Begin Patch\n*** Add File: a.txt\n*** Update File: b.txt\n*** End Patch\n"}}"#,
        ),
        (
            "codex_argv_workdir",
            r#"{"cwd":"/w","tool_name":"Bash","tool_input":{"command":["bash","-lc","git push -f"],"workdir":"sub"}}"#,
        ),
        (
            "gemini_shell_dir",
            r#"{"session_id":"g","cwd":"/w","transcript_path":"/t","tool_name":"run_shell_command","tool_input":{"command":"ls","directory":"d"}}"#,
        ),
        (
            "gemini_replace",
            r#"{"tool_name":"replace","tool_input":{"file_path":"/w/x"}}"#,
        ),
        (
            "agy_run",
            r#"{"conversationId":"c","workspacePaths":["/ws"],"transcriptPath":"/t","continuationActive":true,"toolCall":{"name":"run_command","args":{"CommandLine":"git clean -fd","Cwd":"/ws/sub"}}}"#,
        ),
        (
            "agy_edit",
            r#"{"conversationId":"c","cwd":"/w","toolCall":{"name":"edit_file","args":{"Path":"/w/a","Target":"x","Replacement":"y"}}}"#,
        ),
        (
            "pi_bash",
            r#"{"session_id":"p","cwd":"/w","session_file":"/f","reason":"r","stop_hook_active":true,"tool_name":"bash","tool_input":{"command":"git reset --hard"}}"#,
        ),
        (
            "pi_write",
            r#"{"tool_name":"write","tool_input":{"path":"/w/a"}}"#,
        ),
        (
            "hermes_first_turn",
            r#"{"hook_event_name":"pre_llm_call","session_id":"h","cwd":"/gw","extra":{"is_first_turn":true}}"#,
        ),
        (
            "hermes_terminal",
            r#"{"tool_name":"terminal","tool_input":{"command":"git stash","workdir":"/r"}}"#,
        ),
        (
            "hermes_patch",
            r#"{"tool_name":"patch","tool_input":{"path":"/r/a","patch":"*** Update File: /r/b\n"}}"#,
        ),
    ]
}

fn check(h: Harness, name: &str, got: &str) {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden")
        .join(h.name());
    let path = dir.join(format!("{name}.txt"));
    if std::env::var_os("FOREMAIN_UPDATE_GOLDEN").is_some() {
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&path, got).unwrap();
        return;
    }
    assert!(
        dir.is_dir(),
        "{h}: no golden directory {}; run with FOREMAIN_UPDATE_GOLDEN=1",
        dir.display()
    );
    let want = std::fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!(
            "{h}: {}: {e}; run with FOREMAIN_UPDATE_GOLDEN=1",
            path.display()
        )
    });
    if want != got {
        let first = want
            .lines()
            .zip(got.lines())
            .position(|(a, b)| a != b)
            .unwrap_or(0);
        panic!(
            "{h} {name}: output changed at line {}:\nwant: {}\ngot:  {}",
            first + 1,
            want.lines().nth(first).unwrap_or(""),
            got.lines().nth(first).unwrap_or("")
        );
    }
}

#[test]
fn render_golden() {
    for h in Harness::ALL {
        let mut out = String::new();
        for kind in EventKind::ALL {
            for (label, o) in outcomes() {
                let r = h.render(kind, &o);
                writeln!(
                    out,
                    "{h} {} {label}: exit={} stdout={:?} stderr={:?}",
                    kind.name(),
                    r.exit,
                    r.stdout,
                    r.stderr
                )
                .unwrap();
            }
        }
        check(h, "render", &out);
    }
}

#[test]
fn parse_golden() {
    for h in Harness::ALL {
        let mut out = String::new();
        for kind in EventKind::ALL {
            for (label, input) in inputs() {
                writeln!(
                    out,
                    "{h} {} {label}: {:?}",
                    kind.name(),
                    h.parse_input(kind, input)
                )
                .unwrap();
            }
        }
        check(h, "parse", &out);
    }
}
