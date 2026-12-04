//! `foremain sessions ledger` and the dispatcher's `continuity.record` step
//! end to end in a hermetic home (design 36.2).

use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

fn fm(home: &Path, args: &[&str], stdin: Option<&str>, envs: &[(&str, &str)]) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_foremain"));
    c.args(args)
        .env_clear()
        .env("HOME", home)
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("XDG_STATE_HOME", home.join("state"))
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .current_dir(home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in envs {
        c.env(k, v);
    }
    let mut child = c.spawn().unwrap();
    if let Some(s) = stdin {
        child.stdin.take().unwrap().write_all(s.as_bytes()).unwrap();
    }
    drop(child.stdin.take());
    child.wait_with_output().unwrap()
}

fn out(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

fn list_json(home: &Path) -> Vec<serde_json::Value> {
    let o = fm(home, &["sessions", "ledger", "list", "--json"], None, &[]);
    assert!(o.status.success(), "{}", out(&o));
    serde_json::from_slice::<serde_json::Value>(&o.stdout)
        .unwrap()
        .as_array()
        .unwrap()
        .clone()
}

#[test]
fn launchers_record_hooks_keep_and_a_person_ending_closes() {
    let t = tempfile::tempdir().unwrap();
    let home = t.path().canonicalize().unwrap();
    let work = home.join("work");
    fs::create_dir_all(&work).unwrap();
    let w = work.display().to_string();

    let o = fm(
        &home,
        &[
            "sessions",
            "ledger",
            "record",
            "--session",
            "coord-1",
            "--cwd",
            &w,
            "--role",
            "coordinator",
            "--brief",
            "~/inbox/coord.md",
            "--next",
            "post the plan",
            "--loop",
            "20m: /check",
        ],
        None,
        &[("CLAUDE_CONFIG_DIR", "/h/.claude-acct-a")],
    );
    assert!(o.status.success(), "{}", out(&o));
    assert!(out(&o).starts_with("recorded coord-1"), "{}", out(&o));

    // A second record from another folder changes only what it names.
    let o = fm(
        &home,
        &[
            "sessions",
            "ledger",
            "record",
            "--session",
            "coord-1",
            "--doing",
            "planning",
        ],
        None,
        &[],
    );
    assert!(o.status.success(), "{}", out(&o));

    // The dispatcher's step records a session at its start.
    let start =
        format!(r#"{{"hook_event_name":"SessionStart","session_id":"hook-1","cwd":"{w}"}}"#);
    let o = fm(
        &home,
        &["hook", "--harness", "claude-code", "session.start"],
        Some(&start),
        &[],
    );
    assert!(o.status.success(), "{}", out(&o));

    let rows = list_json(&home);
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert_eq!(rows[0]["session_id"], "coord-1");
    assert_eq!(rows[0]["account"], "a");
    assert_eq!(rows[0]["cwd"], w.as_str());
    assert_eq!(rows[0]["next_step"], "post the plan");
    assert_eq!(rows[0]["doing"], "planning");
    assert_eq!(rows[0]["loop_cadence"], "20m: /check");
    assert_eq!(rows[1]["session_id"], "hook-1");
    assert_eq!(rows[1]["role"], "worker");

    // A restart's end keeps the entry; a person ending the session closes it.
    let other = r#"{"hook_event_name":"SessionEnd","session_id":"hook-1","reason":"other"}"#;
    fm(
        &home,
        &["hook", "--harness", "claude-code", "session.end"],
        Some(other),
        &[],
    );
    assert_eq!(list_json(&home).len(), 2);
    let exit =
        r#"{"hook_event_name":"SessionEnd","session_id":"hook-1","reason":"prompt_input_exit"}"#;
    fm(
        &home,
        &["hook", "--harness", "claude-code", "session.end"],
        Some(exit),
        &[],
    );
    assert_eq!(list_json(&home).len(), 1);

    let o = fm(
        &home,
        &["sessions", "ledger", "close", "coord-1"],
        None,
        &[],
    );
    assert!(out(&o).starts_with("closed coord-1"), "{}", out(&o));
    assert_eq!(list_json(&home).len(), 0);
    let o = fm(
        &home,
        &["sessions", "ledger", "list", "--closed"],
        None,
        &[],
    );
    assert!(out(&o).contains("2 entries"), "{}", out(&o));
}
