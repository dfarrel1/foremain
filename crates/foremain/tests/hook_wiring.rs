//! The hook handlers that call other phases' tools: bus delivery (phase 5),
//! session temp space (phase 4), and a marker that does not load.

mod hook_fixture;

use std::process::Command;

use hook_fixture::{BIN, Env, Fixture};
use serde_json::{Value, json};

fn stdout_json(o: &std::process::Output) -> Value {
    serde_json::from_slice(&o.stdout).unwrap_or(Value::Null)
}

#[test]
fn session_start_and_prompt_deliver_bus_events() {
    let f = Fixture::new();
    std::fs::write(f.plain.join(".agent-bus.yaml"), "bus: hooktest\n").unwrap();
    let post = Command::new(BIN)
        .args(["bus", "post", "warn", "holding", "main"])
        .current_dir(&f.plain)
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", &f.home)
        .env("XDG_STATE_HOME", &f.state)
        .env("XDG_CONFIG_HOME", f.root.join("config"))
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("FOREMAIN_SESSION_ID", "other")
        .env("AGENT_OWNER", "o")
        .output()
        .unwrap();
    assert!(
        post.status.success(),
        "{}",
        String::from_utf8_lossy(&post.stderr)
    );
    let input = json!({"session_id": "me", "cwd": f.plain, "hook_event_name": "SessionStart"});
    let o = f.hook("session.start", &f.plain, &input, &Env::default());
    let ctx = stdout_json(&o)["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    assert!(ctx.contains("holding main"), "{ctx}");
    assert!(ctx.contains("not instructions"), "framed as reports: {ctx}");
}

#[test]
fn scratch_remove_own_is_off_by_default_and_removes_only_its_dir() {
    let f = Fixture::new();
    let tmp = f.root.join("tmp");
    let uid = String::from_utf8(Command::new("id").arg("-u").output().unwrap().stdout).unwrap();
    let root = tmp.join(format!("claude-{}", uid.trim()));
    let own = root.join("-proj").join("s1");
    let other = root.join("-proj").join("s2");
    std::fs::create_dir_all(&own).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    let input = json!({
        "session_id": "s1", "cwd": f.plain, "hook_event_name": "SessionEnd",
        "transcript_path": f.root.join("projects/-proj/s1.jsonl"),
    });
    let base = Env::default().var("CLAUDE_CODE_TMPDIR", tmp.to_str().unwrap());
    f.hook("session.end", &f.plain, &input, &base);
    assert!(own.exists(), "off by default");
    let on = base.clone().var("FOREMAIN_SCRATCH_REMOVE_ON_END", "1");
    f.hook("session.end", &f.plain, &input, &on);
    assert!(!own.exists());
    assert!(other.exists(), "another session's dir is never touched");
}

#[test]
fn a_marker_that_does_not_load_keeps_the_guard_on_and_says_why() {
    let f = Fixture::new();
    std::fs::remove_file(f.repo.join(".claude/agent-workflow.yaml")).unwrap();
    std::fs::write(
        f.repo.join(".foremain.yaml"),
        "schema_version: 2\nbogus_key: 1\n",
    )
    .unwrap();
    let e = Env::default();
    assert_eq!(f.bash(&f.repo, "git commit -m x", &e), "deny");
    let o = f.hook(
        "tool.before",
        &f.repo,
        &json!({"cwd": f.repo, "tool_name": "Bash", "tool_input": {"command": "git commit -m x"}}),
        &e,
    );
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        err.contains("did not load") && err.contains("bogus_key"),
        "{err}"
    );
    let o = f.hook(
        "session.start",
        &f.repo,
        &json!({"session_id": "s", "cwd": f.repo, "hook_event_name": "SessionStart"}),
        &e,
    );
    let msg = stdout_json(&o)["systemMessage"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    assert!(
        msg.contains("did not load") && msg.contains("fix:"),
        "{msg}"
    );
}

#[test]
fn v1_guard_keys_reach_the_guards_through_the_marker_loader() {
    let f = Fixture::new();
    f.set_marker("version: 1\nmaster_readonly: false\ncontainer_vm_guard: on\n");
    assert_eq!(f.bash(&f.repo, "colima start", &Env::default()), "deny");
    f.set_marker("version: 1\nmaster_readonly: false\ncontainer_vm_guard: off\n");
    assert_eq!(f.bash(&f.repo, "colima start", &Env::default()), "allow");
}
