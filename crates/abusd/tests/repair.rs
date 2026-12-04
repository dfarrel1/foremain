#![allow(clippy::too_many_lines)] // each test is one scenario, read top to bottom
//! The repair ladder and the reconnect fix, with two abusd processes on one
//! computer: the 4 Dec 2026 outage (one direction stops, the other keeps
//! delivering), and the catch-up that re-sent a whole day on every
//! reconnect.

mod common;
use common::*;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A TCP proxy between a dialing daemon and a listening one that can stop
/// carrying one direction of the connections open now: it stops reading
/// what the dialer sends, so the bytes wait in the socket, as they did in
/// the workhorse's on 4 Dec. Connections opened later are carried whole.
struct Proxy {
    port: u16,
    frozen: Arc<Mutex<Vec<Arc<AtomicBool>>>>,
}

impl Proxy {
    fn start(target: u16) -> Proxy {
        let port = free_port();
        let listener = TcpListener::bind(("127.0.0.1", port)).unwrap();
        let frozen: Arc<Mutex<Vec<Arc<AtomicBool>>>> = Arc::default();
        let f = frozen.clone();
        std::thread::spawn(move || {
            for client in listener.incoming().flatten() {
                let Ok(server) = TcpStream::connect(("127.0.0.1", target)) else {
                    continue;
                };
                let stop = Arc::new(AtomicBool::new(false));
                f.lock().unwrap().push(stop.clone());
                let (c2, s2) = (client.try_clone().unwrap(), server.try_clone().unwrap());
                std::thread::spawn(move || pump(client, server, Some(&stop)));
                std::thread::spawn(move || pump(s2, c2, None));
            }
        });
        Proxy { port, frozen }
    }

    /// Stops carrying dialer -> listener on every connection open now.
    fn freeze_upstream(&self) {
        for s in self.frozen.lock().unwrap().iter() {
            s.store(true, Ordering::SeqCst);
        }
    }
}

fn pump(mut from: TcpStream, mut to: TcpStream, stop: Option<&AtomicBool>) {
    let mut buf = [0u8; 16 * 1024];
    loop {
        if stop.as_ref().is_some_and(|s| s.load(Ordering::SeqCst)) {
            // Hold the connection open and read nothing more.
            std::thread::sleep(Duration::from_millis(200));
            continue;
        }
        match from.read(&mut buf) {
            Ok(0) | Err(_) => {
                let _ = to.shutdown(std::net::Shutdown::Both);
                return;
            }
            // A read that was waiting when the direction froze is held,
            // never forwarded.
            Ok(_) if stop.as_ref().is_some_and(|s| s.load(Ordering::SeqCst)) => {}
            Ok(n) => {
                if to.write_all(&buf[..n]).is_err() {
                    return;
                }
            }
        }
    }
}

/// Restarts any daemon that exited, the way launchd and systemd do, until
/// `ok` holds or `limit` passes. Returns how many restarts each needed.
fn supervise(
    nodes: &mut [&mut Node],
    limit: Duration,
    mut ok: impl FnMut(&[&mut Node]) -> bool,
) -> Vec<usize> {
    let start = Instant::now();
    let mut restarts = vec![0; nodes.len()];
    while start.elapsed() < limit {
        for (i, n) in nodes.iter_mut().enumerate() {
            if let Some(status) = n.exited() {
                assert!(!status.success(), "a repair exit must be non-zero");
                restarts[i] += 1;
                n.start();
            }
        }
        if ok(nodes) {
            return restarts;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    panic!(
        "not repaired within {limit:?}\n--- {}\n{}\n--- {}\n{}",
        nodes[0].home.display(),
        nodes[0].log_text(),
        nodes[1].home.display(),
        nodes[1].log_text()
    );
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

fn id(n: usize) -> String {
    const B32: &[u8] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let suffix: String = (0..4)
        .rev()
        .map(|k| B32[(n >> (5 * k)) & 31] as char)
        .collect();
    format!("01JCD4ZQ8N3W5X7Y9A2B4C{suffix}")
}

fn link_lines(n: &Node) -> Vec<String> {
    n.content("internal")
        .lines()
        .filter(|l| l.contains(r#""topic":"link""#))
        .map(ToString::to_string)
        .collect()
}

/// The 4 Dec outage: the laptop (dialer) to the workhorse (listener) stops
/// delivering while the workhorse to the laptop keeps working. Detection
/// and repair must come within 5 minutes (here with short limits, so well
/// inside), with no event lost or doubled:
/// - the workhorse sees nothing from the laptop and says so on the bus, on
///   the direction that still works, so the laptop's sessions learn it;
/// - the laptop learns from the workhorse's own report that its events do
///   not arrive, and redials (exits non-zero; the supervisor restarts it);
/// - after the repair every event the laptop wrote during the outage is on
///   the workhorse, once, and both directions deliver.
#[test]
fn one_direction_stalled_is_detected_and_repaired() {
    let wport = free_port();
    let mut work = Node::new("workhorse", "p1", "workhorse");
    let mut lap = Node::new("laptop", "p1", "laptop");
    work.set_trust(&[&work, &lap]);
    lap.set_trust(&[&work, &lap]);
    let proxy = Proxy::start(wport);
    let limits = serde_json::json!({"buses": [BUS], "tls": false, "poll_ms": 50, "repair_seconds": 3600,
        "canary_seconds": 1, "degraded_seconds": 5, "stale_seconds": 600, "stall_seconds": 600});
    let mut cw = limits.clone();
    cw["listen"] = serde_json::json!([format!("tcp/127.0.0.1:{wport}")]);
    let mut cl = limits;
    cl["connect"] = serde_json::json!([format!("tcp/127.0.0.1:{}", proxy.port)]);
    work.set_config(&cw);
    lap.set_config(&cl);
    work.start();
    lap.start();
    let before = v2(
        &id(1),
        &ts_at(now_secs()),
        "internal",
        "p1",
        "update",
        "before the outage",
    );
    lap.append("internal", &before);
    work.wait_for("internal", &before, &lap);
    wait_until(
        || {
            lap.health(BUS)
                .is_some_and(|h| h["peers"]["workhorse"]["heard_me"].is_i64())
        },
        "the laptop to learn the workhorse receives it",
        || lap.log_text(),
    );

    let t0 = Instant::now();
    proxy.freeze_upstream();
    let during: Vec<String> = (2..12)
        .map(|i| {
            let l = v2(
                &id(i),
                &ts_at(now_secs()),
                "internal",
                "p1",
                "update",
                &format!("during the outage {i}"),
            );
            lap.append("internal", &l);
            l
        })
        .collect();
    // The workhorse's events still reach the laptop meanwhile.
    let from_work = v2(
        &id(40),
        &ts_at(now_secs()),
        "internal",
        "p1",
        "update",
        "workhorse to laptop still works",
    );
    work.append("internal", &from_work);
    lap.wait_for("internal", &from_work, &work);

    let mut nodes = [&mut work, &mut lap];
    let restarts = supervise(&mut nodes, Duration::from_secs(240), |n| {
        let w = n[0].content("internal");
        during.iter().all(|l| w.lines().any(|x| x == l))
    });
    let took = t0.elapsed();
    assert!(took < Duration::from_secs(300), "repair took {took:?}");
    let [work, lap] = nodes;
    assert!(
        restarts.iter().sum::<usize>() >= 1,
        "the outage was repaired without a restart step: {restarts:?}"
    );

    // Detection, posted on the direction that still worked: the workhorse's
    // "nothing from laptop" line reached the laptop.
    wait_until(
        || {
            link_lines(lap)
                .iter()
                .any(|l| l.contains("abusd workhorse: link degraded: laptop to workhorse"))
        },
        "the workhorse's degraded line on the laptop",
        || format!("{:#?}\n{}", link_lines(lap), work.log_text()),
    );
    // The laptop's own repair step is on the bus and reached the workhorse.
    let repaired = |n: &Node| {
        link_lines(n).iter().any(|l| {
            l.contains("abusd laptop: repair redial: workhorse reports it has received nothing from laptop")
                || l.contains("abusd workhorse: repair drop-session: nothing from laptop")
        })
    };
    wait_until(
        || repaired(work) && repaired(lap),
        "the repair line on both computers",
        || format!("{:#?}\n{:#?}", link_lines(work), link_lines(lap)),
    );

    // No event lost or doubled, both ways.
    std::thread::sleep(Duration::from_secs(2));
    let (w, l) = (work.content("internal"), lap.content("internal"));
    for e in during.iter().chain([&before, &from_work]) {
        assert_eq!(
            count(&w, e),
            1,
            "workhorse holds {e} {} times",
            count(&w, e)
        );
        assert_eq!(count(&l, e), 1, "laptop holds {e} {} times", count(&l, e));
    }
    // And the link is live again in both directions.
    wait_until(
        || {
            let ok = |h: Option<serde_json::Value>, peer: &str| {
                h.is_some_and(|h| {
                    let p = &h["peers"][peer];
                    let now = now_secs();
                    p["heard_me"].as_i64().is_some_and(|t| now - t < 5)
                        && p["last_canary"].as_i64().is_some_and(|t| now - t < 5)
                })
            };
            ok(work.health(BUS), "laptop") && ok(lap.health(BUS), "workhorse")
        },
        "both directions live again",
        || format!("{:?}\n{:?}", work.health(BUS), lap.health(BUS)),
    );
    wait_until(
        || link_lines(lap).iter().any(|l| l.contains("link healed")),
        "the healed line",
        || lap.log_text(),
    );
}

/// The reconnect churn: every reconnect asked the other computer for the
/// whole last day (2,000 to 12,000 envelopes on 4 Dec), the link dropped
/// under that burst, and the next reconnect asked again. A computer that
/// was in sync now asks only for the time since it last heard the other,
/// after a reconnect and after a restart.
#[test]
fn a_reconnect_asks_only_for_what_it_missed() {
    const N: usize = 2_000;
    let pa = free_port();
    let mut a = Node::new("a", "p1", "alpha");
    let mut b = Node::new("b", "p1", "beta");
    a.set_trust(&[&a, &b]);
    b.set_trust(&[&a, &b]);
    let listen = format!("tcp/127.0.0.1:{pa}");
    a.set_config(&serde_json::json!({"buses": [BUS], "tls": false, "listen": [listen], "poll_ms": 50, "repair_seconds": 3600, "canary_seconds": 1}));
    b.set_config(&serde_json::json!({"buses": [BUS], "tls": false, "connect": [listen], "poll_ms": 50, "repair_seconds": 3600, "canary_seconds": 1}));
    // A day's traffic, the newest an hour old.
    let now = now_secs();
    let day: Vec<String> = (0..N)
        .map(|i| {
            let ts = now - 3600 - 20 * 3600 + i64::try_from(i).unwrap() * 36;
            let l = v2(
                &id(i),
                &ts_at(ts),
                "internal",
                "p1",
                "update",
                &format!("day {i}"),
            );
            a.append("internal", &l);
            l
        })
        .collect();
    a.start();
    b.start();
    wait_until(
        || {
            let t = b.content("internal");
            day.iter().all(|l| t.lines().any(|x| x == l))
        },
        "B in sync",
        || b.log_text(),
    );
    wait_until(
        || {
            b.health(BUS)
                .is_some_and(|h| h["peers"]["alpha"]["last_canary"].is_i64())
        },
        "B to hear A",
        || b.log_text(),
    );

    // B restarts: its first catch-up starts where it last heard A.
    b.stop();
    let mark = occurrences(&b.log_text(), "catch-up b internal");
    let a_mark = occurrences(&a.log_text(), "catch-up b internal");
    b.start();
    wait_until(
        || occurrences(&b.log_text(), "catch-up b internal") > mark + 1,
        "B's catch-ups after the restart",
        || b.log_text(),
    );
    let received: Vec<usize> = b
        .log_text()
        .lines()
        .filter(|l| l.contains("catch-up b internal"))
        .skip(mark)
        .filter_map(|l| l.split(' ').rev().nth(2).and_then(|n| n.parse().ok()))
        .collect();
    assert!(!received.is_empty(), "{}", b.log_text());
    assert!(
        received.iter().all(|n| *n < 50),
        "a catch-up after a restart re-sent the day: {received:?}\n{}",
        b.log_text()
    );
    // And A, which saw B go and come back, asked B for little too.
    let a_received: Vec<usize> = a
        .log_text()
        .lines()
        .filter(|l| l.contains("catch-up b internal"))
        .skip(a_mark)
        .filter_map(|l| l.split(' ').rev().nth(2).and_then(|n| n.parse().ok()))
        .collect();
    assert!(
        a_received.iter().all(|n| *n < 50),
        "{a_received:?}\n{}",
        a.log_text()
    );
    // Nothing doubled.
    let t = b.content("internal");
    assert_eq!(
        t.lines().filter(|l| l.contains(r#""msg":"day "#)).count(),
        N
    );
}
