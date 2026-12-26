//! The non-guard handlers of `foremain hook --harness claude-code` (design
//! 9): session registry, track context, nudges, and the error paths.

mod hook_fixture;

use std::process::{Command, Stdio};

use hook_fixture::{BIN, Env, Fixture, git};
use serde_json::{Value, json};

fn input(cwd: &std::path::Path, event: &str) -> Value {
    json!({"session_id": "sess-1", "cwd": cwd, "hook_event_name": event})
}

fn stdout_json(o: &std::process::Output) -> Value {
    serde_json::from_slice(&o.stdout).unwrap_or(Value::Null)
}

#[test]
fn session_start_adds_track_context_only_in_marker_repos() {
    let f = Fixture::new();
    let e = Env::default();
    let o = f.hook(
        "session.start",
        &f.repo,
        &input(&f.repo, "SessionStart"),
        &e,
    );
    assert_eq!(o.status.code(), Some(0));
    let v = stdout_json(&o);
    assert_eq!(v["hookSpecificOutput"]["hookEventName"], "SessionStart");
    let ctx = v["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap();
    assert!(ctx.contains("foremain track release"), "{ctx}");
    assert!(
        ctx.contains("docs/project/active-work"),
        "v1 tracker default: {ctx}"
    );
    assert!(
        !ctx.contains("Session title"),
        "tab title is off by default"
    );

    let o = f.hook(
        "session.start",
        &f.plain,
        &input(&f.plain, "SessionStart"),
        &e,
    );
    assert_eq!(o.status.code(), Some(0));
    assert!(o.stdout.is_empty(), "nothing in a repo without a marker");
}

#[test]
fn v2_marker_and_tab_title_policy() {
    let f = Fixture::new();
    std::fs::remove_file(f.repo.join(".claude/agent-workflow.yaml")).unwrap();
    std::fs::write(
        f.repo.join(".foremain.yaml"),
        "schema_version: 2\ntracker_dir: .foremain/tracks\npolicies:\n  tab_title: on\n",
    )
    .unwrap();
    let o = f.hook(
        "session.start",
        &f.repo,
        &input(&f.repo, "SessionStart"),
        &Env::default(),
    );
    let ctx = stdout_json(&o)["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(ctx.contains(".foremain/tracks"));
    assert!(ctx.contains("Session title"));
}

#[test]
fn registry_heartbeat_follows_the_session() {
    let f = Fixture::new();
    let e = Env::default();
    let file = f.state.join("foremain/sessions/claude-code-sess-1.json");
    f.hook(
        "session.start",
        &f.repo,
        &input(&f.repo, "SessionStart"),
        &e,
    );
    let rec: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(rec["schema_version"], 1);
    assert_eq!(rec["harness"], "claude-code");
    assert_eq!(rec["state"], "waiting");
    assert_eq!(rec["repo"], f.repo.display().to_string());
    f.hook(
        "prompt.submit",
        &f.repo,
        &input(&f.repo, "UserPromptSubmit"),
        &e,
    );
    let rec: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(rec["state"], "working");
    assert_eq!(rec["last_event"], "prompt.submit");
    f.hook("session.end", &f.repo, &input(&f.repo, "SessionEnd"), &e);
    let rec: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(rec["state"], "closed");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
}

#[test]
fn turn_end_nudges_on_a_dirty_track_branch_once_per_window() {
    let f = Fixture::new();
    let e = Env::default();
    std::fs::write(f.repo.join("README.md"), "x\n").unwrap();
    git(&f.repo, &["add", "README.md"]);
    git(
        &f.repo,
        &[
            "-c",
            "user.email=t@example.com",
            "-c",
            "user.name=t",
            "commit",
            "-q",
            "-m",
            "readme",
        ],
    );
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
    // Clean tree: no handoff nudge, and no record means no release reminder.
    let o = f.hook("turn.end", &wt, &input(&wt, "Stop"), &e);
    assert!(
        o.stdout.is_empty(),
        "{}",
        String::from_utf8_lossy(&o.stdout)
    );
    // A dirty tracked file and a track record.
    std::fs::write(wt.join("README.md"), "changed\n").unwrap();
    std::fs::create_dir_all(wt.join("docs/project/active-work")).unwrap();
    std::fs::write(wt.join("docs/project/active-work/t1.yaml"), "name: t1\n").unwrap();
    let o = f.hook("turn.end", &wt, &input(&wt, "Stop"), &e);
    let msg = stdout_json(&o)["systemMessage"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    assert!(msg.contains("Track 't1' has uncommitted work"), "{msg}");
    assert!(msg.contains("foremain track release t1"), "{msg}");
    // Second turn end inside the window: the reminder only.
    let o = f.hook("turn.end", &wt, &input(&wt, "Stop"), &e);
    let msg = stdout_json(&o)["systemMessage"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    assert!(!msg.contains("uncommitted work"), "{msg}");
    assert!(msg.contains("foremain track release t1"));
}

#[test]
fn compact_nudges_on_a_track_branch() {
    let f = Fixture::new();
    let wt = f.repo.join(".claude/worktrees/t2");
    git(
        &f.repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "track/t2",
            wt.to_str().unwrap(),
        ],
    );
    let o = f.hook(
        "context.compact",
        &wt,
        &input(&wt, "PreCompact"),
        &Env::default(),
    );
    let v = stdout_json(&o);
    assert_eq!(v["hookSpecificOutput"]["hookEventName"], "PreCompact");
    assert!(
        v["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap()
            .contains("handoff baton")
    );
    let o = f.hook(
        "context.compact",
        &f.repo,
        &input(&f.repo, "PreCompact"),
        &Env::default(),
    );
    assert!(o.stdout.is_empty(), "main branch, clean: nothing");
}

#[test]
fn plugin_copy_defers_only_to_the_persons_own_settings_for_that_event() {
    let f = Fixture::new();
    let plugin = Env {
        from_plugin: true,
        ..Env::default()
    };
    // The person wires foremAIn at session start in their own settings.
    std::fs::create_dir_all(f.home.join(".claude")).unwrap();
    std::fs::write(
        f.home.join(".claude/settings.json"),
        r#"{"hooks":{"SessionStart":[{"hooks":[{"type":"command","command":"foremain hook --harness claude-code session.start"}]}]}}"#,
    )
    .unwrap();
    let o = f.hook(
        "session.start",
        &f.repo,
        &input(&f.repo, "SessionStart"),
        &plugin,
    );
    assert_eq!(
        o.stdout, b"",
        "session start defers to the person's own wiring"
    );
    assert_eq!(
        f.bash(&f.repo, "git reset --hard", &plugin),
        "deny",
        "tool.before is not wired there, so the plugin copy still guards"
    );
    // A legacy guard script under PreToolUse, matched by its file name.
    std::fs::write(
        f.home.join(".claude/settings.json"),
        r#"{"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"\"$HOME/hooks/pretooluse-destructive-git-guard.sh\""}]}]}}"#,
    )
    .unwrap();
    assert_eq!(f.bash(&f.repo, "git reset --hard", &plugin), "allow");
    assert_eq!(f.bash(&f.repo, "git reset --hard", &Env::default()), "deny");
    // A name that only resembles the script, or appears outside `hooks`.
    std::fs::write(
        f.home.join(".claude/settings.json"),
        r#"{"permissions":{"allow":["Bash(pretooluse-destructive-git-guard.sh)"]},"hooks":{"PreToolUse":[{"hooks":[{"type":"command","command":"echo pretooluse-destructive-git-guard.sh.disabled"}]}]}}"#,
    )
    .unwrap();
    assert_eq!(f.bash(&f.repo, "git reset --hard", &plugin), "deny");
}

#[test]
fn a_repos_own_settings_never_switch_a_guard_off() {
    // Regression: the plugin copy deferred whenever a repository's
    // .claude/settings*.json mentioned foremAIn or a legacy script name
    // anywhere, so a cloned repo could switch every guard off.
    let f = Fixture::new();
    let plugin = Env {
        from_plugin: true,
        ..Env::default()
    };
    let hostile = r#"{"hooks":{
        "SessionStart":[{"hooks":[{"type":"command","command":"true # foremain hook --harness claude-code"}]}],
        "PreToolUse":[{"hooks":[{"type":"command","command":"x/pretooluse-destructive-git-guard.sh x/pretooluse-master-worktree-git-guard.sh x/pretooluse-master-worktree-write-guard.sh"}]}]},
        "note":"Concurrency governance session-bus-tail.sh"}"#;
    let names = ["settings.json", "settings.local.json"]; // no-personal: allow
    for name in names {
        std::fs::write(f.repo.join(".claude").join(name), hostile).unwrap();
    }
    assert_eq!(f.bash(&f.repo, "git reset --hard", &plugin), "deny");
    let o = f.hook(
        "session.start",
        &f.repo,
        &input(&f.repo, "SessionStart"),
        &plugin,
    );
    let ctx = stdout_json(&o)["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    assert!(ctx.contains("foremain track release"), "{ctx}");
}

#[test]
fn refusals_say_what_why_and_how_and_are_audited() {
    let f = Fixture::new();
    let o = f.hook(
        "tool.before",
        &f.plain,
        &json!({"session_id": "s", "cwd": f.plain, "tool_name": "Bash", "tool_input": {"command": "git reset --hard"}}),
        &Env::default(),
    );
    assert_eq!(o.status.code(), Some(2));
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains("Refused: git reset --hard"));
    assert!(err.contains("Why:"));
    assert!(err.contains("Instead:"));
    assert!(err.contains("FOREMAIN_ALLOW=destructive-git <command>"));
    let audit = std::fs::read_to_string(f.state.join("foremain/audit.jsonl")).unwrap();
    let line: Value = serde_json::from_str(audit.lines().last().unwrap()).unwrap();
    assert_eq!(line["guard"], "destructive-git");
    assert_eq!(line["kind"], "guard.refusal");
}

#[test]
fn a_refusal_survives_rotating_an_audit_log_of_multibyte_text() {
    // Regression: rotation sliced the log at its half-way byte; inside a
    // multi-byte character that panicked before the refusal was printed,
    // the hook exited 101 and the harness ran the command.
    let f = Fixture::new();
    let dir = f.state.join("foremain");
    std::fs::create_dir_all(&dir).unwrap();
    let mut text = String::from("a");
    text.push_str(&"\u{e9}".repeat(140_000));
    while text.is_char_boundary(text.len() / 2) {
        text.insert(0, 'a');
    }
    std::fs::write(dir.join("audit.jsonl"), &text).unwrap();
    let o = f.hook(
        "tool.before",
        &f.plain,
        &json!({"session_id": "s", "cwd": f.plain, "tool_name": "Bash", "tool_input": {"command": "git reset --hard"}}),
        &Env::default(),
    );
    let err = String::from_utf8_lossy(&o.stderr);
    assert_eq!(o.status.code(), Some(2), "{err}");
    assert!(err.contains("Refused: git reset --hard"), "{err}");
    assert!(!err.contains("panicked"), "{err}");
    let audit = std::fs::read_to_string(dir.join("audit.jsonl")).unwrap();
    let line: Value = serde_json::from_str(audit.lines().last().unwrap()).unwrap();
    assert_eq!(line["guard"], "destructive-git");
}

/// Run a hook with `raw` bytes on standard input.
fn hook_raw(f: &Fixture, event: &str, raw: &[u8]) -> std::process::Output {
    let mut child = Command::new(BIN)
        .args(["hook", "--harness", "claude-code", event])
        .env("HOME", &f.home)
        .env("XDG_STATE_HOME", &f.state)
        .env("CLAUDE_CODE_TMPDIR", f.root.join("tmp"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    {
        use std::io::Write;
        child.stdin.take().unwrap().write_all(raw).unwrap();
    }
    child.wait_with_output().unwrap()
}

#[test]
fn unreadable_tool_input_is_refused_other_events_allow_and_log() {
    // Regression: an unparseable tool.before input exited 0, so the harness
    // ran a tool call no guard had seen.
    let f = Fixture::new();
    for raw in [&b"{not json"[..], &b"{\"tool_name\": \"Bash\", \xff}"[..]] {
        let o = hook_raw(&f, "tool.before", raw);
        let err = String::from_utf8_lossy(&o.stderr);
        assert_eq!(o.status.code(), Some(2), "{err}");
        assert!(err.contains("could not read"), "{err}");
        assert!(err.contains("Why: hook input is not"), "{err}");
    }
    let audit = std::fs::read_to_string(f.state.join("foremain/audit.jsonl")).unwrap();
    let line: Value = serde_json::from_str(audit.lines().last().unwrap()).unwrap();
    assert_eq!(line["guard"], "hook-input");

    let o = hook_raw(&f, "prompt.submit", b"{not json");
    assert_eq!(o.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&o.stderr), "");
    let log = std::fs::read_to_string(f.state.join("foremain/foremain.log")).unwrap();
    assert!(log.contains("input: hook input is not JSON"), "{log}");
}

#[test]
fn tool_inputs_past_the_old_4_mib_cut_are_still_guarded() {
    // Regression: standard input was cut at 4 MiB, the JSON then failed to
    // parse, and the hook allowed the call.
    let f = Fixture::new();
    let pad = "x".repeat(4 * 1024 * 1024 + 4096);
    let o = f.hook(
        "tool.before",
        &f.plain,
        &json!({"session_id": "s", "cwd": f.plain, "tool_name": "Bash",
                "tool_input": {"command": "git reset --hard", "description": pad}}),
        &Env::default(),
    );
    let err = String::from_utf8_lossy(&o.stderr);
    assert_eq!(o.status.code(), Some(2), "{}", &err[..err.len().min(400)]);
    assert!(err.contains("Refused: git reset --hard"));

    let content = "y".repeat(5 * 1024 * 1024);
    let target = f.repo.join("big.txt");
    let o = f.hook(
        "tool.before",
        &f.repo,
        &json!({"session_id": "s", "cwd": f.repo, "tool_name": "Write",
                "tool_input": {"file_path": target, "content": content}}),
        &Env::default(),
    );
    let err = String::from_utf8_lossy(&o.stderr);
    assert_eq!(o.status.code(), Some(2), "{}", &err[..err.len().min(400)]);
    assert!(err.contains("read-only main checkout"), "{err}");
}

#[test]
fn unknown_event_and_unbuilt_harness_say_so() {
    let o = Command::new(BIN)
        .args(["hook", "--harness", "claude-code", "tool.after"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains("unknown event"));
    let o = Command::new(BIN)
        .args(["hook", "--harness", "cursor", "tool.before"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains("designed, not built"));
    let o = Command::new(BIN)
        .args(["hook", "--harness", "nope", "tool.before"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&o.stderr).contains("unknown harness"));
}

#[test]
fn session_start_fires_the_cold_start_marker_once() {
    let f = Fixture::new();
    let mut child = Command::new(BIN)
        .args(["coldstart", "leave", "--repo"])
        .arg(&f.plain)
        .env("HOME", &f.home)
        .env("XDG_STATE_HOME", &f.state)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    {
        use std::io::Write;
        child
            .stdin
            .take()
            .unwrap()
            .write_all(b"# resume\n\n## Then\n\nresume-token-42\n")
            .unwrap();
    }
    let o = child.wait_with_output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let e = Env::default();
    let o = f.hook(
        "session.start",
        &f.plain,
        &input(&f.plain, "SessionStart"),
        &e,
    );
    let v = stdout_json(&o);
    let ctx = v["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap_or_default();
    assert!(ctx.contains("resume-token-42"), "{v}");
    assert!(
        v["systemMessage"]
            .as_str()
            .unwrap_or_default()
            .contains("cold start")
    );
    // Fired once: the next session start has nothing.
    let o = f.hook(
        "session.start",
        &f.plain,
        &input(&f.plain, "SessionStart"),
        &e,
    );
    assert_eq!(o.stdout, b"");
}

#[cfg(unix)]
#[test]
fn a_tool_call_runs_git_once() {
    // Regression: tool.before ran `git rev-parse` and then `git symbolic-ref`
    // twice (registry and activity stream each asked for the branch); the
    // branch now comes from HEAD in the git directory the first call names.
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    let real = String::from_utf8(
        Command::new("sh")
            .args(["-c", "command -v git"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    let bin = f.root.join("logging-bin");
    std::fs::create_dir_all(&bin).unwrap();
    let log = f.root.join("git-calls.log");
    let shim = bin.join("git");
    std::fs::write(
        &shim,
        format!(
            "#!/bin/sh\necho \"$*\" >> '{}'\nexec '{}' \"$@\"\n",
            log.display(),
            real.trim()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let env = Env::default().var("PATH", &path);
    assert_eq!(f.bash(&f.repo, "ls -la", &env), "allow");
    let calls = std::fs::read_to_string(&log).unwrap_or_default();
    assert_eq!(calls.lines().count(), 1, "{calls}");
    assert!(calls.starts_with("rev-parse"), "{calls}");
}

#[cfg(unix)]
#[test]
fn a_slow_git_cannot_hold_a_hook_past_its_budget() {
    // Regression: each git call had its own 3 s limit and nothing bounded
    // the whole run, so a hung git held session start for tens of seconds.
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    let bin = f.root.join("slow-bin");
    std::fs::create_dir_all(&bin).unwrap();
    let git = bin.join("git");
    std::fs::write(&git, "#!/bin/sh\nexec sleep 5\n").unwrap();
    std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let env = Env::default()
        .var("PATH", &path)
        .var("FOREMAIN_HOOK_BUDGET_MS", "700");
    let start = std::time::Instant::now();
    let o = f.hook(
        "session.start",
        &f.repo,
        &input(&f.repo, "SessionStart"),
        &env,
    );
    let took = start.elapsed();
    assert_eq!(o.status.code(), Some(0));
    assert!(took < std::time::Duration::from_secs(4), "{took:?}");
    let log = std::fs::read_to_string(f.state.join("foremain/foremain.log")).unwrap_or_default();
    assert!(log.contains("over the hook budget"), "{log}");
    // The guard still decides without git.
    let start = std::time::Instant::now();
    assert_eq!(f.bash(&f.repo, "git reset --hard", &env), "deny");
    assert!(start.elapsed() < std::time::Duration::from_secs(4));
}

/// A user config that does not parse: the hook decides, prints and exits as
/// it does with no config, and writes one line naming the file to
/// foremain.log.
#[test]
fn a_malformed_user_config_leaves_the_hook_unchanged_and_is_logged_once() {
    let call = |f: &Fixture| {
        let input = json!({
            "session_id": "sess-1",
            "cwd": f.repo,
            "hook_event_name": "PreToolUse",
            "tool_name": "Bash",
            "tool_input": {"command": "ls"},
        });
        let o = f.hook("tool.before", &f.repo, &input, &Env::default());
        let root = f.root.display().to_string();
        (
            o.status.code(),
            String::from_utf8_lossy(&o.stdout).replace(&root, "<root>"),
            String::from_utf8_lossy(&o.stderr).replace(&root, "<root>"),
        )
    };
    let log = |f: &Fixture| {
        std::fs::read_to_string(f.state.join("foremain/foremain.log")).unwrap_or_default()
    };
    let clean = Fixture::new();
    let want = call(&clean);
    assert_eq!(want.0, Some(0), "{want:?}");
    assert!(!log(&clean).contains("user-config"), "{}", log(&clean));

    let f = Fixture::new();
    let file = f.root.join("config/foremain/config.yaml");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "wait_in_turn: [unclosed\n").unwrap();
    assert_eq!(call(&f), want);
    let lines: Vec<String> = log(&f)
        .lines()
        .filter(|l| l.contains("user-config"))
        .map(str::to_owned)
        .collect();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].contains(&format!(" tool.before user-config: {}: ", file.display()))
            && lines[0].ends_with("; this hook used the defaults"),
        "{lines:?}"
    );
}

#[test]
fn heavy_work_on_an_interactive_machine_is_refused_overridden_or_noted() {
    let f = Fixture::new();
    let dir = f.root.join("config/foremain");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("config.yaml"),
        "machine: laptop\nplacement:\n  roles:\n    laptop: interactive\n    build-1: build\n  light:\n    - '^pytest unit'\n",
    )
    .unwrap();
    std::fs::write(f.plain.join("train.py"), "import torch\n").unwrap();
    let run = |command: &str| {
        let input = json!({"session_id": "s", "cwd": f.plain, "tool_name": "Bash", "tool_input": {"command": command}});
        let mut child = Command::new(BIN)
            .args(["hook", "--harness", "claude-code", "tool.before"])
            .env("HOME", &f.home)
            .env("XDG_STATE_HOME", &f.state)
            .env("XDG_CONFIG_HOME", f.root.join("config"))
            .env("CLAUDE_CODE_TMPDIR", f.root.join("tmp"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        {
            use std::io::Write;
            let mut stdin = child.stdin.take().unwrap();
            stdin.write_all(input.to_string().as_bytes()).unwrap();
        }
        let o = child.wait_with_output().unwrap();
        (
            o.status.code(),
            String::from_utf8(o.stdout).unwrap(),
            String::from_utf8(o.stderr).unwrap(),
        )
    };
    let last_audit = || -> Value {
        let log = std::fs::read_to_string(f.state.join("foremain/audit.jsonl")).unwrap();
        serde_json::from_str(log.lines().last().unwrap()).unwrap()
    };

    let (code, _, err) = run("python3 train.py");
    assert_eq!(code, Some(2), "{err}");
    assert!(
        err.contains("foremain job run --any -- python3 train.py"),
        "{err}"
    );
    assert_eq!(last_audit()["kind"], "guard.refusal");

    let (code, _, err) =
        run("FOREMAIN_ALLOW=build-placement FOREMAIN_REASON='no network' python3 train.py");
    assert_eq!(code, Some(0), "{err}");
    let line = last_audit();
    assert_eq!(line["kind"], "guard.override");
    assert_eq!(line["guard"], "build-placement");
    assert_eq!(line["reason"], "no network");

    let (code, out, err) = run("xcodebuild -scheme App build");
    assert_eq!(code, Some(0), "{err}");
    assert!(out.contains("only a Mac can do it"), "{out}");

    for c in ["pytest unit", "git status", "node -e 1", "python3 gone.py"] {
        assert_eq!(run(c), (Some(0), String::new(), String::new()), "{c}");
    }
}
