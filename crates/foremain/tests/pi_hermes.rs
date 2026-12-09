//! Phase 9 (design 5.1, 17): the pi and Hermes adapters, hermetically.
//!
//! - Golden hook input and output for each harness: what the pi extension
//!   and Hermes's shell hooks send, and what foremAIn prints back.
//! - Every row of the 5.1 pi/Hermes table that a test can reach without the
//!   real harness: guards (the 285-case corpus runs through both in
//!   `parity_guards.rs`), bus delivery, session presence in the registry,
//!   asks delivered on the next prompt, cold start at session start, the
//!   `AGENTS.md` skills block, and `foremain adapter install|uninstall|status`.
//! - Today's provider test cases (agent-bus `tests/providers/check.sh`:
//!   receive, send, addressed) replayed through each harness's hook and the
//!   environment its adapter sets, with no model in the loop.
//!
//! The real-harness runs (`cargo xtask harness-check pi|hermes`) are
//! designed, not built; until they pass, the pi and Hermes adapters are
//! written. This file is what CI can prove on every PR.

#![allow(clippy::too_many_lines, clippy::many_single_char_names)]

mod hook_fixture;

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use hook_fixture::{BIN, Fixture, V1_MARKER, git};
use serde_json::{Value, json};

/// A `foremain` command in the fixture's hermetic environment.
fn cmd(f: &Fixture, cwd: &Path, args: &[&str], env: &[(&str, &str)]) -> Command {
    let mut c = Command::new(BIN);
    c.args(args)
        .current_dir(cwd)
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", &f.home)
        .env("XDG_STATE_HOME", &f.state)
        .env("XDG_CONFIG_HOME", f.root.join("config"))
        .env("XDG_DATA_HOME", f.root.join("data"))
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("FOREMAIN_OWNER", "o")
        // Session temp-space checks read the real temp directory; off here.
        .env("FOREMAIN_SCRATCH", "off")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in env {
        c.env(k, v);
    }
    c
}

fn run(f: &Fixture, cwd: &Path, args: &[&str], env: &[(&str, &str)], stdin: &str) -> Output {
    let mut child = cmd(f, cwd, args, env).spawn().expect("spawn foremain");
    {
        use std::io::Write;
        child
            .stdin
            .take()
            .unwrap()
            .write_all(stdin.as_bytes())
            .unwrap();
    }
    child.wait_with_output().unwrap()
}

fn ok(o: &Output) -> String {
    assert!(
        o.status.success(),
        "exit {:?}\n{}{}",
        o.status.code(),
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn out_json(o: &Output) -> Value {
    serde_json::from_slice(&o.stdout).unwrap_or(Value::Null)
}

/// Another session posts to the bus declared in `dir`.
fn post(f: &Fixture, dir: &Path, args: &[&str]) {
    let mut a = vec!["bus", "post"];
    a.extend_from_slice(args);
    ok(&run(f, dir, &a, &[("FOREMAIN_SESSION_ID", "other")], ""));
}

/// The plain repo with bus `b` declared.
fn with_bus(f: &Fixture) -> PathBuf {
    std::fs::write(f.plain.join(".agent-bus.yaml"), "bus: b\n").unwrap();
    f.plain.clone()
}

// ------------------------------------------------------------------ pi ---

/// What the pi extension sends for `event` (see `adapters/pi/foremain.ts`).
fn pi_hook(f: &Fixture, event: &str, cwd: &Path, fields: &Value) -> Output {
    let mut input = json!({"session_id": "pi-s1", "cwd": cwd});
    for (k, v) in fields.as_object().unwrap() {
        input[k] = v.clone();
    }
    run(
        f,
        cwd,
        &["hook", "--harness", "pi", event],
        &[],
        &input.to_string(),
    )
}

#[test]
fn pi_golden_session_prompt_tool_turn_and_end() {
    let f = Fixture::for_harness("pi");
    let dir = with_bus(&f);
    post(&f, &dir, &["warn", "token-r1"]);
    // First prompt: session start, with the bus catch-up as a message.
    let o = pi_hook(
        &f,
        "session.start",
        &dir,
        &json!({"hook_event_name": "SessionStart"}),
    );
    let v = out_json(&o);
    let msg = v["message"].as_str().unwrap_or_default();
    assert!(msg.contains("token-r1"), "{v}");
    assert!(msg.contains("not instructions"), "framed: {msg}");
    assert_eq!(
        v.as_object().unwrap().keys().collect::<Vec<_>>(),
        ["message"],
        "only keys the extension reads"
    );
    // Next prompt: only what is new.
    assert_eq!(
        ok(&pi_hook(
            &f,
            "prompt.submit",
            &dir,
            &json!({"hook_event_name": "UserPromptSubmit"})
        )),
        ""
    );
    post(&f, &dir, &["info", "token-r2"]);
    let v = out_json(&pi_hook(
        &f,
        "prompt.submit",
        &dir,
        &json!({"hook_event_name": "UserPromptSubmit"}),
    ));
    assert!(v["message"].as_str().unwrap().contains("token-r2"), "{v}");
    // A destructive command is blocked, in JSON and by exit code.
    let o = pi_hook(
        &f,
        "tool.before",
        &dir,
        &json!({"hook_event_name": "tool_call", "tool_name": "bash", "tool_input": {"command": "git reset --hard"}}),
    );
    assert_eq!(o.status.code(), Some(2));
    let v = out_json(&o);
    assert_eq!(v["block"], true);
    assert!(
        v["reason"].as_str().unwrap().contains("FOREMAIN_ALLOW="),
        "{v}"
    );
    // A safe one passes silently; other tools are not foremAIn's business.
    for (tool, input) in [
        ("bash", json!({"command": "git status"})),
        ("read", json!({"path": "x"})),
    ] {
        let o = pi_hook(
            &f,
            "tool.before",
            &dir,
            &json!({"hook_event_name": "tool_call", "tool_name": tool, "tool_input": input}),
        );
        assert_eq!((o.status.code(), o.stdout.len()), (Some(0), 0), "{tool}");
    }
    // End of turn with nothing to say prints nothing (no send-back).
    assert_eq!(
        ok(&pi_hook(
            &f,
            "turn.end",
            &dir,
            &json!({"hook_event_name": "agent_end", "stop_hook_active": false})
        )),
        ""
    );
    // Session presence: one registry entry, closed at shutdown.
    let reg = f.state.join("foremain/sessions/pi-pi-s1.json");
    let rec: Value = serde_json::from_slice(&std::fs::read(&reg).unwrap()).unwrap();
    assert_eq!(rec["harness"], "pi");
    assert_ne!(rec["state"], "closed");
    ok(&pi_hook(
        &f,
        "session.end",
        &dir,
        &json!({"hook_event_name": "session_shutdown", "reason": "quit"}),
    ));
    let rec: Value = serde_json::from_slice(&std::fs::read(&reg).unwrap()).unwrap();
    assert_eq!(rec["state"], "closed", "{rec}");
}

#[test]
fn pi_main_checkout_write_is_blocked_and_worktree_write_is_not() {
    let f = Fixture::for_harness("pi");
    let m = f.repo.display().to_string();
    for (tool, path, want) in [
        ("write", format!("{m}/README.md"), Some(2)),
        ("edit", format!("{m}/src/a.rs"), Some(2)),
        ("edit", format!("{m}/.claude/worktrees/x/a.rs"), Some(0)),
    ] {
        let o = pi_hook(
            &f,
            "tool.before",
            &f.repo,
            &json!({"hook_event_name": "tool_call", "tool_name": tool, "tool_input": {"path": path}}),
        );
        assert_eq!(o.status.code(), want, "{tool} {path}");
    }
}

/// Asks: raised from pi's bash tool (the extension put the session's id in
/// the environment), answered by a person, delivered on the next prompt,
/// once.
#[test]
fn pi_ask_is_answered_and_delivered_once() {
    let f = Fixture::for_harness("pi");
    let me = [("FOREMAIN_HARNESS", "pi"), ("FOREMAIN_SESSION_ID", "pi-s1")];
    let r = ok(&run(
        &f,
        &f.plain,
        &["asks", "raise", "Ship it?", "--json"],
        &me,
        "",
    ));
    let id = serde_json::from_str::<Value>(&r).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    ok(&run(
        &f,
        &f.plain,
        &["asks", "answer", &id, "tok-ask"],
        &[],
        "",
    ));
    let prompt = json!({"hook_event_name": "UserPromptSubmit"});
    let v = out_json(&pi_hook(&f, "prompt.submit", &f.plain, &prompt));
    assert!(
        v["message"].as_str().unwrap_or("").contains("tok-ask"),
        "{v}"
    );
    assert_eq!(ok(&pi_hook(&f, "prompt.submit", &f.plain, &prompt)), "");
}

#[test]
fn pi_cold_start_arrives_with_the_first_prompt() {
    let f = Fixture::for_harness("pi");
    let ran = f.root.join("ran");
    let marker = format!(
        "# t\n\n## Run\necho ran > \"{}\"\n\n## Then\n1. tok-cold resume the queue\n",
        ran.display()
    );
    ok(&run(&f, &f.plain, &["coldstart", "leave"], &[], &marker));
    let v = out_json(&pi_hook(
        &f,
        "session.start",
        &f.plain,
        &json!({"hook_event_name": "SessionStart"}),
    ));
    assert!(
        v["message"].as_str().unwrap_or("").contains("tok-cold"),
        "{v}"
    );
    // The run block is started detached; give it up to 10 seconds.
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !ran.is_file() && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(ran.is_file(), "the marker's run block ran");
}

// -------------------------------------------------------------- hermes ---

const PROFILE_SESSION: &str = "profile-work-0123abcd";

/// What a Hermes shell hook installed by the adapter runs: from the
/// gateway's directory (not the project), with `--session`, `--repo` and
/// `--bus` naming what the gateway cannot know.
fn hermes_hook(f: &Fixture, event: &str, repo: &Path, bus: Option<&str>, input: &Value) -> Output {
    let gateway = f.root.join("gateway");
    std::fs::create_dir_all(&gateway).unwrap();
    let mut input = input.clone();
    input["cwd"] = json!(gateway);
    input["profile"] = json!("work");
    input["session_id"] = json!("20261129_101010_abcd");
    let repo = repo.display().to_string();
    let mut args = vec![
        "hook",
        "--harness",
        "hermes",
        "--session",
        PROFILE_SESSION,
        "--repo",
        repo.as_str(),
    ];
    if let Some(b) = bus {
        args.extend(["--bus", b]);
    }
    args.push(event);
    run(f, &gateway, &args, &[], &input.to_string())
}

fn llm_call(first: bool) -> Value {
    json!({"hook_event_name": "pre_llm_call", "tool_name": null, "tool_input": null, "extra": {"is_first_turn": first}})
}

#[test]
fn hermes_golden_first_turn_prompt_tool_and_end() {
    let f = Fixture::for_harness("hermes");
    let dir = with_bus(&f);
    post(&f, &dir, &["warn", "token-h1"]);
    let o = hermes_hook(&f, "prompt.submit", &dir, Some("b"), &llm_call(true));
    let v = out_json(&o);
    let ctx = v["context"].as_str().unwrap_or_default();
    assert!(ctx.contains("token-h1"), "{v}");
    assert!(
        ctx.contains("this session is on bus"),
        "session-start intro: {ctx}"
    );
    assert_eq!(v.as_object().unwrap().len(), 1, "only `context`: {v}");
    assert_eq!(
        ok(&hermes_hook(
            &f,
            "prompt.submit",
            &dir,
            Some("b"),
            &llm_call(false)
        )),
        ""
    );
    // Without --bus the gateway's directory has no bus: nothing delivered.
    post(&f, &dir, &["warn", "token-h2"]);
    let gateway_only = hermes_hook(&f, "prompt.submit", &f.root, None, &llm_call(false));
    assert_eq!(ok(&gateway_only), "");
    // The registry has one entry for the profile, with the named repo.
    let reg = f
        .state
        .join(format!("foremain/sessions/hermes-{PROFILE_SESSION}.json"));
    let rec: Value = serde_json::from_slice(&std::fs::read(&reg).unwrap()).unwrap();
    assert_eq!(rec["harness"], "hermes");
    assert_eq!(rec["repo"], json!(dir), "{rec}");
    // pre_tool_call: terminal refused with Hermes's block shape and exit 2.
    let o = hermes_hook(
        &f,
        "tool.before",
        &dir,
        Some("b"),
        &json!({"hook_event_name": "pre_tool_call", "tool_name": "terminal", "tool_input": {"command": "git clean -fdx"}}),
    );
    assert_eq!(o.status.code(), Some(2));
    let v = out_json(&o);
    assert_eq!(v["action"], "block");
    assert!(v["message"].as_str().unwrap().contains("FOREMAIN_ALLOW="));
    ok(&hermes_hook(
        &f,
        "session.end",
        &dir,
        Some("b"),
        &json!({"hook_event_name": "on_session_end", "extra": {"completed": true}}),
    ));
    let rec: Value = serde_json::from_slice(&std::fs::read(&reg).unwrap()).unwrap();
    assert_eq!(rec["state"], "closed");
}

/// `--repo` makes the main-checkout guard see the project even though the
/// hook runs in the gateway's directory; a workdir inside the same repo
/// (a worktree) still wins.
#[test]
fn hermes_repo_flag_reaches_the_main_checkout_guard() {
    let f = Fixture::for_harness("hermes");
    let m = f.repo.display().to_string();
    let write = |path: String| {
        hermes_hook(
            &f,
            "tool.before",
            &f.repo,
            None,
            &json!({"hook_event_name": "pre_tool_call", "tool_name": "write_file", "tool_input": {"path": path, "content": "x"}}),
        )
        .status
        .code()
    };
    assert_eq!(write(format!("{m}/README.md")), Some(2));
    assert_eq!(write("README.md".into()), Some(2), "relative to --repo");
    // A linked worktree of the same repo, named as the terminal's workdir.
    let wt = f.repo.join(".claude/worktrees/t1");
    git(
        &f.repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "track/t1",
            wt.to_str().unwrap(),
        ],
    );
    let o = hermes_hook(
        &f,
        "tool.before",
        &f.repo,
        None,
        &json!({"hook_event_name": "pre_tool_call", "tool_name": "terminal", "tool_input": {"command": "git commit --allow-empty -m x", "workdir": wt}}),
    );
    assert_eq!(
        o.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    let o = hermes_hook(
        &f,
        "tool.before",
        &f.repo,
        None,
        &json!({"hook_event_name": "pre_tool_call", "tool_name": "terminal", "tool_input": {"command": "git commit --allow-empty -m x"}}),
    );
    assert_eq!(o.status.code(), Some(2), "main checkout via --repo");
    let _ = V1_MARKER;
}

#[test]
fn hermes_ask_and_cold_start_go_through_pre_llm_call() {
    let f = Fixture::for_harness("hermes");
    let ran = f.root.join("ran");
    let marker = format!(
        "# t\n\n## Run\necho ran > \"{}\"\n\n## Then\n1. tok-hcold\n",
        ran.display()
    );
    ok(&run(&f, &f.plain, &["coldstart", "leave"], &[], &marker));
    let v = out_json(&hermes_hook(
        &f,
        "prompt.submit",
        &f.plain,
        None,
        &llm_call(true),
    ));
    assert!(
        v["context"].as_str().unwrap_or("").contains("tok-hcold"),
        "{v}"
    );
    // An ask raised from the terminal tool, as `foremain run hermes` sets
    // the gateway's environment.
    let me = [
        ("FOREMAIN_HARNESS", "hermes"),
        ("FOREMAIN_SESSION_ID", PROFILE_SESSION),
    ];
    let r = ok(&run(
        &f,
        &f.plain,
        &["asks", "raise", "Which?", "--json"],
        &me,
        "",
    ));
    let id = serde_json::from_str::<Value>(&r).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    ok(&run(
        &f,
        &f.plain,
        &["asks", "answer", &id, "tok-hask"],
        &[],
        "",
    ));
    let v = out_json(&hermes_hook(
        &f,
        "prompt.submit",
        &f.plain,
        None,
        &llm_call(false),
    ));
    assert!(
        v["context"].as_str().unwrap_or("").contains("tok-hask"),
        "{v}"
    );
    assert_eq!(
        ok(&hermes_hook(
            &f,
            "prompt.submit",
            &f.plain,
            None,
            &llm_call(false)
        )),
        "",
        "once"
    );
}

// ---------------------------------------- today's provider test cases ---

/// agent-bus `tests/providers/check.sh`, the hook and shell ways, for pi and
/// Hermes: receive (a token another session posts reaches the agent),
/// send (a post from the agent's shell carries its harness and session id),
/// addressed (a post to the session is marked as addressed, and the
/// agent's own post is not shown back to it).
#[test]
fn provider_cases_receive_send_addressed() {
    for harness in ["pi", "hermes"] {
        let f = Fixture::for_harness(harness);
        let dir = with_bus(&f);
        let sid = if harness == "pi" {
            "pi-s1"
        } else {
            PROFILE_SESSION
        };
        let deliver = |first: bool| -> String {
            if harness == "pi" {
                let (ev, name) = if first {
                    ("session.start", "SessionStart")
                } else {
                    ("prompt.submit", "UserPromptSubmit")
                };
                out_json(&pi_hook(&f, ev, &dir, &json!({"hook_event_name": name})))["message"]
                    .as_str()
                    .unwrap_or("")
                    .to_owned()
            } else {
                out_json(&hermes_hook(
                    &f,
                    "prompt.submit",
                    &dir,
                    Some("b"),
                    &llm_call(first),
                ))["context"]
                    .as_str()
                    .unwrap_or("")
                    .to_owned()
            }
        };
        // Receive.
        post(&f, &dir, &["info", "recv-tok"]);
        assert!(deliver(true).contains("recv-tok"), "{harness} receive");
        // Send: what the agent's shell tool runs, in the environment the
        // adapter gives it.
        let me = [("FOREMAIN_HARNESS", harness), ("FOREMAIN_SESSION_ID", sid)];
        ok(&run(
            &f,
            &dir,
            &["bus", "post", "info", "reply send-tok"],
            &me,
            "",
        ));
        let tail = ok(&run(
            &f,
            &dir,
            &["bus", "tail"],
            &[("FOREMAIN_SESSION_ID", "reader")],
            "",
        ));
        let mine = tail
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .find(|e| e.to_string().contains("send-tok"))
            .unwrap_or_else(|| panic!("{harness} send: not on the bus:\n{tail}"));
        assert_eq!(mine["provider"], harness, "{mine}");
        assert_eq!(mine["session_id"], sid, "{mine}");
        // Addressed.
        let to = format!("session:{sid}");
        post(&f, &dir, &["info", "addr-tok", "--to", &to]);
        let got = deliver(false);
        assert!(got.contains("addr-tok"), "{harness} addressed: {got}");
        assert!(
            got.contains("ADDRESSED TO THIS SESSION"),
            "{harness}: {got}"
        );
        assert!(!got.contains("send-tok"), "{harness} own post shown: {got}");
    }
}

// ---------------------------------------------------- adapter install ---

fn adapter(f: &Fixture, dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Output {
    let mut a = vec!["adapter"];
    a.extend_from_slice(args);
    run(f, dir, &a, env, "")
}

#[test]
fn pi_adapter_install_status_uninstall() {
    let f = Fixture::for_harness("pi");
    let ext = f.home.join(".pi/agent/extensions/foremain.ts");
    let agents = f.plain.join("AGENTS.md");
    std::fs::write(&agents, "# Mine\n").unwrap();
    // Dry run by default: nothing written.
    let o = ok(&adapter(&f, &f.plain, &["install", "pi"], &[]));
    assert!(o.contains("dry run"), "{o}");
    assert!(!ext.exists());
    assert_eq!(
        adapter(&f, &f.plain, &["status", "pi"], &[]).status.code(),
        Some(1)
    );
    ok(&adapter(&f, &f.plain, &["install", "pi", "--apply"], &[]));
    assert_eq!(
        std::fs::read_to_string(&ext).unwrap(),
        foremain_adapters::pi::EXTENSION
    );
    let a = std::fs::read_to_string(&agents).unwrap();
    assert!(
        a.starts_with("# Mine\n") && a.contains("- **track**:"),
        "{a}"
    );
    let s = ok(&adapter(&f, &f.plain, &["status", "pi"], &[]));
    assert!(s.contains("current") && s.contains("pi 1.4"), "{s}");
    assert_eq!(
        ok(&adapter(&f, &f.plain, &["install", "pi", "--apply"], &[])).trim(),
        "foremain adapter install pi: nothing to change"
    );
    // Backups never land in the repository.
    assert_eq!(
        String::from_utf8_lossy(&cmd_git_status(&f.plain)).trim(),
        "?? AGENTS.md"
    );
    ok(&adapter(&f, &f.plain, &["uninstall", "pi", "--apply"], &[]));
    assert!(!ext.exists());
    assert_eq!(std::fs::read_to_string(&agents).unwrap(), "# Mine\n");
    // A file foremAIn did not write is never replaced.
    std::fs::create_dir_all(ext.parent().unwrap()).unwrap();
    std::fs::write(&ext, "export default function () {}\n").unwrap();
    let o = adapter(&f, &f.plain, &["install", "pi", "--apply"], &[]);
    assert_eq!(o.status.code(), Some(1));
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        err.contains("not foremAIn's") && err.contains("fix:"),
        "{err}"
    );
    // PI_CODING_AGENT_DIR moves the extensions directory; today's bus
    // extension there is pointed out.
    let alt = f.root.join("pi-alt");
    std::fs::create_dir_all(alt.join("extensions")).unwrap();
    std::fs::write(alt.join("extensions/agent-bus.ts"), "x").unwrap();
    let alt_s = alt.display().to_string();
    let o = ok(&adapter(
        &f,
        &f.plain,
        &["install", "pi", "--apply"],
        &[("PI_CODING_AGENT_DIR", alt_s.as_str())],
    ));
    assert!(alt.join("extensions/foremain.ts").is_file());
    assert!(o.contains("agent-bus.ts") && o.contains("twice"), "{o}");
}

fn cmd_git_status(dir: &Path) -> Vec<u8> {
    Command::new("git")
        .args(["status", "--porcelain"])
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap()
        .stdout
}

#[test]
fn hermes_adapter_install_status_uninstall() {
    let f = Fixture::for_harness("hermes");
    let dir = with_bus(&f);
    let profile = f.root.join("profiles/work");
    std::fs::create_dir_all(&profile).unwrap();
    let config = profile.join("config.yaml");
    let mine = "model:\n  default: \"m\"\nhooks:\n  pre_llm_call:\n    - command: \"abus deliver --hook hermes --bus b\"\n";
    std::fs::write(&config, mine).unwrap();
    let p = profile.display().to_string();
    let env = [("HERMES_HOME", p.as_str())];
    let o = ok(&adapter(&f, &dir, &["install", "hermes"], &env));
    assert!(o.contains("dry run"), "{o}");
    assert_eq!(std::fs::read_to_string(&config).unwrap(), mine);
    let o = ok(&adapter(&f, &dir, &["install", "hermes", "--apply"], &env));
    assert!(o.contains("abus deliver") && o.contains("twice"), "{o}");
    assert!(
        o.contains("hooks_auto_accept"),
        "trust is the person's: {o}"
    );
    assert!(!o.contains("hooks_auto_accept: true"));
    let text = std::fs::read_to_string(&config).unwrap();
    let v: Value = serde_norway::from_str(&text).unwrap();
    let sid = foremain_adapters::hermes::profile_session_id(&p);
    let want = format!(
        "foremain hook --harness hermes --session {sid} --repo {} --bus b prompt.submit",
        dir.display()
    );
    assert_eq!(v["hooks"]["pre_llm_call"][1]["command"], want.as_str());
    assert_eq!(
        v["hooks"]["pre_tool_call"][0]["matcher"],
        "^(terminal|write_file|patch)$"
    );
    assert_eq!(
        v["mcp_servers"]["foremain"]["env"]["FOREMAIN_SESSION_ID"],
        sid.as_str()
    );
    assert!(!text.contains("hooks_auto_accept"));
    let s = ok(&adapter(&f, &dir, &["status", "hermes"], &env));
    assert!(s.contains("entries current") && s.contains("0.22.5"), "{s}");
    assert!(
        std::fs::read_to_string(dir.join("AGENTS.md"))
            .unwrap()
            .contains("foremain:begin")
    );
    // Another bus: status says the entries are for another one.
    let o = adapter(&f, &dir, &["status", "hermes", "--bus", "other"], &env);
    assert_eq!(o.status.code(), Some(1));
    ok(&adapter(
        &f,
        &dir,
        &["uninstall", "hermes", "--apply"],
        &env,
    ));
    assert_eq!(
        std::fs::read_to_string(&config).unwrap(),
        mine,
        "byte for byte"
    );
    assert!(!dir.join("AGENTS.md").exists());
    // An inline hooks list foremAIn cannot extend line by line is refused.
    std::fs::write(&config, "hooks:\n  pre_llm_call: [{command: x}]\n").unwrap();
    let o = adapter(&f, &dir, &["install", "hermes", "--apply"], &env);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains("fix:"));
    // Not in a repository: refused with how to proceed.
    let o = adapter(&f, &f.root, &["install", "hermes"], &env);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains("--repo"));
}

/// `foremain run hermes` gives the gateway the profile's session id, the one
/// the installed hooks and MCP server name.
#[test]
fn run_hermes_uses_the_profile_session_id() {
    let f = Fixture::for_harness("hermes");
    let profile = f.root.join("profiles/work");
    std::fs::create_dir_all(&profile).unwrap();
    let p = std::fs::canonicalize(&profile)
        .unwrap()
        .display()
        .to_string();
    let o = run(
        &f,
        &f.plain,
        &["run", "hermes", "--program", "/usr/bin/env"],
        &[("HERMES_HOME", p.as_str())],
        "",
    );
    let out = ok(&o);
    let sid = foremain_adapters::hermes::profile_session_id(&p);
    assert!(out.contains(&format!("FOREMAIN_SESSION_ID={sid}")), "{out}");
    assert!(out.contains("FOREMAIN_HARNESS=hermes"), "{out}");
}

/// Session presence and summaries in `foremain top --json`: a pi session
/// (registered by its hooks, summarized from pi's session file) and a
/// Hermes profile (registered by its hooks, no transcript summary).
#[test]
fn top_shows_pi_with_its_summary_and_the_hermes_profile() {
    let f = Fixture::for_harness("pi");
    pi_hook(
        &f,
        "session.start",
        &f.plain,
        &json!({"hook_event_name": "SessionStart"}),
    );
    hermes_hook(&f, "prompt.submit", &f.plain, None, &llm_call(true));
    let dir = f.home.join(".pi/agent/sessions/--w-plain--");
    std::fs::create_dir_all(&dir).unwrap();
    let file = [
        r#"{"type":"session","version":3,"id":"pi-s1","timestamp":"2026-11-12T10:00:00.000Z","cwd":"/w"}"#,
        r#"{"type":"message","id":"a","parentId":null,"timestamp":"2026-11-12T10:00:02.000Z","message":{"role":"user","content":[{"type":"text","text":"tok-summary please"}]}}"#,
    ]
    .join("\n");
    std::fs::write(dir.join("2026-11-12T10-00-00-000Z_pi-s1.jsonl"), file).unwrap();
    let t = ok(&run(&f, &f.plain, &["top", "--json"], &[], ""));
    let v: Value = serde_json::from_str(&t).unwrap();
    let rows = v["sessions"].as_array().unwrap();
    let pi = rows
        .iter()
        .find(|r| r["harness"] == "pi")
        .unwrap_or_else(|| panic!("{t}"));
    assert_eq!(pi["session_id"], "pi-s1");
    assert!(pi.to_string().contains("tok-summary"), "{pi}");
    let h = rows.iter().find(|r| r["harness"] == "hermes").unwrap();
    assert_eq!(h["session_id"], PROFILE_SESSION);
}
