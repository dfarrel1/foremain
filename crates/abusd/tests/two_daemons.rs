#![allow(clippy::too_many_lines)] // each test is one scenario, read top to bottom
//! Two or more abusd processes on one computer, each with its own HOME and
//! state directories, connected over Zenoh on 127.0.0.1.

mod common;
use common::*;
use std::fs;
use std::time::Duration;

/// Same party, two computers: publish both ways, version 1 lines included,
/// catch-up after the peer was down, no duplicates, untrusted signer dropped.
#[test]
fn internal_sync_between_two_daemons() {
    let pa = free_port();
    // Version 1 layout on: the internal file is the version 1 file, linked
    // from the new path (legacy: true in config.yaml).
    let mut a = Node::new_legacy("a", "p1", "alpha");
    let mut b = Node::new_legacy("b", "p1", "beta");
    let mut c = Node::new_legacy("c", "p1", "gamma");
    a.set_trust(&[&a, &b]);
    b.set_trust(&[&a, &b]);
    c.set_trust(&[&a, &b, &c]);
    let listen = format!("tcp/127.0.0.1:{pa}");
    a.set_config(&serde_json::json!({"buses": [BUS], "tls": false, "listen": [listen], "poll_ms": 50, "repair_seconds": 3600}));
    b.set_config(&serde_json::json!({"buses": [BUS], "tls": false, "connect": [listen], "poll_ms": 50, "repair_seconds": 3600}));
    c.set_config(&serde_json::json!({"buses": [BUS], "tls": false, "connect": [listen], "poll_ms": 50, "repair_seconds": 3600}));

    // A line written before either daemon runs is caught up at start.
    let early = v2(
        "01JCD4ZQ8N3W5X7Y9A2B4C6D80",
        "2026-11-11T14:00:00Z",
        "internal",
        "p1",
        "update",
        "early",
    );
    a.append("internal", &early);
    a.start();
    b.start();
    b.wait_for("internal", &early, &a);

    // Live publish A -> B with a version 2 line, and B -> A with a version 1 line.
    let l1 = v2(
        "01JCD4ZQ8N3W5X7Y9A2B4C6D81",
        "2026-11-11T14:01:00Z",
        "internal",
        "p1",
        "claim",
        "TO track x: claim",
    );
    a.append("internal", &l1);
    b.wait_for("internal", &l1, &a);
    let legacy = r#"{"ts":"2026-11-11T14:02:00Z","level":"warn","msg":"from work bus","owner":"o","session_id":"w"}"#;
    b.append("internal", legacy);
    a.wait_for("internal", legacy, &b);

    // B down: A keeps working; B catches up on restart.
    b.stop();
    let l2 = v2(
        "01JCD4ZQ8N3W5X7Y9A2B4C6D82",
        "2026-11-11T14:03:00Z",
        "internal",
        "p1",
        "issue",
        "while b was down 1",
    );
    let l3 = v2(
        "01JCD4ZQ8N3W5X7Y9A2B4C6D83",
        "2026-11-11T14:04:00Z",
        "internal",
        "p1",
        "sync",
        "while b was down 2",
    );
    a.append("internal", &l2);
    a.append("internal", &l3);
    b.start();
    b.wait_for("internal", &l2, &a);
    b.wait_for("internal", &l3, &a);

    // An event signed by a key A does not trust is dropped by A.
    c.start();
    let rogue = v2(
        "01JCD4ZQ8N3W5X7Y9A2B4C6D84",
        "2026-11-11T14:05:00Z",
        "internal",
        "p1",
        "update",
        "rogue",
    );
    c.append("internal", &rogue);
    let marker = v2(
        "01JCD4ZQ8N3W5X7Y9A2B4C6D85",
        "2026-11-11T14:06:00Z",
        "internal",
        "p1",
        "update",
        "after rogue",
    );
    b.append("internal", &marker);
    a.wait_for("internal", &marker, &b);
    wait_until(
        || a.log_text().contains("unknown signer"),
        "A to log the rogue drop",
        || a.log_text(),
    );
    assert_eq!(
        count(&a.content("internal"), &rogue),
        0,
        "untrusted event reached A"
    );

    // Both files hold every event once, and the same set.
    std::thread::sleep(Duration::from_millis(500));
    let (ta, tb) = (a.content("internal"), b.content("internal"));
    for l in [&early, &l1, &l2, &l3, &marker, &legacy.to_string()] {
        assert_eq!(count(&ta, l), 1, "A holds {l} {} times", count(&ta, l));
        assert_eq!(count(&tb, l), 1, "B holds {l} {} times", count(&tb, l));
    }
    let mut sa: Vec<&str> = ta.lines().collect();
    let mut sb: Vec<&str> = tb.lines().collect();
    sa.sort_unstable();
    sb.sort_unstable();
    assert_eq!(sa, sb, "A and B hold different sets");

    // The new path links to the version 1 file.
    let link = a
        .home
        .join("state/agent-bus/buses")
        .join(BUS)
        .join("internal.jsonl");
    assert_eq!(fs::read_link(&link).unwrap(), a.file("internal"));
}

/// Two parties linked for one shared space: shared events cross, internal
/// events do not.
#[test]
fn namespaces_on_the_wire() {
    let link_port = free_port();
    let mut a = Node::new("pa", "p1", "alpha");
    let mut p = Node::new("pp", "p2", "pi");
    a.set_trust(&[&a, &p]);
    p.set_trust(&[&a, &p]);
    let space = serde_json::json!({"joint": {"buses": [BUS], "parties": ["p1", "p2"]}});
    let link = format!("tcp/127.0.0.1:{link_port}");
    a.set_config(&serde_json::json!({
        "buses": [BUS], "tls": false, "listen": [format!("tcp/127.0.0.1:{}", free_port())], "spaces": space, "poll_ms": 50,
        "links": [{"party": "p2", "spaces": ["joint"], "listen": [link]}]
    }));
    p.set_config(&serde_json::json!({
        "buses": [BUS], "tls": false, "listen": [format!("tcp/127.0.0.1:{}", free_port())], "spaces": space, "poll_ms": 50,
        "links": [{"party": "p1", "spaces": ["joint"], "connect": [link]}]
    }));
    a.start();
    p.start();

    // A raw Zenoh peer on the link endpoint records every key it can see.
    let rt = tokio::runtime::Runtime::new().unwrap();
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let _sniffer = rt.block_on(async {
        let mut c = zenoh::Config::default();
        c.insert_json5("mode", "\"peer\"").unwrap();
        c.insert_json5("scouting/multicast/enabled", "false")
            .unwrap();
        c.insert_json5(
            "connect/endpoints",
            &serde_json::to_string(&[&link]).unwrap(),
        )
        .unwrap();
        let s = zenoh::open(c).await.unwrap();
        let seen = seen.clone();
        let sub = s
            .declare_subscriber("agentbus/**")
            .callback(move |sample| {
                seen.lock()
                    .unwrap()
                    .push(sample.key_expr().as_str().to_string());
            })
            .await
            .unwrap();
        (s, sub)
    });
    std::thread::sleep(Duration::from_millis(500));

    let secret = v2(
        "01JCD4ZQ8N3W5X7Y9A2B4C6D90",
        "2026-11-11T15:00:00Z",
        "internal",
        "p1",
        "update",
        "internal only",
    );
    a.append("internal", &secret);
    let s1 = v2(
        "01JCD4ZQ8N3W5X7Y9A2B4C6D91",
        "2026-11-11T15:01:00Z",
        "shared/joint",
        "p1",
        "sync",
        "joint head abc",
    );
    a.append("shared/joint", &s1);
    p.wait_for("shared/joint", &s1, &a);
    let s2 = v2(
        "01JCD4ZQ8N3W5X7Y9A2B4C6D92",
        "2026-11-11T15:02:00Z",
        "shared/joint",
        "p2",
        "issue",
        "p2 sees a defect",
    );
    p.append("shared/joint", &s2);
    a.wait_for("shared/joint", &s2, &p);

    // A line in the shared file that claims another party is not published.
    let lying = v2(
        "01JCD4ZQ8N3W5X7Y9A2B4C6D93",
        "2026-11-11T15:03:00Z",
        "shared/joint",
        "p1",
        "update",
        "p2 claims p1",
    );
    p.append("shared/joint", &lying);
    let after = v2(
        "01JCD4ZQ8N3W5X7Y9A2B4C6D94",
        "2026-11-11T15:04:00Z",
        "shared/joint",
        "p2",
        "update",
        "after lying",
    );
    p.append("shared/joint", &after);
    a.wait_for("shared/joint", &after, &p);

    std::thread::sleep(Duration::from_secs(1));
    let keys = seen.lock().unwrap().clone();
    assert!(
        keys.iter().any(|k| k == "agentbus/v1/shared/joint/b/sync"),
        "sniffer saw no shared key: {keys:?}"
    );
    assert!(
        keys.iter()
            .all(|k| k.starts_with("agentbus/v1/shared/joint/")),
        "a non-shared key was on the link: {keys:?}"
    );
    assert!(
        p.log_text()
            .contains("not publishing 01JCD4ZQ8N3W5X7Y9A2B4C6D93"),
        "P did not refuse the mislabeled line"
    );
    assert!(
        !p.content("internal").contains("internal only"),
        "internal event crossed to the other party"
    );
    assert!(
        !a.content("shared/joint").contains("p2 claims p1"),
        "mislabeled shared event crossed"
    );
    assert!(
        !a.content("internal").contains("joint head") && !p.content("internal").contains("p2 sees"),
        "shared event in an internal file"
    );
}

/// An event older than the catch-up window that one computer published while
/// the other was down is recovered by the daily-digest repair, and only by it.
#[test]
fn repair_recovers_what_catch_up_misses() {
    let now = i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs(),
    )
    .unwrap();
    let pa = free_port();
    let mut a = Node::new("ra", "p1", "alpha");
    let mut b = Node::new("rb", "p1", "beta");
    a.set_trust(&[&a, &b]);
    b.set_trust(&[&a, &b]);
    let listen = format!("tcp/127.0.0.1:{pa}");
    let cfg = |repair: u64, role: &str| {
        if role == "a" {
            serde_json::json!({"buses": [BUS], "tls": false, "listen": [listen], "poll_ms": 50, "repair_seconds": repair})
        } else {
            serde_json::json!({"buses": [BUS], "tls": false, "connect": [listen], "poll_ms": 50, "repair_seconds": 3600})
        }
    };
    let recent = v2(
        "01JCD4ZQ8N3W5X7Y9A2B4C6DA0",
        &ts_at(now),
        "internal",
        "p1",
        "update",
        "recent on a",
    );
    let old = v2(
        "01JCD4ZQ8N3W5X7Y9A2B4C6DA1",
        &ts_at(now - 3 * 86400),
        "internal",
        "p1",
        "update",
        "old on b",
    );
    a.append("internal", &recent);
    b.append("internal", &old);

    // B starts alone, so its live publish of the old event reaches nobody.
    b.set_config(&cfg(3600, "b"));
    b.start();
    std::thread::sleep(Duration::from_millis(500));

    // Control: A without repair. Catch-up asks for events since its newest
    // ts minus 24 hours, so the 3-day-old event is not fetched.
    a.set_config(&cfg(3600, "a"));
    a.start();
    b.wait_for("internal", &recent, &a);
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(
        count(&a.content("internal"), &old),
        0,
        "catch-up fetched an event outside its window"
    );

    // With repair every second, A finds the differing day and fetches it.
    a.stop();
    a.set_config(&cfg(1, "a"));
    a.start();
    a.wait_for("internal", &old, &b);
    assert_eq!(count(&a.content("internal"), &old), 1);
    assert_eq!(count(&a.content("internal"), &recent), 1);
}

/// Agent-bus #11: a backlog far larger than one page crosses whole, each
/// event once, because catch-up asks page after page.
#[test]
fn large_backlog_crosses_in_pages() {
    const N: usize = 1_000;
    let pa = free_port();
    let mut a = Node::new("a", "p1", "alpha");
    let mut b = Node::new("b", "p1", "beta");
    a.set_trust(&[&a, &b]);
    b.set_trust(&[&a, &b]);
    let listen = format!("tcp/127.0.0.1:{pa}");
    a.set_config(&serde_json::json!({"buses": [BUS], "tls": false, "listen": [listen], "poll_ms": 50, "repair_seconds": 3600}));
    b.set_config(&serde_json::json!({"buses": [BUS], "tls": false, "connect": [listen], "poll_ms": 50, "repair_seconds": 3600}));
    let now = now_secs();
    let lines: Vec<String> = (0..N)
        .map(|i| {
            let l = v2(
                &backlog_id(i),
                &ts_at(now - 3600 + i64::try_from(i).unwrap()),
                "internal",
                "p1",
                "update",
                &format!("backlog {i}"),
            );
            a.append("internal", &l);
            l
        })
        .collect();
    a.start();
    b.start();
    let all_there = || {
        let t = b.content("internal");
        let have: std::collections::HashSet<&str> = t.lines().collect();
        lines.iter().all(|l| have.contains(l.as_str()))
    };
    wait_until(all_there, "B to receive the whole backlog", || b.log_text());
    let tb = b.content("internal");
    assert_eq!(
        tb.lines().filter(|l| l.contains("backlog ")).count(),
        N,
        "an event arrived twice"
    );
}

/// Agent-bus #12: each daemon records the canaries it hears from the other
/// in its health file, and a dialing daemon that hears nothing for
/// `stale_seconds` exits non-zero with the reason, to be restarted by its
/// service manager and redial.
#[test]
fn canary_health_and_watchdog() {
    let pa = free_port();
    let mut a = Node::new("a", "p1", "alpha");
    let mut b = Node::new("b", "p1", "beta");
    a.set_trust(&[&a, &b]);
    b.set_trust(&[&a, &b]);
    let listen = format!("tcp/127.0.0.1:{pa}");
    let common = serde_json::json!({"buses": [BUS], "tls": false, "poll_ms": 50, "repair_seconds": 3600, "canary_seconds": 1, "stale_seconds": 4});
    let mut ca = common.clone();
    ca["listen"] = serde_json::json!([listen]);
    let mut cb = common;
    cb["connect"] = serde_json::json!([listen]);
    a.set_config(&ca);
    b.set_config(&cb);
    a.start();
    b.start();
    let heard = |n: &Node, peer: &str| {
        n.health(BUS).is_some_and(|h| {
            h["peers"][peer]["last_canary"].as_i64().is_some()
                && h["peers"][peer]["drift"].is_null()
        })
    };
    wait_until(
        || heard(&a, "beta") && heard(&b, "alpha"),
        "both to hear each other's canary",
        || format!("{}\n{}", a.log_text(), b.log_text()),
    );
    // Two-way evidence: each reports, beside its canary, when it last
    // received from the other, so each knows its own outgoing direction.
    let heard_me = |n: &Node, peer: &str| {
        n.health(BUS).is_some_and(|h| {
            h["schema"] == 2
                && h["peers"][peer]["reports_heard"] == true
                && h["peers"][peer]["heard_me"].as_i64().is_some()
        })
    };
    wait_until(
        || heard_me(&a, "beta") && heard_me(&b, "alpha"),
        "both to learn the other receives them",
        || format!("{:?}\n{:?}", a.health(BUS), b.health(BUS)),
    );

    // The listener goes away: the dialer's watchdog fires and it exits non-zero.
    a.stop();
    let t0 = std::time::Instant::now();
    while b.exited().is_none() {
        assert!(
            t0.elapsed() < Duration::from_secs(30),
            "the dialer did not exit on a stale canary\n{}",
            b.log_text()
        );
        std::thread::sleep(Duration::from_millis(200));
    }
    assert!(!b.exited().unwrap().success());
    assert!(
        b.log_text().contains("watchdog: nothing from alpha"),
        "{}",
        b.log_text()
    );
}

/// Agent-bus #13 and #14: while a lane is stale, abusd copies the internal
/// file's missing lines both ways over ssh (`fallback_ssh`), only lines the
/// live path accepts, and logs what it did. The stand-in ssh runs the
/// remote command in a directory that plays the other computer's home.
#[test]
fn stale_lane_syncs_over_ssh_both_ways() {
    let dead = free_port();
    let a = Node::new("a", "p1", "alpha");
    let mut b = Node::new("b", "p1", "beta");
    b.set_trust(&[&a, &b]);
    let remote = b.home.join("other-computer");
    let rfile = remote.join(format!(".local/state/agent-bus/buses/{BUS}/internal.jsonl"));
    fs::create_dir_all(rfile.parent().unwrap()).unwrap();
    let now = now_secs();
    let theirs = v2(
        "01JCD4ZQ8N3W5X7Y9A2B4C7D01",
        &ts_at(now - 60),
        "internal",
        "p1",
        "update",
        "from the other computer",
    );
    let refused = format!(
        r#"{{"ts":"{}","level":"shout","msg":"refused level","owner":"o"}}"#,
        ts_at(now - 60)
    );
    fs::write(&rfile, format!("{theirs}\n{refused}\n")).unwrap();
    let mine = v2(
        "01JCD4ZQ8N3W5X7Y9A2B4C7D02",
        &ts_at(now - 30),
        "internal",
        "p1",
        "update",
        "from beta",
    );
    b.append("internal", &mine);
    let fake = b.home.join("fake-ssh");
    fs::write(
        &fake,
        format!(
            "#!/bin/sh\nwhile [ \"$1\" = -o ]; do shift 2; done\necho \"$1\" >> {}\nshift\ncd '{}' && exec sh -c \"$1\"\n",
            b.home.join("ssh-hosts").display(),
            remote.display()
        ),
    )
    .unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
    }
    b.env
        .push(("FOREMAIN_SSH".into(), fake.display().to_string()));
    b.set_config(&serde_json::json!({
        "buses": [BUS], "tls": false, "connect": [format!("tcp/127.0.0.1:{dead}")], "poll_ms": 50,
        "repair_seconds": 3600, "canary_seconds": 1, "stale_seconds": 2, "degraded_seconds": 2,
        "fallback_ssh": {"host": "other-computer"}
    }));
    b.start();
    b.wait_for("internal", &theirs, &a);
    wait_until(
        || {
            fs::read_to_string(&rfile)
                .unwrap_or_default()
                .contains("from beta")
        },
        "beta's line on the other computer",
        || b.log_text(),
    );
    wait_until(
        || {
            b.log_text()
                .contains("abusd: fallback: sync-ssh b other-computer: pulled 1, pushed 1")
        },
        "the fallback result in the log",
        || b.log_text(),
    );
    assert!(!b.content("internal").contains("refused level"));
    assert!(
        fs::read_to_string(b.home.join("ssh-hosts"))
            .unwrap()
            .contains("other-computer")
    );
    b.stop();
}

fn backlog_id(i: usize) -> String {
    const B32: &[u8] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let suffix: String = (0..4)
        .rev()
        .map(|k| B32[(i >> (5 * k)) & 31] as char)
        .collect();
    format!("01JCD4ZQ8N3W5X7Y9A2B4C{suffix}")
}

fn now_secs() -> i64 {
    i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs(),
    )
    .unwrap()
}
