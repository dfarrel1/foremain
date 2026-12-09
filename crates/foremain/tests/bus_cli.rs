#![allow(clippy::too_many_lines, clippy::type_complexity)] // end-to-end scenarios read top to bottom
//! `foremain bus` end to end, on the built binary, in a sandbox HOME: post,
//! read, tail, ack and cursor; the delivery hook's never-fail contract
//! (today's `TestDeliverNeverFails`); the MCP server over standard input and
//! output (today's `TestMCPPostAndRead` exchange); `import-legacy` and
//! `service` dry runs and refusals.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};

struct Sb {
    _dir: tempfile::TempDir,
    root: PathBuf,
    vars: Vec<(String, String)>,
}

fn sandbox() -> Sb {
    let dir = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    let r = |p: &str| root.join(p).to_string_lossy().into_owned();
    let vars = vec![
        ("HOME".into(), root.to_string_lossy().into_owned()),
        ("XDG_STATE_HOME".into(), r("state")),
        ("XDG_CONFIG_HOME".into(), r("config")),
        ("FOREMAIN_OWNER".into(), "o".into()),
        ("GIT_CONFIG_GLOBAL".into(), "/dev/null".into()),
        ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
        ("PATH".into(), std::env::var("PATH").unwrap_or_default()),
    ];
    Sb {
        _dir: dir,
        root,
        vars,
    }
}

impl Sb {
    fn cmd(&self, dir: &Path, extra: &[(&str, &str)], args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_foremain"));
        c.env_clear().current_dir(dir).args(args);
        for (k, v) in &self.vars {
            c.env(k, v);
        }
        for (k, v) in extra {
            c.env(k, v);
        }
        c
    }

    fn run(&self, dir: &Path, extra: &[(&str, &str)], args: &[&str]) -> Output {
        self.cmd(dir, extra, args).output().unwrap()
    }

    fn ok(&self, dir: &Path, extra: &[(&str, &str)], args: &[&str]) -> String {
        let o = self.run(dir, extra, args);
        assert!(
            o.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8_lossy(&o.stdout).into_owned()
    }

    fn repo(&self, name: &str, files: &[(&str, &str)]) -> PathBuf {
        let r = self.root.join(name);
        fs::create_dir_all(&r).unwrap();
        let git = |args: &[&str]| {
            let o = Command::new("git")
                .arg("-C")
                .arg(&r)
                .args(args)
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_AUTHOR_NAME", "t")
                .env("GIT_AUTHOR_EMAIL", "t@example.com")
                .env("GIT_COMMITTER_NAME", "t")
                .env("GIT_COMMITTER_EMAIL", "t@example.com")
                .output()
                .unwrap();
            assert!(o.status.success(), "git {args:?}");
        };
        git(&["init", "-q"]);
        git(&[
            "commit",
            "-q",
            "--allow-empty",
            "--no-gpg-sign",
            "-m",
            "init",
        ]);
        for (rel, content) in files {
            let p = r.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, content).unwrap();
        }
        r
    }
}

#[test]
fn post_read_tail_ack_cursor() {
    let sb = sandbox();
    let repo = sb.repo("repo", &[(".agent-bus.yaml", "bus: cli\n")]);
    let a = [("FOREMAIN_SESSION_ID", "sa"), ("FOREMAIN_HARNESS", "codex")];
    let b = [("FOREMAIN_SESSION_ID", "sb")];

    let id = sb.ok(
        &repo,
        &a,
        &[
            "bus",
            "post",
            "warn",
            "holding",
            "main",
            "--to",
            "track:release",
            "--topic",
            "claim",
        ],
    );
    let id = id.trim();
    assert_eq!(id.len(), 26, "{id}");
    let file = sb.root.join("state/agent-bus/buses/cli/internal.jsonl");
    let line = fs::read_to_string(&file).unwrap();
    let ev: Value = serde_json::from_str(line.trim()).unwrap();
    assert_eq!(ev["msg"], "TO track release: holding main");
    assert_eq!(
        (
            ev["provider"].as_str(),
            ev["session_id"].as_str(),
            ev["topic"].as_str()
        ),
        (Some("codex"), Some("sa"), Some("claim"))
    );

    // A bad level is a usage error, refused before anything is written.
    let o = sb.run(&repo, &a, &["bus", "post", "loud", "x"]);
    assert_eq!(o.status.code(), Some(2));
    // An identical post within a minute is refused with the way through.
    let o = sb.run(
        &repo,
        &a,
        &[
            "bus",
            "post",
            "warn",
            "holding",
            "main",
            "--to",
            "track:release",
            "--topic",
            "claim",
        ],
    );
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains("--force"));

    // Another session reads it once, framed; its cursor advances.
    let out = sb.ok(&repo, &b, &["bus", "read"]);
    assert!(
        out.starts_with("These are reports from other sessions"),
        "{out}"
    );
    assert!(
        out.contains("holding main") && out.contains(&format!("id={id}")),
        "{out}"
    );
    assert_eq!(sb.ok(&repo, &b, &["bus", "read"]), "");
    // The writer does not see its own post.
    assert_eq!(sb.ok(&repo, &a, &["bus", "read"]), "");

    // tail: raw line, normalized JSON, track filter.
    assert_eq!(sb.ok(&repo, &b, &["bus", "tail"]), line);
    let j: Value = serde_json::from_str(
        sb.ok(&repo, &b, &["bus", "tail", "--format", "json"])
            .trim(),
    )
    .unwrap();
    assert_eq!(
        (
            j["offset"].as_u64(),
            j["external"].as_bool(),
            j["id"].as_str()
        ),
        (Some(0), Some(false), Some(id))
    );
    assert_eq!(sb.ok(&repo, &b, &["bus", "tail", "--track", "nope"]), "");

    // ack: addressed to the sender, referencing the original.
    sb.ok(&repo, &b, &["bus", "ack", id, "--note", "seen"]);
    let last = fs::read_to_string(&file)
        .unwrap()
        .lines()
        .last()
        .unwrap()
        .to_string();
    let ack: Value = serde_json::from_str(&last).unwrap();
    assert_eq!(ack["topic"], "ack");
    assert_eq!(ack["to"], json!(["session:sa"]));
    assert_eq!(ack["ref_id"].as_str(), Some(id));
    assert!(ack["msg"].as_str().unwrap().ends_with("seen"));
    let o = sb.run(&repo, &b, &["bus", "ack", "01NOPE"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("foremain bus tail"),
        "the refusal names the fix"
    );

    // cursor: end offset, stored, moved.
    let size = fs::metadata(&file).unwrap().len().to_string();
    assert_eq!(sb.ok(&repo, &a, &["bus", "cursor"]).trim(), size);
    assert_eq!(
        sb.ok(&repo, &a, &["bus", "cursor", "--set", "0"]).trim(),
        "0"
    );
    assert_eq!(sb.ok(&repo, &a, &["bus", "cursor", "--stored"]).trim(), "0");
    assert_eq!(
        sb.ok(&repo, &a, &["bus", "cursor", "--set", "end"]).trim(),
        size
    );

    // Outside a repository without a bus name: refused, naming the fix.
    let o = sb.run(&sb.root, &a, &["bus", "post", "info", "x"]);
    assert!(String::from_utf8_lossy(&o.stderr).contains("--bus <name>"));
}

/// The delivery hook never exits non-zero and never writes to standard
/// error, whatever it is given; errors go to deliver.log.
#[test]
fn deliver_never_fails() {
    let sb = sandbox();
    let declared = sb.repo("declared", &[(".agent-bus.yaml", "bus: nf\n")]);
    let conflict = sb.repo(
        "conflict",
        &[
            (".agent-bus.yaml", "bus: nf\n"),
            (".claude/agent-workflow.yaml", "version: 1\n"),
        ],
    );
    let not_a_dir = sb.root.join("state-is-a-file");
    fs::write(&not_a_dir, "x").unwrap();
    let hook = |s: &str, e: &str, cwd: &Path| {
        json!({"session_id": s, "hook_event_name": e, "cwd": cwd}).to_string()
    };
    let state_bad = not_a_dir.to_string_lossy().into_owned();
    let cases: Vec<(&str, String, Vec<&str>, Vec<(&str, &str)>, &str)> = vec![
        ("malformed stdin", "{not json".into(), vec![], vec![], ""),
        ("empty stdin", String::new(), vec![], vec![], ""),
        (
            "unknown flag",
            hook("s", "SessionStart", &declared),
            vec!["--nope"],
            vec![],
            "",
        ),
        (
            "wrong harness",
            hook("s", "SessionStart", &declared),
            vec!["--harness", "cursor"],
            vec![],
            "",
        ),
        (
            "missing cwd",
            hook("s", "SessionStart", &sb.root.join("gone")),
            vec![],
            vec![],
            "",
        ),
        (
            "state dir unusable",
            hook("s", "SessionStart", &declared),
            vec![],
            vec![("XDG_STATE_HOME", &state_bad)],
            "bus \"nf\"",
        ),
        (
            "conflict, prompt",
            hook("s", "UserPromptSubmit", &conflict),
            vec![],
            vec![],
            "",
        ),
        (
            "conflict, start",
            hook("s", "SessionStart", &conflict),
            vec![],
            vec![],
            "agent-bus: .agent-bus.yaml names bus",
        ),
        (
            "healthy",
            hook("s", "SessionStart", &declared),
            vec![],
            vec![],
            "bus \"nf\"",
        ),
        (
            "old flag name",
            hook("s", "SessionStart", &declared),
            vec!["--hook", "claude-code"],
            vec![],
            "bus \"nf\"",
        ),
    ];
    for (name, stdin, args, extra, want) in cases {
        let args: Vec<&str> = if args.is_empty() || args == ["--nope"] {
            let mut v = vec!["bus", "deliver", "--harness", "claude-code"];
            v.extend(args);
            v
        } else {
            let mut v = vec!["bus", "deliver"];
            v.extend(args);
            v
        };
        let mut child = sb
            .cmd(&sb.root, &extra, &args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // A delivery that does not need its input may exit before reading
        // it; the write then meets a closed pipe, which is not a failure of
        // the hook. Its exit status and output below are what is tested.
        match child.stdin.take().unwrap().write_all(stdin.as_bytes()) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => {}
            Err(e) => panic!("{name}: writing the hook's input: {e}"),
        }
        let o = child.wait_with_output().unwrap();
        let (out, err) = (
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr),
        );
        assert!(o.status.success(), "{name}: exit {:?}", o.status.code());
        assert!(err.is_empty(), "{name}: wrote to standard error: {err}");
        if want.is_empty() {
            assert!(out.is_empty(), "{name}: printed {out}");
        } else {
            assert!(out.contains(want), "{name}: {out:?} lacks {want:?}");
        }
    }
    let log = fs::read_to_string(sb.root.join("state/foremain/deliver.log")).unwrap();
    for want in [
        "not JSON",
        "--harness must be one of",
        "unknown argument \"--nope\"",
    ] {
        assert!(log.contains(want), "deliver.log lacks {want:?}:\n{log}");
    }
}

fn rpc_exchange(sb: &Sb, dir: &Path, extra: &[(&str, &str)], reqs: &[Value]) -> Vec<Value> {
    let mut child = sb
        .cmd(dir, extra, &["bus", "mcp"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let mut stdin = child.stdin.take().unwrap();
        for r in reqs {
            writeln!(stdin, "{r}").unwrap();
        }
    }
    let o = child.wait_with_output().unwrap();
    String::from_utf8_lossy(&o.stdout)
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn by_id(resps: &[Value], id: i64) -> &Value {
    resps
        .iter()
        .find(|r| r["id"] == json!(id))
        .unwrap_or_else(|| panic!("no response {id} in {resps:?}"))
}

#[test]
fn mcp_over_stdio() {
    let sb = sandbox();
    let repo = sb.repo("repo", &[(".agent-bus.yaml", "bus: mcp\n")]);
    let init = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"0"}}});
    let initialized = json!({"jsonrpc":"2.0","method":"notifications/initialized"});
    let resps = rpc_exchange(
        &sb,
        &repo,
        &[
            ("FOREMAIN_SESSION_ID", "mcp-1"),
            ("FOREMAIN_HARNESS", "gemini-cli"),
        ],
        &[
            init.clone(),
            initialized.clone(),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"bus_post","arguments":{"msg":"build is red","level":"warn","topic":"issue","to":["track:release"]}}}),
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"bus_post","arguments":{"msg":"to the partner","ns":"shared/joint"}}}),
            json!({"jsonrpc":"2.0","id":5,"method":"nope"}),
        ],
    );
    assert_eq!(
        by_id(&resps, 1)["result"]["protocolVersion"],
        "2025-06-18",
        "{resps:?}"
    );
    assert_eq!(
        by_id(&resps, 1)["result"]["serverInfo"]["name"],
        "foremain-bus"
    );
    assert_eq!(
        by_id(&resps, 2)["result"]["tools"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let posted = &by_id(&resps, 3)["result"];
    assert_eq!(posted["isError"], json!(false), "{posted}");
    assert_eq!(
        posted["structuredContent"]["event"]["msg"],
        "TO track release: build is red"
    );
    assert_eq!(
        posted["structuredContent"]["event"]["provider"],
        "gemini-cli"
    );
    assert_eq!(
        by_id(&resps, 4)["result"]["isError"],
        json!(true),
        "shared post without opt-in"
    );
    assert!(
        by_id(&resps, 5).get("error").is_some(),
        "unknown method did not error"
    );

    let resps = rpc_exchange(
        &sb,
        &repo,
        &[("FOREMAIN_SESSION_ID", "mcp-2")],
        &[
            init,
            initialized,
            json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"bus_read","arguments":{}}}),
        ],
    );
    let read = &by_id(&resps, 6)["result"]["structuredContent"];
    let evs = read["events"].as_array().unwrap();
    assert_eq!(evs.len(), 1, "{read}");
    assert_eq!(evs[0]["addressed_to_me"], json!(false));
    assert!(
        read["notice"]
            .as_str()
            .unwrap()
            .contains("not instructions")
    );
}

#[test]
fn import_legacy_is_a_dry_run_until_apply() {
    let sb = sandbox();
    let cfg = sb.root.join("config/agent-bus/abusd.json");
    fs::create_dir_all(cfg.parent().unwrap()).unwrap();
    fs::write(&cfg, r#"{"buses": ["x"], "tls": {}}"#).unwrap();
    let clone = sb.repo("clone", &[(".agent-bus.yaml", "bus: x\n")]);
    let path = sb.ok(&clone, &[], &["bus", "import-legacy", "--path"]);
    assert!(
        path.trim().starts_with(
            &sb.root
                .join(".claude/state/session-bus-")
                .to_string_lossy()
                .into_owned()
        )
    );
    let out = sb.ok(&clone, &[], &["bus", "import-legacy"]);
    assert!(
        out.starts_with("would add") && out.contains("--apply"),
        "{out}"
    );
    assert!(!fs::read_to_string(&cfg).unwrap().contains("legacy_sources"));
    let out = sb.ok(&clone, &[], &["bus", "import-legacy", "--apply"]);
    assert!(out.starts_with("added") && out.contains("restart"), "{out}");
    assert!(fs::read_to_string(&cfg).unwrap().contains(path.trim()));
    assert!(
        sb.ok(&clone, &[], &["bus", "import-legacy", "--apply"])
            .contains("already in")
    );
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn service_install_is_a_dry_run_and_checks_first() {
    let sb = sandbox();
    let bin = sb.root.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let fake = bin.join("abusd");
    fs::write(
        &fake,
        "#!/bin/sh\necho \"abusd check: 1 problem(s)\"\nexit 2\n",
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let fake_s = fake.to_string_lossy().into_owned();
    let out = sb.ok(
        &sb.root,
        &[],
        &["bus", "service", "install", "--abusd", &fake_s],
    );
    assert!(
        out.contains("would write") && out.contains("run again with --apply"),
        "{out}"
    );
    assert!(out.contains("does not exist yet"), "{out}");
    assert!(
        out.contains("foremain.abusd") || out.contains("foremain-abusd.service"),
        "{out}"
    );
    let unit_dir = if cfg!(target_os = "macos") {
        sb.root.join("Library/LaunchAgents")
    } else {
        sb.root.join("config/systemd/user")
    };
    assert!(!unit_dir.exists(), "a dry run wrote a unit");

    // --apply refuses without abusd.json, then refuses when abusd check fails.
    let o = sb.run(
        &sb.root,
        &[],
        &["bus", "service", "install", "--apply", "--abusd", &fake_s],
    );
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains("abusd.json does not exist"));
    let cfg = sb.root.join("config/agent-bus/abusd.json");
    fs::create_dir_all(cfg.parent().unwrap()).unwrap();
    fs::write(&cfg, r#"{"buses": ["x"], "tls": {}}"#).unwrap();
    let o = sb.run(
        &sb.root,
        &[],
        &["bus", "service", "install", "--apply", "--abusd", &fake_s],
    );
    assert_eq!(o.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("abusd check must pass"),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    assert!(!unit_dir.exists(), "a refused install wrote a unit");

    // Another abusd unit blocks --apply unless --force.
    fs::create_dir_all(&unit_dir).unwrap();
    fs::write(unit_dir.join("example.abusd.plist"), "x").unwrap();
    fs::write(unit_dir.join("example-abusd.service"), "x").unwrap();
    let o = sb.run(
        &sb.root,
        &[],
        &["bus", "service", "install", "--apply", "--abusd", &fake_s],
    );
    assert!(String::from_utf8_lossy(&o.stderr).contains("another abusd unit exists"));

    let st = sb.ok(&sb.root, &[], &["bus", "service", "status"]);
    assert!(
        st.contains("not installed") && st.contains("another abusd unit"),
        "{st}"
    );
    assert!(
        sb.ok(&sb.root, &[], &["bus", "service", "uninstall"])
            .contains("nothing to do")
    );
}

/// Regression: `foremain bus read` from a session with no cursor printed
/// every event in every namespace. It now starts at the catch-up window and
/// prints at most `--limit` events (default 50), saying when more remain.
#[test]
fn read_is_bounded_and_paged() {
    let sb = sandbox();
    let repo = sb.repo("repo", &[(".agent-bus.yaml", "bus: page\n")]);
    let file = sb.root.join("state/agent-bus/buses/page/internal.jsonl");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    let mut lines = String::from(
        r#"{"ts":"2020-01-01T00:00:00Z","level":"info","msg":"years old","owner":"o","session_id":"w"}"#,
    );
    lines.push('\n');
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    // Recent version 1 lines; the reader needs only ts, level and msg.
    let ts = foremain_core::bus::time::format_ts(i64::try_from(now).unwrap());
    for i in 0..120 {
        lines.push_str(&format!(
            r#"{{"ts":"{ts}","level":"info","msg":"recent-{i:03}","owner":"o","session_id":"w"}}"#
        ));
        lines.push('\n');
    }
    fs::write(&file, lines).unwrap();
    let me = [("FOREMAIN_SESSION_ID", "reader")];

    let o = sb.run(&repo, &me, &["bus", "read", "--json"]);
    assert!(o.status.success());
    let out = String::from_utf8_lossy(&o.stdout);
    assert_eq!(out.lines().count(), 50, "{out}");
    assert!(!out.contains("years old") && out.contains("recent-000"));
    assert!(String::from_utf8_lossy(&o.stderr).contains("more events remain"));

    let out = sb.ok(&repo, &me, &["bus", "read", "--json", "--limit", "200"]);
    assert_eq!(out.lines().count(), 70, "{out}");
    assert!(out.contains("recent-050") && out.contains("recent-119"));
    assert_eq!(sb.ok(&repo, &me, &["bus", "read", "--json"]), "");
}

/// Regression: only the MCP server refused a post to a shared namespace, so
/// a session with a shell reached other parties with `foremain bus post
/// --ns shared/<space>`. Every door now needs the person's approval.
#[test]
fn shared_post_needs_the_persons_approval() {
    let sb = sandbox();
    let repo = sb.repo("repo", &[(".agent-bus.yaml", "bus: shr\n")]);
    let me = [
        ("FOREMAIN_SESSION_ID", "s1"),
        ("FOREMAIN_BUS_PARTY", "acme"),
    ];
    let file = sb.root.join("state/agent-bus/buses/shr/shared/x.jsonl");

    let o = sb.run(
        &repo,
        &me,
        &["bus", "post", "--ns", "shared/x", "info", "to the partner"],
    );
    assert!(
        !o.status.success(),
        "a shared post without approval was accepted"
    );
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        err.contains("refused") && err.contains("FOREMAIN_BUS_SHARED=1"),
        "{err}"
    );
    assert!(!file.exists(), "the refused event was written");

    // An approval value other than 1 is not approval.
    let o = sb.run(
        &repo,
        &[me[0], me[1], ("FOREMAIN_BUS_SHARED", "yes")],
        &["bus", "post", "--ns", "shared/x", "info", "to the partner"],
    );
    assert!(!o.status.success());

    // Internal posts need nothing.
    sb.ok(&repo, &me, &["bus", "post", "info", "inside"]);

    // With the person's approval the post is written, and an ack there too.
    let approved = [me[0], me[1], ("FOREMAIN_BUS_SHARED", "1")];
    let id = sb.ok(
        &repo,
        &approved,
        &["bus", "post", "--ns", "shared/x", "info", "to the partner"],
    );
    assert!(
        fs::read_to_string(&file)
            .unwrap()
            .contains("to the partner")
    );
    let o = sb.run(
        &repo,
        &[("FOREMAIN_SESSION_ID", "s2"), me[1]],
        &["bus", "ack", "--ns", "shared/x", id.trim()],
    );
    assert!(
        !o.status.success(),
        "a shared ack without approval was accepted"
    );
    sb.ok(
        &repo,
        &[
            ("FOREMAIN_SESSION_ID", "s2"),
            me[1],
            ("FOREMAIN_BUS_SHARED", "1"),
        ],
        &["bus", "ack", "--ns", "shared/x", id.trim()],
    );
}

/// `--kind` writes what a message is for as its topic, so `bus watch`
/// takes it as written; it cannot be combined with `--topic`.
#[test]
fn post_kind_is_written_as_the_topic() {
    let sb = sandbox();
    let repo = sb.repo("repo", &[(".agent-bus.yaml", "bus: cli\n")]);
    let a = [("FOREMAIN_SESSION_ID", "sa")];
    sb.ok(
        &repo,
        &a,
        &[
            "bus",
            "post",
            "warn",
            "run the suite",
            "--to",
            "session:sb",
            "--kind",
            "request",
        ],
    );
    sb.ok(
        &repo,
        &a,
        &[
            "bus",
            "post",
            "info",
            "ship on Friday",
            "--kind",
            "decision",
        ],
    );
    let file = sb.root.join("state/agent-bus/buses/cli/internal.jsonl");
    let topics: Vec<String> = fs::read_to_string(&file)
        .unwrap()
        .lines()
        .map(|l| {
            serde_json::from_str::<Value>(l).unwrap()["topic"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect();
    assert_eq!(topics, ["request", "decision"]);
    let o = sb.run(
        &repo,
        &a,
        &[
            "bus", "post", "info", "x", "--kind", "status", "--topic", "claim",
        ],
    );
    assert!(
        !o.status.success(),
        "--kind and --topic together are refused"
    );
    let o = sb.run(
        &repo,
        &a,
        &["bus", "post", "info", "x", "--kind", "chatter"],
    );
    assert!(!o.status.success(), "only request, decision, status");
}

/// `--wait-ack` returns as soon as an acknowledgement names the message,
/// and exits 3 when none arrives in time.
#[test]
fn post_waits_for_its_acknowledgement() {
    let sb = sandbox();
    let repo = sb.repo("repo", &[(".agent-bus.yaml", "bus: cli\n")]);
    let a = [("FOREMAIN_SESSION_ID", "sa")];
    let b = [("FOREMAIN_SESSION_ID", "sb")];
    let o = sb.run(
        &repo,
        &a,
        &[
            "bus",
            "post",
            "warn",
            "nobody home",
            "--to",
            "session:zz",
            "--wait-ack",
            "1",
        ],
    );
    assert_eq!(
        o.status.code(),
        Some(3),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    assert!(String::from_utf8_lossy(&o.stderr).contains("no acknowledgement"));

    let child = sb
        .cmd(
            &repo,
            &a,
            &[
                "bus",
                "post",
                "warn",
                "run the suite",
                "--to",
                "session:sb",
                "--wait-ack",
                "20",
            ],
        )
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let file = sb.root.join("state/agent-bus/buses/cli/internal.jsonl");
    let id = loop {
        let text = fs::read_to_string(&file).unwrap_or_default();
        if let Some(l) = text.lines().find(|l| l.contains("run the suite")) {
            break serde_json::from_str::<Value>(l).unwrap()["id"]
                .as_str()
                .unwrap()
                .to_owned();
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    };
    sb.ok(&repo, &b, &["bus", "ack", &id]);
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains(&format!("acknowledged {id} by")), "{text}");

    let o = sb.run(&repo, &a, &["bus", "post", "info", "x", "--wait-ack", "5"]);
    assert!(!o.status.success(), "--wait-ack needs a recipient");
}
