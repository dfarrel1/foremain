#![allow(clippy::too_many_lines)] // each test is one scenario, read top to bottom
//! Wire compatibility with the agent-bus daemon: one foremain abusd and one
//! agent-bus abusd on 127.0.0.1, linked over mutual TLS with certificates
//! from one party authority, each signing with its own machine key.
//!
//! The agent-bus binary comes from `ABUSD_LEGACY` (build it with
//! `cargo build --release` in agent-bus's daemon directory). Without it the
//! tests say so and pass: this is a gate run by hand, not a CI test.

mod common;
use common::*;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// More than two pages (a page is 200 envelopes), so the catch-up must page.
const BACKLOG: usize = 450;

fn legacy_bin() -> Option<PathBuf> {
    match std::env::var_os("ABUSD_LEGACY") {
        Some(p) if !p.is_empty() => {
            let p = PathBuf::from(p);
            assert!(p.is_file(), "ABUSD_LEGACY={} is not a file", p.display());
            Some(p)
        }
        _ => {
            eprintln!(
                "wire_compat: ABUSD_LEGACY is not set; skipped. Set it to an agent-bus abusd binary to run."
            );
            None
        }
    }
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

/// A ULID-shaped ID unique per (side, n).
fn id(side: usize, n: usize) -> String {
    const B32: &[u8] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let suffix: String = (0..4)
        .rev()
        .map(|k| B32[(n >> (5 * k)) & 31] as char)
        .collect();
    format!("01JCD4ZQ8N3W5X7Y9A2B4{side}{suffix}")
}

/// Lines dated an hour back, three per second so equal timestamps span the
/// page edges.
fn backlog(side: usize, who: &str, t0: i64) -> Vec<String> {
    (0..BACKLOG)
        .map(|n| {
            let ts = ts_at(t0 + i64::try_from(n / 3).unwrap());
            v2(
                &id(side, n),
                &ts,
                "internal",
                "p1",
                "update",
                &format!("{who} backlog {n}"),
            )
        })
        .collect()
}

/// The key ID this node signs with (its trust.json entry).
fn key_id(n: &Node) -> String {
    n.trust_entry()
        .as_object()
        .unwrap()
        .keys()
        .next()
        .unwrap()
        .clone()
}

/// Waits until the daemon has signed `n` envelopes of its own.
fn wait_signed(node: &Node, kid: &str, n: usize) {
    wait_until(
        || {
            node.envelopes("internal")
                .iter()
                .filter(|e| e["signer"] == kid)
                .count()
                >= n
        },
        &format!("{} to sign its backlog", node.home.display()),
        || node.log_text(),
    );
}

/// Waits up to `within` until `to` holds every line of `lines`; on the
/// deadline, fails naming the lines still missing and both logs.
fn wait_all(to: &Node, lines: &[String], from: &Node, what: &str, within: Duration) -> Duration {
    let missing = || -> Vec<String> {
        let text = to.content("internal");
        let have: std::collections::HashSet<&str> = text.lines().collect();
        lines
            .iter()
            .filter(|l| !have.contains(l.as_str()))
            .cloned()
            .collect()
    };
    let start = Instant::now();
    while start.elapsed() < within {
        if missing().is_empty() {
            return start.elapsed();
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let m = missing();
    panic!(
        "timed out after {within:?} waiting for {what}: {} of {} missing, first: {:?}\n--- receiver log\n{}\n--- sender log\n{}",
        m.len(),
        lines.len(),
        m.iter().take(5).collect::<Vec<_>>(),
        to.log_text(),
        from.log_text()
    );
}

/// `ABUSD_LEGACY_REPAIR_SECONDS`: the agent-bus daemon's repair interval
/// for this run. Unset, it repairs hourly (outside the test's time), so
/// only catch-up can carry the backlog.
fn legacy_repair_seconds() -> Option<u64> {
    let v = std::env::var("ABUSD_LEGACY_REPAIR_SECONDS").ok()?;
    Some(
        v.parse()
            .unwrap_or_else(|_| panic!("ABUSD_LEGACY_REPAIR_SECONDS={v} is not a number")),
    )
}

/// `foremain_listens`: which side holds the tls/ listen endpoint.
/// `foremain_ids_first`: whether the foremain backlog's IDs sort before the
/// agent-bus backlog's at equal timestamps, which decides whose receiver
/// meets a page edge where the other side's envelope sorts just below one of
/// its own.
fn wire_compat(foremain_listens: bool, foremain_ids_first: bool) {
    let Some(bin) = legacy_bin() else { return };
    let started = Instant::now();
    let port = free_port();
    let ep = format!("tls/127.0.0.1:{port}");
    let mut f = Node::new("wf", "p1", "laptop");
    let mut l = Node::with_binary("wl", "p1", "desktop", bin);

    // One party authority on the foremain node issues both machine
    // certificates: the agent-bus node requests, foremain signs, agent-bus
    // installs.
    f.make_ca();
    f.issue(&f);
    f.issue(&l);
    f.set_trust(&[&f, &l]);
    l.set_trust(&[&f, &l]);
    for (n, listens) in [(&f, foremain_listens), (&l, !foremain_listens)] {
        let mut cfg =
            serde_json::json!({"buses": [BUS], "tls": {}, "poll_ms": 50, "repair_seconds": 3600});
        cfg[if listens { "listen" } else { "connect" }] = serde_json::json!([ep]);
        if n.home == l.home
            && let Some(r) = legacy_repair_seconds()
        {
            cfg["repair_seconds"] = r.into();
        }
        n.set_config(&cfg);
        let check = n.run_ok(&["check"]);
        assert!(!check.contains("not encrypted"), "{check}");
    }
    let (fk, lk) = (key_id(&f), key_id(&l));
    assert_ne!(fk, lk);

    // Backlogs that predate the link: each daemon signs its own while the
    // other is down, then stops.
    let t0 = now_secs() - 3600;
    let (sf, sl) = if foremain_ids_first { (1, 2) } else { (2, 1) };
    let back_f = backlog(sf, "foremain", t0);
    let back_l = backlog(sl, "agent-bus", t0);
    for (n, lines, kid) in [(&mut f, &back_f, &fk), (&mut l, &back_l, &lk)] {
        for line in lines {
            n.append("internal", line);
        }
        n.start();
        wait_signed(n, kid, BACKLOG);
        n.stop();
    }

    // Link: the listener first, then the dialer.
    if foremain_listens {
        f.start();
        l.start();
    } else {
        l.start();
        f.start();
    }
    let linked = Instant::now();

    // Backlogs cross both ways (paged catch-up).
    // The foremain backlog on agent-bus. Unmodified agent-bus misses the
    // envelopes at catch-up page edges where the foremain ID sorts just below
    // one of its own (its query is answered by its own queryable too, and it
    // pages from the largest key). With ABUSD_LEGACY_REPAIR_SECONDS set, its
    // first repair, one interval after it started, must fill them: all 450
    // within the interval plus 10 s for the repair's own queries.
    wait_all(&f, &back_l, &l, "the agent-bus backlog on foremain", WAIT);
    let legacy_within = legacy_repair_seconds().map_or(WAIT, |r| {
        Duration::from_secs(r + 10).saturating_sub(linked.elapsed())
    });
    wait_all(
        &l,
        &back_f,
        &f,
        "the foremain backlog on agent-bus",
        legacy_within,
    );
    let backlog_secs = linked.elapsed().as_secs_f64();

    // Live events both ways.
    let now = now_secs();
    let live_f = v2(
        &id(3, 1),
        &ts_at(now),
        "internal",
        "p1",
        "update",
        "live from foremain",
    );
    let live_l = v2(
        &id(4, 1),
        &ts_at(now),
        "internal",
        "p1",
        "update",
        "live from agent-bus",
    );
    let t_live = Instant::now();
    f.append("internal", &live_f);
    l.wait_for("internal", &live_f, &f);
    let f_to_l = t_live.elapsed();
    let t_live = Instant::now();
    l.append("internal", &live_l);
    f.wait_for("internal", &live_l, &l);
    let l_to_f = t_live.elapsed();

    // Settle, then: every line exactly once on both sides, every received
    // envelope signed by the other side's key, nothing of ours dropped.
    std::thread::sleep(Duration::from_secs(3));
    let (tf, tl) = (f.content("internal"), l.content("internal"));
    let all: Vec<&String> = back_f
        .iter()
        .chain(&back_l)
        .chain([&live_f, &live_l])
        .collect();
    for line in &all {
        assert_eq!(
            count(&tf, line),
            1,
            "foremain holds {line} {} times",
            count(&tf, line)
        );
        assert_eq!(
            count(&tl, line),
            1,
            "agent-bus holds {line} {} times",
            count(&tl, line)
        );
    }
    let signer_of = |n: &Node| {
        n.envelopes("internal")
            .into_iter()
            .map(|e| {
                (
                    e["id"].as_str().unwrap_or_default().to_string(),
                    e["signer"].as_str().unwrap_or_default().to_string(),
                )
            })
            .collect::<std::collections::HashMap<_, _>>()
    };
    let (on_f, on_l) = (signer_of(&f), signer_of(&l));
    for n in 0..BACKLOG {
        assert_eq!(
            on_f.get(&id(sl, n)),
            Some(&lk),
            "foremain: signer of agent-bus line {n}"
        );
        assert_eq!(
            on_l.get(&id(sf, n)),
            Some(&fk),
            "agent-bus: signer of foremain line {n}"
        );
    }
    assert_eq!(on_f.get(&id(4, 1)), Some(&lk));
    assert_eq!(on_l.get(&id(3, 1)), Some(&fk));
    for (who, log) in [("foremain", f.log_text()), ("agent-bus", l.log_text())] {
        let drops: Vec<&str> = log
            .lines()
            .filter(|x| x.contains(": dropped 01JCD4ZQ"))
            .collect();
        assert!(
            drops.is_empty(),
            "{who} dropped test events:\n{}",
            drops.join("\n")
        );
        assert!(!log.contains("not encrypted"), "{who}:\n{log}");
    }

    eprintln!(
        "wire_compat (foremain {}, foremain IDs {}): backlog {BACKLOG}+{BACKLOG} crossed in \
         {backlog_secs:.1}s; live foremain->agent-bus {f_to_l:?}, agent-bus->foremain {l_to_f:?}; \
         total {:.1}s",
        if foremain_listens { "listens" } else { "dials" },
        if foremain_ids_first {
            "first"
        } else {
            "second"
        },
        started.elapsed().as_secs_f64()
    );
    for (who, n) in [("foremain", &f), ("agent-bus", &l)] {
        let log = n.log_text();
        let other: Vec<&str> = log
            .lines()
            .filter(|x| x.contains("dropped"))
            .take(5)
            .collect();
        if !other.is_empty() {
            eprintln!(
                "wire_compat: {who} log drop lines (first 5):\n{}",
                other.join("\n")
            );
        }
    }
}

#[test]
fn foremain_listens_agent_bus_dials() {
    wire_compat(true, true);
}

#[test]
fn agent_bus_listens_foremain_dials() {
    wire_compat(false, false);
}
