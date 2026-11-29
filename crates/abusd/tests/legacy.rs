#![allow(clippy::too_many_lines)] // each test is one scenario, read top to bottom
//! Import of version 1 per-clone bus files into a named bus (docs/design.md
//! section 12), with two daemons on 127.0.0.1 and separate HOME and state
//! directories.

mod common;
use common::*;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::time::Duration;

fn v1(n: u32, msg: &str) -> String {
    format!(
        r#"{{"ts":"2026-11-12T12:{n:02}:00Z","level":"info","msg":"{msg}","owner":"o","host":"h","cwd":"/src/clone","branch":"main","session_id":"old-{n}"}}"#
    )
}

fn append_raw(p: &Path, s: &str) {
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    let mut f = OpenOptions::new()
        .create(true)
        .append(true)
        .open(p)
        .unwrap();
    f.write_all(s.as_bytes()).unwrap();
}

/// A version 1 line appended to a source appears once in the bus file and on
/// a second daemon; a line already in the bus is not imported again; a
/// restart does not import twice; a missing source is picked up when it
/// appears; rename rotation, truncation and partial lines are handled; the
/// source is never written to.
#[test]
fn legacy_source_import() {
    let pa = free_port();
    let mut a = Node::new("ga", "p1", "alpha");
    let mut b = Node::new("gb", "p1", "beta");
    a.set_trust(&[&a, &b]);
    b.set_trust(&[&a, &b]);
    let src = a.home.join(".claude/state/session-bus-0123456789ab.jsonl");
    let other_src = a.home.join(".claude/state/session-bus-ba9876543210.jsonl");
    let listen = format!("tcp/127.0.0.1:{pa}");
    a.set_config(&serde_json::json!({
        "buses": [BUS], "tls": false, "listen": [listen], "poll_ms": 50, "repair_seconds": 3600,
        "legacy_sources": {BUS: [src.display().to_string(), other_src.display().to_string()]}
    }));
    b.set_config(&serde_json::json!({"buses": [BUS], "tls": false, "connect": [listen], "poll_ms": 50, "repair_seconds": 3600}));
    let check = a.run_ok(&["check"]);
    assert!(
        check.contains("(absent; imported once it appears)"),
        "{check}"
    );

    // The sources do not exist when the daemon starts.
    a.start();
    b.start();
    assert!(
        a.log_text()
            .contains(&format!("importing legacy source {}", src.display()))
    );
    let mut written = String::new();
    let put = |p: &Path, s: &str, w: &mut String| {
        append_raw(p, s);
        if p == src {
            w.push_str(s);
        }
    };

    let l1 = v1(1, "first from the old tool");
    put(&src, &format!("{l1}\n"), &mut written);
    a.wait_for("internal", &l1, &b);
    b.wait_for("internal", &l1, &a);

    // A line already in the bus (written by abus or another source) is not
    // appended a second time.
    let l0 = v1(0, "already on the bus");
    a.append("internal", &l0);
    b.wait_for("internal", &l0, &a);
    put(&src, &format!("{l0}\n"), &mut written);
    put(&other_src, &format!("{l0}\n"), &mut written);
    let l2 = v1(2, "second");
    put(&src, &format!("{l2}\n"), &mut written);
    b.wait_for("internal", &l2, &a);

    // A partial line waits for its newline.
    let l3 = v1(3, "partial");
    let (head, tail) = l3.split_at(20);
    put(&src, head, &mut written);
    std::thread::sleep(Duration::from_millis(500));
    assert!(
        !a.content("internal").contains("partial"),
        "a partial line was imported"
    );
    put(&src, &format!("{tail}\n"), &mut written);
    b.wait_for("internal", &l3, &a);

    // Restart: the source is read from the start again, nothing is doubled.
    a.stop();
    a.start();
    let l4 = v1(4, "after restart");
    put(&src, &format!("{l4}\n"), &mut written);
    b.wait_for("internal", &l4, &a);
    std::thread::sleep(Duration::from_millis(500));

    // Version 1 rotation: the file is renamed and a new one starts. A line
    // written just before the rename is still imported, from the old file.
    let l5 = v1(5, "just before rotation");
    let l6 = v1(6, "first of the new month");
    put(&src, &format!("{l5}\n"), &mut written);
    let archived = src.with_file_name("session-bus-0123456789ab.jsonl-2026-10");
    fs::rename(&src, &archived).unwrap();
    let before_rotation = std::mem::take(&mut written);
    put(&src, &format!("{l6}\n"), &mut written);
    b.wait_for("internal", &l5, &a);
    b.wait_for("internal", &l6, &a);

    // Truncation in place restarts at the beginning.
    fs::write(&src, "").unwrap();
    written.clear();
    let l7 = v1(7, "after truncation");
    put(&src, &format!("{l7}\n"), &mut written);
    b.wait_for("internal", &l7, &a);

    std::thread::sleep(Duration::from_secs(1));
    let (ta, tb) = (a.content("internal"), b.content("internal"));
    for l in [&l0, &l1, &l2, &l3, &l4, &l5, &l6, &l7] {
        assert_eq!(
            count(&ta, l),
            1,
            "A holds {l} {} times\n{ta}",
            count(&ta, l)
        );
        assert_eq!(
            count(&tb, l),
            1,
            "B holds {l} {} times\n{tb}",
            count(&tb, l)
        );
    }
    // One way: the sources hold exactly what the test wrote.
    assert_eq!(fs::read_to_string(&archived).unwrap(), before_rotation);
    assert_eq!(fs::read_to_string(&src).unwrap(), written);
    assert_eq!(fs::read_to_string(&other_src).unwrap(), format!("{l0}\n"));
}

/// The daemon refuses a source for a bus it does not sync, a relative path,
/// and the bus's own internal file.
#[test]
fn legacy_source_refusals() {
    let a = Node::new("gr", "p1", "alpha");
    a.set_trust(&[&a]);
    for (cfg, want) in [
        (
            serde_json::json!({"buses": [BUS], "tls": false, "legacy_sources": {"other": ["/x.jsonl"]}}),
            "not in buses",
        ),
        (
            serde_json::json!({"buses": [BUS], "tls": false, "legacy_sources": {BUS: ["rel.jsonl"]}}),
            "absolute path",
        ),
        (
            serde_json::json!({"buses": [BUS], "tls": false, "legacy_sources": {BUS: [a.file("internal").display().to_string()]}}),
            "own internal file",
        ),
    ] {
        a.set_config(&cfg);
        let out = a.cmd().arg("run").output().unwrap();
        assert!(!out.status.success());
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains(want), "{err}");
    }
}
