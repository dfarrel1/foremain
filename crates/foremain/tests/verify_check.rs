//! `verify.check` at `turn.end` (design 15.1), through Claude Code's and
//! Codex's `Stop` hook. Each case starts from `Stop` inputs recorded from the
//! real harness (Claude Code 2.1.336, Codex 0.172.0): the first stop of a
//! turn, and the stop after a hook sent the agent back
//! (`stop_hook_active: true`), with the fixture's directory and session put
//! in.

use crate::hook_fixture;

use std::path::Path;

use hook_fixture::{Env, Fixture};
use serde_json::Value;

const HARNESSES: [&str; 2] = ["claude-code", "codex"];

fn recorded(harness: &str, continuing: bool) -> Value {
    let dir = match harness {
        "claude-code" => "claude-code/2.1.336",
        _ => "codex/0.172.0",
    };
    let file = if continuing {
        "stop_continuing.json"
    } else {
        "stop.json"
    };
    let p = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../foremain-adapters/tests/fixtures")
        .join(dir)
        .join(file);
    let v: Value = serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap();
    assert_eq!(v["stop_hook_active"], continuing, "{harness} {file}");
    v
}

fn stop_input(f: &Fixture, continuing: bool) -> Value {
    let mut v = recorded(f.harness, continuing);
    v["cwd"] = Value::String(f.repo.display().to_string());
    v["session_id"] = Value::String("sess-verify".into());
    v
}

fn start_input(f: &Fixture) -> Value {
    serde_json::json!({
        "session_id": "sess-verify",
        "cwd": f.repo,
        "hook_event_name": "SessionStart",
        "source": "startup",
    })
}

/// A version 2 marker with `check:` and a counter file the check appends to,
/// so a test can tell how often it ran.
fn with_check(f: &Fixture, check: &str, timeout: &str) -> std::path::PathBuf {
    std::fs::remove_file(f.repo.join(".claude/agent-workflow.yaml")).unwrap();
    let runs = f.root.join("runs");
    let script = format!("echo run >> '{}'; {check}", runs.display());
    std::fs::write(
        f.repo.join(".foremain.yaml"),
        format!(
            "schema_version: 2\ncheck: {}\ncheck_timeout: {timeout}\n",
            serde_json::to_string(&script).unwrap()
        ),
    )
    .unwrap();
    hook_fixture::git(&f.repo, &["add", ".foremain.yaml"]);
    hook_fixture::git(
        &f.repo,
        &[
            "-c",
            "user.email=t@example.com",
            "-c",
            "user.name=t",
            "commit",
            "-q",
            "-m",
            "marker",
        ],
    );
    runs
}

fn runs(path: &Path) -> usize {
    std::fs::read_to_string(path).map_or(0, |t| t.lines().count())
}

fn edit(f: &Fixture, text: &str) {
    std::fs::write(f.repo.join("work.txt"), text).unwrap();
}

/// (exit, decision block reason, systemMessage) of one `Stop` hook run.
fn stop(f: &Fixture, continuing: bool, env: &Env) -> (Option<i32>, Option<String>, Option<String>) {
    let o = f.hook("turn.end", &f.repo, &stop_input(f, continuing), env);
    let v: Value = serde_json::from_slice(&o.stdout).unwrap_or(Value::Null);
    let reason = (v["decision"] == "block").then(|| v["reason"].as_str().unwrap().to_owned());
    let msg = v["systemMessage"].as_str().map(str::to_owned);
    (o.status.code(), reason, msg)
}

const RED: &str = "seq 1 100; echo boom >&2; exit 3";

#[test]
fn a_red_check_sends_the_agent_back_with_the_last_60_lines() {
    for h in HARNESSES {
        let f = Fixture::for_harness(h);
        let counter = with_check(&f, RED, "60s");
        edit(&f, "a");
        let (code, reason, _) = stop(&f, false, &Env::default());
        assert_eq!(code, Some(0), "{h}");
        let reason = reason.unwrap_or_else(|| panic!("{h}: no send-back"));
        assert!(reason.contains("exit 3"), "{h}: {reason}");
        assert!(reason.contains("try 1 of 3"), "{h}: {reason}");
        assert!(
            reason.contains("why:") && reason.contains("fix:"),
            "{h}: {reason}"
        );
        assert!(
            reason.ends_with("\n100\nboom"),
            "{h}: stderr in order: {reason}"
        );
        assert!(
            reason.contains("\n42\n") && !reason.contains("\n41\n"),
            "{h}: last 60 lines: {reason}"
        );
        assert_eq!(runs(&counter), 1, "{h}");
    }
}

#[test]
fn three_failures_in_one_turn_chain_let_the_turn_end() {
    for h in HARNESSES {
        let f = Fixture::for_harness(h);
        with_check(&f, RED, "60s");
        edit(&f, "a");
        let e = Env::default();
        assert!(stop(&f, false, &e).1.unwrap().contains("try 1 of 3"), "{h}");
        assert!(stop(&f, true, &e).1.unwrap().contains("try 2 of 3"), "{h}");
        let (code, reason, msg) = stop(&f, true, &e);
        assert_eq!(code, Some(0), "{h}");
        assert!(reason.is_none(), "{h}: released, not sent back");
        let msg = msg.unwrap_or_else(|| panic!("{h}: no message to the person"));
        assert!(
            msg.contains("still red") && msg.contains("after 3 tries"),
            "{h}: {msg}"
        );
        // A new prompt starts a new chain.
        assert!(stop(&f, false, &e).1.unwrap().contains("try 1 of 3"), "{h}");
    }
}

#[test]
fn a_pass_is_not_rerun_until_the_tree_changes() {
    for h in HARNESSES {
        let f = Fixture::for_harness(h);
        let counter = with_check(&f, "true", "60s");
        edit(&f, "a");
        let e = Env::default();
        assert_eq!(stop(&f, false, &e), (Some(0), None, None), "{h}");
        assert_eq!(stop(&f, false, &e), (Some(0), None, None), "{h}");
        assert_eq!(runs(&counter), 1, "{h}: unchanged tree, no second run");
        edit(&f, "b");
        stop(&f, false, &e);
        assert_eq!(runs(&counter), 2, "{h}: changed tree runs again");
        hook_fixture::git(&f.repo, &["add", "work.txt"]);
        hook_fixture::git(
            &f.repo,
            &[
                "-c",
                "user.email=t@example.com",
                "-c",
                "user.name=t",
                "commit",
                "-q",
                "-m",
                "w",
            ],
        );
        stop(&f, false, &e);
        assert_eq!(runs(&counter), 3, "{h}: a commit changes the tree");
    }
}

#[test]
fn a_session_that_changed_nothing_is_not_checked() {
    for h in HARNESSES {
        let f = Fixture::for_harness(h);
        let counter = with_check(&f, RED, "60s");
        let e = Env::default();
        let o = f.hook("session.start", &f.repo, &start_input(&f), &e);
        assert_eq!(o.status.code(), Some(0), "{h}");
        assert_eq!(stop(&f, false, &e), (Some(0), None, None), "{h}");
        assert_eq!(runs(&counter), 0, "{h}");
        edit(&f, "a");
        assert!(stop(&f, false, &e).1.is_some(), "{h}: a change is checked");
    }
}

#[test]
fn off_by_knob_and_without_check() {
    for h in HARNESSES {
        let f = Fixture::for_harness(h);
        edit(&f, "a");
        assert_eq!(
            stop(&f, false, &Env::default()),
            (Some(0), None, None),
            "{h}: no check:"
        );
        let counter = with_check(&f, RED, "60s");
        let off = Env::default().var("FOREMAIN_STOP_CHECK", "off");
        assert_eq!(stop(&f, false, &off), (Some(0), None, None), "{h}");
        assert_eq!(runs(&counter), 0, "{h}");
    }
}

#[test]
fn check_timeout_is_red_and_the_hook_budget_does_not_cut_the_check() {
    for h in HARNESSES {
        let f = Fixture::for_harness(h);
        with_check(&f, "sleep 5", "1s");
        edit(&f, "a");
        let reason = stop(&f, false, &Env::default()).1.unwrap();
        assert!(reason.contains("timed out after 1s"), "{h}: {reason}");

        let f = Fixture::for_harness(h);
        let counter = with_check(&f, "sleep 2", "60s");
        edit(&f, "a");
        let tight = Env::default().var("FOREMAIN_HOOK_BUDGET_MS", "500");
        assert_eq!(
            stop(&f, false, &tight),
            (Some(0), None, None),
            "{h}: passes past the budget"
        );
        assert_eq!(runs(&counter), 1, "{h}");
    }
}
