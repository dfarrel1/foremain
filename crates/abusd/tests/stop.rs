//! Stopping abusd the way a service manager does: SIGTERM. The daemon exits
//! 0 within seconds and leaves every file it writes whole, even while lines
//! are still arriving. The other tests stop it with SIGKILL.

mod common;
use common::*;
use std::fs;
use std::path::Path;
use std::time::Duration;

/// Every file under `dir`, recursively.
fn files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            files(&p, out);
        } else {
            out.push(p);
        }
    }
}

/// What is not whole under `home`: a temporary file left behind, a JSON
/// Lines file whose last line has no newline, a line or a JSON file that
/// does not parse.
fn broken(home: &Path) -> Vec<String> {
    let mut all = Vec::new();
    files(home, &mut all);
    let mut bad = Vec::new();
    for p in all {
        let name = p.file_name().unwrap_or_default().to_string_lossy();
        if name.ends_with(".tmp") || name.contains(".tmp.") {
            bad.push(format!("{}: temporary file left behind", p.display()));
            continue;
        }
        let Ok(text) = fs::read_to_string(&p) else {
            continue;
        };
        if name.ends_with(".jsonl") {
            if !text.is_empty() && !text.ends_with('\n') {
                bad.push(format!("{}: last line cut off", p.display()));
            }
            for l in text.lines().filter(|l| !l.trim().is_empty()) {
                if serde_json::from_str::<serde_json::Value>(l).is_err() {
                    bad.push(format!("{}: line does not parse: {l}", p.display()));
                }
            }
        } else if name.ends_with(".json")
            && serde_json::from_str::<serde_json::Value>(&text).is_err()
        {
            bad.push(format!("{}: does not parse", p.display()));
        }
    }
    bad
}

#[test]
fn sigterm_exits_0_and_leaves_every_file_whole() {
    let pa = free_port();
    let mut a = Node::new("stop-a", "p1", "alpha");
    let mut b = Node::new("stop-b", "p1", "beta");
    a.set_trust(&[&a, &b]);
    b.set_trust(&[&a, &b]);
    let listen = format!("tcp/127.0.0.1:{pa}");
    a.set_config(&serde_json::json!({"buses": [BUS], "tls": false, "listen": [listen], "poll_ms": 50, "repair_seconds": 3600}));
    b.set_config(&serde_json::json!({"buses": [BUS], "tls": false, "connect": [listen], "poll_ms": 50, "repair_seconds": 3600}));
    a.start();
    b.start();
    let first = v2(
        "01JCD4ZQ8N3W5X7Y9A2B4C6E00",
        "2026-11-11T14:00:00Z",
        "internal",
        "p1",
        "update",
        "first",
    );
    a.append("internal", &first);
    b.wait_for("internal", &first, &a);

    // Stop the receiver while lines are still on their way to it.
    for i in 1..40 {
        a.append(
            "internal",
            &v2(
                &format!("01JCD4ZQ8N3W5X7Y9A2B4C6E{i:02}"),
                "2026-11-11T14:01:00Z",
                "internal",
                "p1",
                "update",
                &format!("line {i}"),
            ),
        );
    }
    for (name, node) in [("receiver", &mut b), ("sender", &mut a)] {
        let status = node.terminate(Duration::from_secs(10));
        let log = node.log_text();
        assert!(
            status.is_some_and(|s| s.success()),
            "{name}: SIGTERM gave {status:?}, want exit 0 within 10 s\n{log}"
        );
        assert!(!log.contains("panicked"), "{name}:\n{log}");
        let bad = broken(&node.home);
        assert!(bad.is_empty(), "{name}: {bad:#?}");
    }
}
