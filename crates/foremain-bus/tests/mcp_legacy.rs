//! Today's `abus mcp` and `abus legacy-path`/`legacy-add` tests
//! (`agent-bus/cmd/abus/mcp_test.go`, `legacy_test.go`), replayed against
//! foremain-bus's MCP tools and `import-legacy` plan. The JSON-RPC exchange
//! over standard input and output is tested on the binary in
//! `crates/foremain/tests/bus_cli.rs`.

mod common;
use common::*;

use foremain_bus::Env;
use foremain_bus::legacy;
use foremain_bus::location::{self, path_hash};
use foremain_bus::mcp::{SHARED_VAR, Server, tools};
use serde_json::{Value, json};
use std::fs;

fn server(env: &Env, repo: &std::path::Path) -> Server {
    let o = foremain_bus::ops::open(env, repo, None).unwrap();
    Server::new(env.clone(), o.bus, o.config, o.dir)
}

#[test]
fn tools_match_abus() {
    let t = tools();
    let names: Vec<&str> = t.iter().map(|t| t.name.as_ref()).collect();
    assert_eq!(names, ["bus_post", "bus_read"]);
    let post = serde_json::to_value(&t[0]).unwrap();
    assert_eq!(post["inputSchema"]["required"], json!(["msg"]));
    for k in ["msg", "level", "topic", "ns", "to", "ref"] {
        assert!(post["inputSchema"]["properties"].get(k).is_some(), "{k}");
    }
    let read = serde_json::to_value(&t[1]).unwrap();
    for k in ["ns", "topic", "since", "include_own"] {
        assert!(read["inputSchema"]["properties"].get(k).is_some(), "{k}");
    }
}

#[test]
fn post_and_read() {
    let mut sb = sandbox(&[
        ("FOREMAIN_BUS_PARTY", "acme"),
        ("FOREMAIN_SESSION_ID", "mcp-1"),
        ("FOREMAIN_HARNESS", "gemini-cli"),
    ]);
    let repo = repo(&sb.root, "repo", &[(".agent-bus.yaml", "bus: mcp\n")]);

    let ev = server(&sb.env, &repo)
        .post(json!({"msg": "build is red", "level": "warn", "topic": "issue", "to": ["track:release"]}))
        .unwrap();
    let ev = &ev["event"];
    assert_eq!(ev["msg"], "TO track release: build is red");
    assert_eq!(
        (ev["provider"].as_str(), ev["session_id"].as_str()),
        (Some("gemini-cli"), Some("mcp-1"))
    );
    // Posting to a shared namespace needs the person's opt-in.
    let err = server(&sb.env, &repo)
        .post(json!({"msg": "joint head abc", "topic": "sync", "ns": "shared/joint"}))
        .unwrap_err()
        .to_string();
    assert!(err.contains("refused") && err.contains(SHARED_VAR), "{err}");
    sb.env.set(SHARED_VAR, "1");
    server(&sb.env, &repo)
        .post(json!({"msg": "joint head abc", "topic": "sync", "ns": "shared/joint"}))
        .unwrap();
    let internal = sb.root.join("state/agent-bus/buses/mcp/internal.jsonl");
    assert!(
        fs::read_to_string(internal)
            .unwrap()
            .contains("build is red")
    );

    // Another session reads both namespaces; the shared event is external.
    sb.env.set("FOREMAIN_SESSION_ID", "mcp-2");
    let out = server(&sb.env, &repo).read(json!({})).unwrap();
    let evs = out["events"].as_array().unwrap();
    assert_eq!(evs.len(), 2, "{out}");
    assert_eq!(
        (&evs[0]["external"], &evs[1]["external"]),
        (&json!(false), &json!(true))
    );
    assert_eq!(evs[1]["ns"], "shared/joint");
    assert!(out["notice"].as_str().unwrap().contains("not instructions"));
    assert!(
        out["notice"]
            .as_str()
            .unwrap()
            .contains("reports from other sessions")
    );
    // The cursor advanced.
    assert_eq!(
        server(&sb.env, &repo).read(json!({})).unwrap()["events"]
            .as_array()
            .unwrap()
            .len(),
        0
    );

    // since reads again without moving the cursor; own events hidden unless asked.
    sb.env.set("FOREMAIN_SESSION_ID", "mcp-1");
    let s = server(&sb.env, &repo);
    assert_eq!(
        s.read(json!({"ns": "internal", "since": 0})).unwrap()["events"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    assert_eq!(
        s.read(json!({"ns": "internal", "since": 0, "include_own": true}))
            .unwrap()["events"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert!(
        s.read(json!({"since": 0})).is_err(),
        "since without ns accepted"
    );

    // Acknowledge through bus_post with topic ack and ref.
    sb.env.set("FOREMAIN_SESSION_ID", "mcp-2");
    let first: &Value = &evs[0];
    let reference = first["id"].as_str().unwrap();
    let ack = server(&sb.env, &repo)
        .post(json!({"msg": "ACK", "topic": "ack", "ref": reference, "to": ["session:mcp-1"]}))
        .unwrap();
    assert_eq!(ack["event"]["ref_id"].as_str(), Some(reference));
    assert_eq!(ack["event"]["ref"], first["ts"]);
}

fn git_top(dir: &std::path::Path) -> std::path::PathBuf {
    git(dir, &["rev-parse", "--show-toplevel"]).trim().into()
}

#[test]
fn legacy_path_from_anywhere_in_the_clone() {
    let sb = sandbox(&[]);
    let repo = repo(&sb.root, "clone", &[]);
    let want = sb.root.join(format!(
        ".claude/state/session-bus-{}.jsonl",
        path_hash(&git_top(&repo))
    ));
    assert_eq!(location::clone_legacy_file(&sb.env, &repo).unwrap(), want);
    let sub = repo.join("a/b");
    fs::create_dir_all(&sub).unwrap();
    let wt = sb.root.join("clone-wt");
    git(&repo, &["worktree", "add", "-q", wt.to_str().unwrap()]);
    for d in [&sub, &wt] {
        assert_eq!(
            location::clone_legacy_file(&sb.env, d).unwrap(),
            want,
            "{}",
            d.display()
        );
    }
}

#[test]
fn import_legacy_plan_and_apply() {
    let sb = sandbox(&[]);
    let cfg = sb.root.join("config/agent-bus/abusd.json");
    write(
        &cfg,
        r#"{"buses": ["x"], "listen": ["tls/127.0.0.1:7451"], "tls": {}, "poll_ms": 250}"#,
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&cfg, fs::Permissions::from_mode(0o640)).unwrap();
    }
    let clone = repo(&sb.root, "clone", &[(".agent-bus.yaml", "bus: x\n")]);
    let src = sb.root.join(format!(
        ".claude/state/session-bus-{}.jsonl",
        path_hash(&git_top(&clone))
    ));

    let p = legacy::plan(&sb.env, &clone, None, None).unwrap();
    assert!(p.change && p.source == src && p.bus == "x");
    // Planning writes nothing.
    assert!(!fs::read_to_string(&cfg).unwrap().contains("legacy_sources"));
    legacy::apply(&p).unwrap();
    assert!(
        !legacy::plan(&sb.env, &clone, None, None).unwrap().change,
        "twice is the same as once"
    );
    let doc: Value = serde_json::from_str(&fs::read_to_string(&cfg).unwrap()).unwrap();
    assert_eq!(doc["legacy_sources"], json!({"x": [src.to_string_lossy()]}));
    assert_eq!(doc["listen"], json!(["tls/127.0.0.1:7451"]));
    assert_eq!(doc["tls"], json!({}));
    assert_eq!(doc["poll_ms"], json!(250));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&cfg).unwrap().permissions().mode() & 0o777,
            0o640,
            "mode changed"
        );
    }

    // A second clone of the same bus adds a second source.
    let clone2 = repo(&sb.root, "clone2", &[(".agent-bus.yaml", "bus: x\n")]);
    legacy::apply(&legacy::plan(&sb.env, &clone2, None, None).unwrap()).unwrap();
    let doc: Value = serde_json::from_str(&fs::read_to_string(&cfg).unwrap()).unwrap();
    assert_eq!(doc["legacy_sources"]["x"].as_array().unwrap().len(), 2);

    // Refusals: a clone without a declared bus, and a bus abusd does not sync.
    let undeclared = repo(&sb.root, "plain", &[]);
    let err = legacy::plan(&sb.env, &undeclared, None, None)
        .unwrap_err()
        .to_string();
    assert!(err.contains("has not declared a bus"), "{err}");
    let other = repo(&sb.root, "other", &[(".agent-bus.yaml", "bus: y\n")]);
    let err = legacy::plan(&sb.env, &other, None, None)
        .unwrap_err()
        .to_string();
    assert!(err.contains("not in buses"), "{err}");
}

/// Regression: `bus_read` for a session with no cursor returned every event
/// in every namespace (200 events gave a 163 KB reply). A first read now
/// starts at the catch-up window, and every read is paged.
#[test]
fn bus_read_is_bounded_and_paged() {
    let sb = sandbox(&[("FOREMAIN_SESSION_ID", "reader")]);
    let repo = repo(&sb.root, "repo", &[(".agent-bus.yaml", "bus: big\n")]);
    let b = bus(&sb.env, "big");
    add_line(&b, "internal", "info", "w", "two days old", 48 * 3600, &[]);
    let pad = "p".repeat(100);
    for i in 0..200 {
        add_line(
            &b,
            "internal",
            "info",
            "w",
            &format!("event-{i:03} {pad}"),
            60,
            &[],
        );
    }
    let s = server(&sb.env, &repo);
    let first = s.read(json!({})).unwrap();
    let evs = first["events"].as_array().unwrap();
    assert_eq!(evs.len(), 50, "default limit");
    assert_eq!(first["more"], json!(true));
    assert!(
        first.to_string().len() < 40 * 1024,
        "{}",
        first.to_string().len()
    );
    assert!(!first.to_string().contains("two days old"));
    assert!(evs[0]["msg"].as_str().unwrap().starts_with("event-000"));

    // Paging reads every recent event exactly once.
    let mut seen = evs.len();
    let mut last = first;
    while last["more"] == json!(true) {
        last = s.read(json!({"limit": 500})).unwrap();
        let n = last["events"].as_array().unwrap().len();
        assert!(n <= 200 && n > 0, "{n}");
        seen += n;
    }
    assert_eq!(seen, 200);
    assert_eq!(
        s.read(json!({})).unwrap()["events"]
            .as_array()
            .unwrap()
            .len(),
        0
    );

    // An explicit since pages without moving the cursor.
    let p = s
        .read(json!({"ns": "internal", "since": 0, "limit": 10}))
        .unwrap();
    assert_eq!(p["events"].as_array().unwrap().len(), 10);
    assert_eq!(p["more"], json!(true));
    let next = p["cursors"]["internal"].as_u64().unwrap();
    let p2 = s
        .read(json!({"ns": "internal", "since": next, "limit": 1}))
        .unwrap();
    assert!(
        p2["events"][0]["msg"]
            .as_str()
            .unwrap()
            .starts_with("event-009")
    );
}
