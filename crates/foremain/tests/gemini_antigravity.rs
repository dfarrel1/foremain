//! Integration tests for the Gemini CLI and Antigravity (`agy`) adapters:
//! adapter install/status/uninstall (project and `--user`), foreign entry
//! preservation, bus delivery, and session registry presence.

use crate::hook_fixture;

use std::io::Write;
use std::path::Path;
use std::process::{Command, Output};

use hook_fixture::{BIN, Env, Fixture};
use serde_json::{Value, json};

fn run_foremain(f: &Fixture, cwd: &Path, args: &[&str]) -> Output {
    Command::new(BIN)
        .args(args)
        .current_dir(cwd)
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", &f.home)
        .env("XDG_STATE_HOME", &f.state)
        .env("XDG_CONFIG_HOME", f.root.join("config"))
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("run foremain")
}

#[test]
fn gemini_project_install_status_uninstall_round_trip() {
    let f = Fixture::for_harness("gemini");
    std::fs::create_dir_all(f.repo.join(".gemini")).unwrap();
    let foreign = json!({
        "selectedAuthType": "oauth-personal",
        "hooks": {
            "BeforeAgent": [{"hooks": [{"type": "command", "command": "my-tool"}]}]
        }
    });
    std::fs::write(
        f.repo.join(".gemini/settings.json"),
        serde_json::to_string_pretty(&foreign).unwrap(),
    )
    .unwrap();
    std::fs::write(f.repo.join("GEMINI.md"), "# Mine\n\nKeep this.\n").unwrap();

    // Dry run changes nothing.
    let dry = run_foremain(&f, &f.repo, &["adapter", "install", "gemini"]);
    assert!(dry.status.success());
    let st = run_foremain(&f, &f.repo, &["adapter", "status", "gemini"]);
    assert!(!st.status.success());

    // Apply writes hooks + managed GEMINI.md block.
    let inst = run_foremain(&f, &f.repo, &["adapter", "install", "gemini", "--apply"]);
    assert!(
        inst.status.success(),
        "{}",
        String::from_utf8_lossy(&inst.stderr)
    );
    let st = run_foremain(&f, &f.repo, &["adapter", "status", "gemini"]);
    assert!(
        st.status.success(),
        "{}",
        String::from_utf8_lossy(&st.stdout)
    );

    // Uninstall restores foreign settings and GEMINI.md cleanly.
    let uninst = run_foremain(&f, &f.repo, &["adapter", "uninstall", "gemini", "--apply"]);
    assert!(
        uninst.status.success(),
        "{}",
        String::from_utf8_lossy(&uninst.stderr)
    );
    let after: Value = serde_json::from_str(
        &std::fs::read_to_string(f.repo.join(".gemini/settings.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(after, foreign);
    assert_eq!(
        std::fs::read_to_string(f.repo.join("GEMINI.md")).unwrap(),
        "# Mine\n\nKeep this.\n"
    );
}

#[test]
fn antigravity_user_install_wires_hooks_and_mcp_over_empty_file() {
    let f = Fixture::for_harness("antigravity");
    let cfg = f.home.join(".gemini/config");
    std::fs::create_dir_all(&cfg).unwrap();
    // Simulate Antigravity's fresh 0-byte mcp_config.json.
    std::fs::write(cfg.join("mcp_config.json"), "").unwrap();
    std::fs::write(
        cfg.join("hooks.json"),
        r#"{"user-hook":{"Stop":[{"type":"command","command":"echo ok"}]}}"#,
    )
    .unwrap();

    let inst = run_foremain(
        &f,
        &f.repo,
        &["adapter", "install", "antigravity", "--user", "--apply"],
    );
    assert!(
        inst.status.success(),
        "{}",
        String::from_utf8_lossy(&inst.stderr)
    );

    let st = run_foremain(&f, &f.repo, &["adapter", "status", "antigravity", "--user"]);
    assert!(
        st.status.success(),
        "{}",
        String::from_utf8_lossy(&st.stdout)
    );

    let hooks: Value =
        serde_json::from_str(&std::fs::read_to_string(cfg.join("hooks.json")).unwrap()).unwrap();
    assert!(hooks.get("user-hook").is_some());
    assert!(hooks.get("foremain").is_some());

    let mcp: Value =
        serde_json::from_str(&std::fs::read_to_string(cfg.join("mcp_config.json")).unwrap())
            .unwrap();
    assert_eq!(mcp["mcpServers"]["foremain-bus"]["command"], "foremain");

    let uninst = run_foremain(
        &f,
        &f.repo,
        &["adapter", "uninstall", "antigravity", "--user", "--apply"],
    );
    assert!(uninst.status.success());
    let hooks_after: Value =
        serde_json::from_str(&std::fs::read_to_string(cfg.join("hooks.json")).unwrap()).unwrap();
    assert!(hooks_after.get("user-hook").is_some());
    assert!(hooks_after.get("foremain").is_none());
}

#[test]
fn antigravity_disabled_entry_is_reported_and_kept_unless_forced() {
    let f = Fixture::for_harness("antigravity");
    let cfg = f.home.join(".gemini/config");
    std::fs::create_dir_all(&cfg).unwrap();
    std::fs::write(cfg.join("mcp_config.json"), "{}").unwrap();
    // A person turned foremAIn's entry off by hand (and an older matcher).
    let mut doc = foremain_adapters::antigravity::hooks_json();
    doc["foremain"]["enabled"] = json!(false);
    doc["foremain"]["PreToolUse"][0]["matcher"] = json!("run_command");
    std::fs::write(cfg.join("hooks.json"), doc.to_string()).unwrap();
    let read = || -> Value {
        serde_json::from_str(&std::fs::read_to_string(cfg.join("hooks.json")).unwrap()).unwrap()
    };

    // Status says it is off and fails.
    let st = run_foremain(&f, &f.repo, &["adapter", "status", "antigravity", "--user"]);
    let out = String::from_utf8_lossy(&st.stdout);
    assert!(!st.status.success(), "{out}");
    assert!(out.contains("turned off (\"enabled\": false)"), "{out}");

    // Install refreshes the entries, keeps it off, and warns.
    let inst = run_foremain(
        &f,
        &f.repo,
        &["adapter", "install", "antigravity", "--user", "--apply"],
    );
    let out = String::from_utf8_lossy(&inst.stdout);
    assert!(inst.status.success(), "{out}");
    assert!(
        out.contains("warning: foremAIn's hooks in this file are turned off"),
        "{out}"
    );
    assert!(out.contains("--force-enable"), "{out}");
    let after = read();
    assert_eq!(after["foremain"]["enabled"], json!(false));
    assert_eq!(
        after["foremain"]["PreToolUse"][0]["matcher"],
        json!(foremain_adapters::antigravity::PRE_TOOL_MATCHER)
    );

    // --force-enable turns it back on; status passes.
    let inst = run_foremain(
        &f,
        &f.repo,
        &[
            "adapter",
            "install",
            "antigravity",
            "--user",
            "--force-enable",
            "--apply",
        ],
    );
    assert!(inst.status.success());
    assert!(read()["foremain"].get("enabled").is_none());
    let st = run_foremain(&f, &f.repo, &["adapter", "status", "antigravity", "--user"]);
    assert!(
        st.status.success(),
        "{}",
        String::from_utf8_lossy(&st.stdout)
    );
}

#[test]
fn antigravity_session_start_delivers_bus_and_registers_session() {
    let f = Fixture::for_harness("antigravity");
    f.set_marker(&format!("{}bus: demo\n", hook_fixture::V1_MARKER));
    std::fs::write(f.repo.join(".agent-bus.yaml"), "bus: demo\n").unwrap();

    let post = run_foremain(&f, &f.repo, &["bus", "post", "warn", "heads up from peer"]);
    assert!(
        post.status.success(),
        "{}",
        String::from_utf8_lossy(&post.stderr)
    );

    let payload = json!({
        "conversationId": "agy-conv-42",
        "cwd": f.repo,
        "hookEventName": "SessionStart",
    });
    let o = f.hook("session.start", &f.repo, &payload, &Env::default());
    assert_eq!(o.status.code(), Some(0));
    let out: Value = serde_json::from_slice(&o.stdout).unwrap();
    let msg = out["injectSteps"][0]["systemMessage"]["systemMessage"]
        .as_str()
        .expect("injected systemMessage");
    assert!(
        msg.contains("agent-bus: this session is on bus \"demo\""),
        "{msg}"
    );
    assert!(msg.contains("heads up from peer"), "{msg}");

    // Session heartbeat written to the shared registry.
    assert!(
        f.state
            .join("foremain/sessions/antigravity-agy-conv-42.json")
            .is_file()
    );
}

#[test]
fn universal_lens_streams_and_redacts_across_antigravity_gemini_and_claude() {
    let f = Fixture::for_harness("antigravity");
    let e = Env::default();

    // 1. Antigravity session: start + allowed command + denied destructive git + secret redaction.
    let _ = f.hook(
        "session.start",
        &f.repo,
        &json!({"conversationId": "agy-live-1", "cwd": f.repo}),
        &e,
    );
    let _ = f.hook(
        "tool.before",
        &f.repo,
        &json!({
            "conversationId": "agy-live-1",
            "cwd": f.repo,
            "toolCall": {
                "name": "run_command",
                "args": {"CommandLine": "export TOKEN=sk-ant-secretvalue12345 && git status"}
            }
        }),
        &e,
    );
    let _ = f.hook(
        "tool.before",
        &f.repo,
        &json!({
            "conversationId": "agy-live-1",
            "cwd": f.repo,
            "toolCall": {
                "name": "run_command",
                "args": {"CommandLine": "git reset --hard HEAD"}
            }
        }),
        &e,
    );

    // 2. Gemini CLI session + Claude Code session writing to the exact same state dir.
    let run_raw_hook = |harness: &str, event: &str, payload: Value| {
        let mut child = Command::new(BIN)
            .args(["hook", "--harness", harness, event])
            .current_dir(&f.repo)
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("HOME", &f.home)
            .env("XDG_STATE_HOME", &f.state)
            .env("XDG_CONFIG_HOME", f.root.join("config"))
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(payload.to_string().as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    };

    let _ = run_raw_hook(
        "gemini",
        "tool.before",
        json!({
            "session_id": "gem-live-2",
            "cwd": f.repo,
            "tool_name": "run_shell_command",
            "tool_input": {"command": "git status"}
        }),
    );
    let _ = run_raw_hook(
        "claude-code",
        "tool.before",
        json!({
            "session_id": "cc-live-3",
            "cwd": f.repo,
            "tool_name": "Bash",
            "tool_input": {"command": "git status"}
        }),
    );

    // 3. `foremain lens --once` shows all three harnesses, marks DENY, and redacts the secret.
    let once = run_foremain(&f, &f.repo, &["lens", "--once"]);
    assert!(
        once.status.success(),
        "{}",
        String::from_utf8_lossy(&once.stderr)
    );
    let text = String::from_utf8_lossy(&once.stdout);
    assert!(text.contains("antigravity/agy-live"), "{text}");
    assert!(text.contains("gemini/gem-live"), "{text}");
    assert!(text.contains("claude-code/cc-live-"), "{text}");
    assert!(text.contains("[DENY ]"), "{text}");
    assert!(text.contains("TOKEN=[withheld]"), "{text}");
    assert!(!text.contains("sk-ant-secretvalue12345"), "{text}");

    // 4. `foremain lens --json --harness antigravity` filters cleanly.
    let j = run_foremain(&f, &f.repo, &["lens", "--json", "--harness", "antigravity"]);
    assert!(j.status.success());
    let snap: Value = serde_json::from_slice(&j.stdout).unwrap();
    let events = snap["events"].as_array().unwrap();
    assert!(events.len() >= 3);
    assert!(events.iter().all(|ev| ev["harness"] == "antigravity"));
}
