#![allow(clippy::too_many_lines)] // each test is one scenario, read top to bottom
//! Mutual TLS and the generated Zenoh access control (docs/design.md section
//! 11), on 127.0.0.1 with a separate HOME and state directory per computer.
//! Every refusal is paired with a control showing the same action succeeds
//! when it is allowed, and the refused action is always done first, so that
//! seeing the control's effect means the refused one had time to arrive.

mod common;
use common::*;
use std::time::Duration;

const DROP: &str = "dropped a payload that is not an envelope";

fn tls_listen(port: u16) -> String {
    format!("tls/127.0.0.1:{port}")
}

/// One party, mutual TLS on the own-party session.
///
/// - Two daemons with certificates from the party authority sync both ways.
/// - A daemon whose certificate comes from another authority gets nothing and
///   delivers nothing, although its signing key is in trust.json, so TLS is
///   the only barrier.
/// - A plain tcp/ peer cannot connect.
/// - A certificate from the right authority whose common name is not in
///   trust.json connects, but access control refuses its put, subscribe and
///   query; a trusted name doing the same is served.
#[test]
fn mutual_tls_own_party() {
    let pa = free_port();
    let mut a = Node::new("ta", "p1", "alpha");
    let mut b = Node::new("tb", "p1", "beta");
    let mut c = Node::new("tc", "p1", "gamma");
    let rogue = Node::new("tr", "p1", "rogue");
    let delta = Node::new("td", "p1", "delta");
    let mallory = Node::new("tm", "p1", "mallory");
    a.make_ca();
    a.issue(&a);
    a.issue(&b);
    a.issue(&delta);
    a.issue(&mallory);
    rogue.make_ca();
    rogue.issue(&c);

    a.set_trust(&[&a, &b, &c, &delta]);
    b.set_trust(&[&a, &b, &c, &delta]);
    c.set_trust(&[&a, &b, &c]);
    let ep = tls_listen(pa);
    let base = |role: &str| {
        let mut v =
            serde_json::json!({"buses": [BUS], "tls": {}, "poll_ms": 50, "repair_seconds": 3600});
        if role == "a" {
            v["listen"] = serde_json::json!([ep]);
        } else {
            v["connect"] = serde_json::json!([ep]);
        }
        v
    };
    a.set_config(&base("a"));
    b.set_config(&base("b"));
    c.set_config(&base("c"));

    let check = a.run_ok(&["check"]);
    assert!(check.contains("abusd check: ok"), "{check}");
    assert!(
        check.contains("common names: p1.alpha p1.beta p1.delta p1.gamma"),
        "{check}"
    );

    a.start();
    b.start();
    assert!(!a.log_text().contains("not encrypted"), "{}", a.log_text());

    // Sync over mutual TLS, both ways, version 2 and version 1 lines.
    let l1 = v2(
        "01JCD4ZQ8N3W5X7Y9A2B4C6E01",
        "2026-11-12T10:00:00Z",
        "internal",
        "p1",
        "update",
        "a to b over tls",
    );
    a.append("internal", &l1);
    b.wait_for("internal", &l1, &a);
    let l2 = r#"{"ts":"2026-11-12T10:01:00Z","level":"warn","msg":"b to a over tls","owner":"o","session_id":"w"}"#;
    b.append("internal", l2);
    a.wait_for("internal", l2, &b);

    // Another authority: C gets nothing and delivers nothing; B (control)
    // gets the same event and its event reaches A.
    c.start();
    let from_c = v2(
        "01JCD4ZQ8N3W5X7Y9A2B4C6E02",
        "2026-11-12T10:02:00Z",
        "internal",
        "p1",
        "update",
        "from the rogue ca",
    );
    c.append("internal", &from_c);
    std::thread::sleep(Duration::from_secs(2));
    let l3 = v2(
        "01JCD4ZQ8N3W5X7Y9A2B4C6E03",
        "2026-11-12T10:03:00Z",
        "internal",
        "p1",
        "update",
        "a after c started",
    );
    a.append("internal", &l3);
    b.wait_for("internal", &l3, &a);
    let l4 = v2(
        "01JCD4ZQ8N3W5X7Y9A2B4C6E04",
        "2026-11-12T10:04:00Z",
        "internal",
        "p1",
        "update",
        "b after c started",
    );
    b.append("internal", &l4);
    a.wait_for("internal", &l4, &b);
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(
        count(&a.content("internal"), &from_c),
        0,
        "an event from another authority reached A"
    );
    assert_eq!(
        count(&b.content("internal"), &from_c),
        0,
        "an event from another authority reached B"
    );
    for l in [&l1, &l3, &l4] {
        assert_eq!(
            count(&c.content("internal"), l),
            0,
            "C, with another authority, received {l}"
        );
    }

    // Raw peers on A's endpoint.
    let rt = tokio::runtime::Runtime::new().unwrap();
    let root = a.tls("ca.crt");
    let plain = RawPeer::open(
        &rt,
        peer_config(&[format!("tcp/127.0.0.1:{pa}")], &[], None),
    );
    let mal = RawPeer::open(
        &rt,
        peer_config(std::slice::from_ref(&ep), &[], Some((&mallory, &root))),
    );
    let del = RawPeer::open(
        &rt,
        peer_config(std::slice::from_ref(&ep), &[], Some((&delta, &root))),
    );
    let (seen_plain, seen_mal, seen_del) = (Seen::default(), Seen::default(), Seen::default());
    let internal = format!("agentbus/v1/p1/internal/{BUS}");
    let _s1 = plain.subscribe(&rt, "agentbus/**", &seen_plain);
    let _s2 = mal.subscribe(&rt, &format!("{internal}/*"), &seen_mal);
    let _s3 = del.subscribe(&rt, &format!("{internal}/*"), &seen_del);
    wait_until(|| del.connected(&rt), "delta to connect", || a.log_text());
    std::thread::sleep(Duration::from_secs(1));
    assert!(
        !plain.connected(&rt),
        "a plain tcp/ peer connected to a tls/ endpoint"
    );
    assert!(
        mal.connected(&rt),
        "mallory's certificate is from the party authority; TLS should accept it"
    );

    // put: refused for plain and mallory, served for delta.
    plain.put(&rt, &format!("{internal}/update"), b"not an envelope");
    mal.put(&rt, &format!("{internal}/update"), b"not an envelope");
    std::thread::sleep(Duration::from_millis(500));
    del.put(&rt, &format!("{internal}/update"), b"not an envelope");
    wait_until(
        || occurrences(&a.log_text(), DROP) >= 1,
        "A to receive delta's put",
        || a.log_text(),
    );
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(
        occurrences(&a.log_text(), DROP),
        1,
        "a refused put reached A:\n{}",
        a.log_text()
    );

    // subscribe: a new event reaches delta only.
    let l5 = v2(
        "01JCD4ZQ8N3W5X7Y9A2B4C6E05",
        "2026-11-12T10:05:00Z",
        "internal",
        "p1",
        "update",
        "for subscribers",
    );
    a.append("internal", &l5);
    wait_until(
        || seen_del.keys_under(&internal) >= 1,
        "delta to receive an event",
        || a.log_text(),
    );
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(
        seen_mal.keys_under("agentbus"),
        0,
        "mallory received an event"
    );
    assert_eq!(
        seen_plain.keys_under("agentbus"),
        0,
        "the plain peer received an event"
    );

    // query: the log answers delta only.
    assert_eq!(
        mal.query(&rt, &format!("{internal}/@log")),
        0,
        "mallory's query was answered"
    );
    assert_eq!(
        plain.query(&rt, &format!("{internal}/@log")),
        0,
        "the plain peer's query was answered"
    );
    assert!(
        del.query(&rt, &format!("{internal}/@log")) >= 5,
        "delta's query was not answered"
    );
}

/// Two parties. The link session uses only the other party's authority, and
/// its generated access control allows only the configured space.
#[test]
fn link_session_access_control() {
    let link_port = free_port();
    let mut a = Node::new("la", "p1", "alpha");
    let mut p = Node::new("lp", "p2", "pi");
    let rho = Node::new("lr", "p2", "rho");
    let delta = Node::new("ld", "p1", "delta");
    a.make_ca();
    a.issue(&a);
    a.issue(&delta);
    p.make_ca();
    p.issue(&p);
    p.issue(&rho);
    a.run_ok(&["tls", "add-party", "p2", p.tls("ca.crt").to_str().unwrap()]);
    p.run_ok(&["tls", "add-party", "p1", a.tls("ca.crt").to_str().unwrap()]);
    a.set_trust(&[&a, &p, &rho]);
    p.set_trust(&[&a, &p]);

    let link = tls_listen(link_port);
    a.set_config(&serde_json::json!({
        "buses": [BUS], "listen": [tls_listen(free_port())], "tls": {}, "poll_ms": 50,
        "spaces": {
            "joint": {"buses": [BUS], "parties": ["p1", "p2"]},
            "other": {"buses": [BUS], "parties": ["p1", "p3"]}
        },
        "links": [{"party": "p2", "spaces": ["joint"], "listen": [link]}]
    }));
    p.set_config(&serde_json::json!({
        "buses": [BUS], "listen": [tls_listen(free_port())], "tls": {}, "poll_ms": 50,
        "spaces": {"joint": {"buses": [BUS], "parties": ["p1", "p2"]}},
        "links": [{"party": "p1", "spaces": ["joint"], "connect": [link]}]
    }));
    let check = a.run_ok(&["check"]);
    assert!(check.contains("session link p2:"), "{check}");
    assert!(check.contains("common names: p2.pi p2.rho"), "{check}");

    // The generated settings: the link trusts only p2's authority, and its
    // rules name only the joint space.
    let plan = a.zenoh_plan();
    let lz = &plan["link p2"];
    assert_eq!(
        lz["transport/link/tls/root_ca_certificate"],
        serde_json::json!(a.tls("parties/p2.crt").display().to_string())
    );
    assert_eq!(
        lz["transport/link/tls/enable_mtls"],
        serde_json::json!(true)
    );
    assert_eq!(lz["access_control"]["default_permission"], "deny");
    let keys = lz["access_control"]["rules"][0]["key_exprs"]
        .as_array()
        .unwrap();
    assert!(
        keys.iter()
            .all(|k| k.as_str().unwrap().starts_with("agentbus/v1/shared/joint/")),
        "{keys:?}"
    );
    assert_eq!(
        plan["own"]["transport/link/tls/root_ca_certificate"],
        serde_json::json!(a.tls("ca.crt").display().to_string())
    );

    a.start();
    p.start();

    // Shared events cross the link over mutual TLS; internal events do not.
    let secret = v2(
        "01JCD4ZQ8N3W5X7Y9A2B4C6E10",
        "2026-11-12T11:00:00Z",
        "internal",
        "p1",
        "update",
        "internal only",
    );
    a.append("internal", &secret);
    let s1 = v2(
        "01JCD4ZQ8N3W5X7Y9A2B4C6E11",
        "2026-11-12T11:01:00Z",
        "shared/joint",
        "p1",
        "sync",
        "a to p",
    );
    a.append("shared/joint", &s1);
    p.wait_for("shared/joint", &s1, &a);
    let s2 = v2(
        "01JCD4ZQ8N3W5X7Y9A2B4C6E12",
        "2026-11-12T11:02:00Z",
        "shared/joint",
        "p2",
        "issue",
        "p to a",
    );
    p.append("shared/joint", &s2);
    a.wait_for("shared/joint", &s2, &p);
    assert!(!p.content("internal").contains("internal only"));

    let rt = tokio::runtime::Runtime::new().unwrap();
    let root = a.tls("ca.crt");

    // Only the other party's authority: a p1 certificate is refused on the
    // link endpoint, a p2 certificate is accepted.
    let wrong = RawPeer::open(
        &rt,
        peer_config(std::slice::from_ref(&link), &[], Some((&delta, &root))),
    );
    let r = RawPeer::open(
        &rt,
        peer_config(std::slice::from_ref(&link), &[], Some((&rho, &root))),
    );
    wait_until(
        || r.connected(&rt),
        "rho to connect to the link",
        || a.log_text(),
    );
    std::thread::sleep(Duration::from_secs(1));
    assert!(
        !wrong.connected(&rt),
        "a certificate of A's own party connected to the link session"
    );

    // Against the running daemon: rho can put, subscribe and query on the
    // joint space, and gets nothing on internal keys or on the other space.
    let internal = format!("agentbus/v1/p1/internal/{BUS}");
    let other = format!("agentbus/v1/shared/other/{BUS}");
    let joint = format!("agentbus/v1/shared/joint/{BUS}");
    let seen = Seen::default();
    let _subs: Vec<_> = [&internal, &other, &joint]
        .iter()
        .map(|k| r.subscribe(&rt, &format!("{k}/*"), &seen))
        .collect();
    std::thread::sleep(Duration::from_millis(500));
    r.put(&rt, &format!("{internal}/update"), b"x");
    r.put(&rt, &format!("{other}/update"), b"x");
    std::thread::sleep(Duration::from_millis(500));
    r.put(&rt, &format!("{joint}/update"), b"x");
    let drop_in = |ns: &str| format!("abusd: {BUS} {ns}: {DROP}");
    wait_until(
        || a.log_text().contains(&drop_in("shared/joint")),
        "A to receive rho's put on the joint space",
        || a.log_text(),
    );
    std::thread::sleep(Duration::from_secs(1));
    assert!(
        !a.log_text().contains(&drop_in("internal")),
        "rho's internal put reached A"
    );
    assert!(
        !a.log_text().contains(&drop_in("shared/other")),
        "rho's put on another space reached A"
    );

    a.append(
        "internal",
        &v2(
            "01JCD4ZQ8N3W5X7Y9A2B4C6E13",
            "2026-11-12T11:03:00Z",
            "internal",
            "p1",
            "update",
            "i2",
        ),
    );
    a.append(
        "shared/other",
        &v2(
            "01JCD4ZQ8N3W5X7Y9A2B4C6E14",
            "2026-11-12T11:04:00Z",
            "shared/other",
            "p1",
            "update",
            "o1",
        ),
    );
    std::thread::sleep(Duration::from_millis(500));
    a.append(
        "shared/joint",
        &v2(
            "01JCD4ZQ8N3W5X7Y9A2B4C6E15",
            "2026-11-12T11:05:00Z",
            "shared/joint",
            "p1",
            "update",
            "j2",
        ),
    );
    wait_until(
        || seen.keys_under(&joint) >= 1,
        "rho to receive a joint event",
        || a.log_text(),
    );
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(
        seen.keys_under(&internal),
        0,
        "rho received an internal event"
    );
    assert_eq!(
        seen.keys_under(&other),
        0,
        "rho received an event of another space"
    );

    assert_eq!(r.query(&rt, &format!("{internal}/@log")), 0);
    assert_eq!(r.query(&rt, &format!("{other}/@log")), 0);
    assert!(
        r.query(&rt, &format!("{joint}/@log")) >= 3,
        "rho's joint query was not answered"
    );

    // The keys above do not exist in the link session at all. To show that
    // the generated access control refuses them by itself, open a session
    // with exactly the daemon's generated link settings, give it subscribers
    // and queryables on all three key spaces, and probe it with rho.
    let mport = free_port();
    let mut mc = peer_config(&[], &[tls_listen(mport)], None);
    for (k, v) in lz.as_object().unwrap() {
        if k == "listen/endpoints" || k == "connect/endpoints" {
            continue;
        }
        mc.insert_json5(k, &v.to_string()).unwrap();
    }
    let mirror = RawPeer::open(&rt, mc);
    let mseen = Seen::default();
    let _msubs: Vec<_> = [&internal, &other, &joint]
        .iter()
        .map(|k| mirror.subscribe(&rt, &format!("{k}/*"), &mseen))
        .collect();
    let _qs: Vec<_> = [&internal, &other, &joint]
        .iter()
        .map(|k| {
            let key = format!("{k}/@log");
            rt.block_on(async {
                let kk = key.clone();
                mirror
                    .session
                    .declare_queryable(key)
                    .callback(move |q| {
                        let kk = kk.clone();
                        tokio::spawn(async move {
                            let _ = q.reply(kk, b"reply".to_vec()).await;
                        });
                    })
                    .await
                    .unwrap()
            })
        })
        .collect();
    let r2 = RawPeer::open(
        &rt,
        peer_config(&[tls_listen(mport)], &[], Some((&rho, &root))),
    );
    let rseen = Seen::default();
    let _rsubs: Vec<_> = [&internal, &other, &joint]
        .iter()
        .map(|k| r2.subscribe(&rt, &format!("{k}/*"), &rseen))
        .collect();
    wait_until(
        || r2.connected(&rt),
        "rho to connect to the mirror",
        String::new,
    );
    std::thread::sleep(Duration::from_secs(1));

    // put by rho
    r2.put(&rt, &format!("{internal}/update"), b"x");
    r2.put(&rt, &format!("{other}/update"), b"x");
    std::thread::sleep(Duration::from_millis(500));
    r2.put(&rt, &format!("{joint}/update"), b"x");
    wait_until(
        || mseen.keys_under(&joint) >= 1,
        "the mirror to receive rho's joint put",
        String::new,
    );
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(
        mseen.keys_under(&internal),
        0,
        "access control let rho put an internal key"
    );
    assert_eq!(
        mseen.keys_under(&other),
        0,
        "access control let rho put on another space"
    );

    // subscribe by rho
    mirror.put(&rt, &format!("{internal}/update"), b"y");
    mirror.put(&rt, &format!("{other}/update"), b"y");
    std::thread::sleep(Duration::from_millis(500));
    mirror.put(&rt, &format!("{joint}/update"), b"y");
    wait_until(
        || rseen.keys_under(&joint) >= 1,
        "rho to receive the mirror's joint put",
        String::new,
    );
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(
        rseen.keys_under(&internal),
        0,
        "access control let rho subscribe to an internal key"
    );
    assert_eq!(
        rseen.keys_under(&other),
        0,
        "access control let rho subscribe to another space"
    );

    // query by rho
    assert_eq!(
        r2.query(&rt, &format!("{internal}/@log")),
        0,
        "access control let rho query an internal key"
    );
    assert_eq!(
        r2.query(&rt, &format!("{other}/@log")),
        0,
        "access control let rho query another space"
    );
    assert_eq!(
        r2.query(&rt, &format!("{joint}/@log")),
        1,
        "the joint query was not answered"
    );
}

/// `abusd run` refuses a non-TLS endpoint when tls is set, and says links are
/// not encrypted when it is not; `abusd check` reports problems and exits 2.
#[test]
fn run_and_check_refusals() {
    let a = Node::new("ra", "p1", "alpha");
    a.make_ca();
    a.issue(&a);
    a.set_trust(&[&a]);

    a.set_config(&serde_json::json!({"buses": [BUS], "tls": {}, "listen": [tls_listen(free_port())], "connect": [format!("tcp/127.0.0.1:{}", free_port())]}));
    let out = a.cmd().arg("run").output().unwrap();
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("is not tls/ but tls is set"), "{err}");

    a.set_config(&serde_json::json!({"buses": [BUS], "tls": {}, "listen": [tls_listen(free_port())], "zenoh": {"access_control/enabled": false}}));
    let out = a.cmd().arg("run").output().unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("generated by the daemon"));

    // Zenoh compression and Zenoh authentication are refused.
    for (key, want) in [
        ("transport/unicast/compression/enabled", "RUSTSEC-2026-0041"),
        ("transport/auth/pubkey/public_key_pem", "mutual TLS"),
    ] {
        a.set_config(&serde_json::json!({"buses": [BUS], "tls": {}, "listen": [tls_listen(free_port())], "zenoh": {key: true}}));
        let out = a.cmd().arg("run").output().unwrap();
        assert!(!out.status.success(), "{key} accepted");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains("is refused") && err.contains(want), "{err}");
    }

    // No tls key: refused, with what, why and the fix.
    let mut n = Node::new("rn", "p1", "alpha");
    n.set_trust(&[&n]);
    n.set_config(
        &serde_json::json!({"buses": [BUS], "listen": [format!("tcp/127.0.0.1:{}", free_port())]}),
    );
    let out = n.cmd().arg("run").output().unwrap();
    assert!(!out.status.success(), "ran without tls");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("has no tls key") && err.contains("why:") && err.contains("\"tls\": false"),
        "{err}"
    );
    let out = n.cmd().arg("check").output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stdout).contains("PROBLEM abusd.json has no tls key"));

    // "tls": false runs, and says so once.
    n.set_config(&serde_json::json!({"buses": [BUS], "tls": false, "listen": [format!("tcp/127.0.0.1:{}", free_port())]}));
    n.start();
    let warn: Vec<_> = n
        .log_text()
        .lines()
        .filter(|l| l.contains("not encrypted"))
        .map(String::from)
        .collect();
    assert_eq!(
        warn,
        vec![
            "abusd: tls is false in abusd.json; links are not encrypted and access control is off"
                .to_string()
        ]
    );
    n.stop();

    // A certificate close to expiry and a link without its authority.
    let b = Node::new("rb", "p1", "beta");
    b.run_ok(&["tls", "request"]);
    let crt = a.home.join("beta.crt");
    a.run_ok(&[
        "tls",
        "sign",
        b.tls("machine.csr").to_str().unwrap(),
        "--out",
        crt.to_str().unwrap(),
        "--days",
        "10",
    ]);
    b.run_ok(&[
        "tls",
        "install",
        crt.to_str().unwrap(),
        "--ca",
        a.tls("ca.crt").to_str().unwrap(),
    ]);
    b.set_trust(&[&a, &b]);
    b.set_config(
        &serde_json::json!({"buses": [BUS], "tls": {}, "connect": [tls_listen(free_port())],
        "spaces": {"j": {"buses": [BUS], "parties": ["p1", "p2"]}},
        "links": [{"party": "p2", "spaces": ["j"], "connect": [tls_listen(free_port())]}]}),
    );
    let out = b.cmd().arg("check").output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(2), "{text}");
    assert!(text.contains("PROBLEM certificate expires in"), "{text}");
    assert!(text.contains("PROBLEM authority of p2"), "{text}");
    assert!(text.contains("no computer of p2 in trust.json"), "{text}");

    // Refusals of the certificate commands.
    let out = a.cmd().args(["tls", "ca"]).output().unwrap();
    assert!(!out.status.success(), "a second authority was created");
    let other = Node::new("ro", "p2", "omega");
    other.run_ok(&["tls", "request"]);
    let out = a
        .cmd()
        .args([
            "tls",
            "sign",
            other.tls("machine.csr").to_str().unwrap(),
            "--out",
            a.home.join("omega.crt").to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(!out.status.success(), "p1's authority signed a p2 name");
    let out = b
        .cmd()
        .args(["tls", "install", a.tls("machine.crt").to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!out.status.success(), "beta installed alpha's certificate");

    // Key files are 0600.
    for f in [a.tls("ca.key"), a.tls("machine.key"), b.tls("machine.key")] {
        assert_eq!(
            std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&f).unwrap().permissions())
                & 0o777,
            0o600,
            "{}",
            f.display()
        );
    }
}

/// Design 39.5 C9 and C14: a machine whose key is taken out of trust.json
/// while both daemons run can neither send nor read. Its event before the
/// removal arrives (control). On the removal A refuses its signature at
/// once, says so, and exits so its unit restarts it; restarted, A's access
/// control no longer admits B's certificate name, so B neither delivers to
/// A nor receives A's new lines.
#[test]
fn a_machine_removed_from_trust_can_neither_send_nor_read() {
    let ep = tls_listen(free_port());
    let mut a = Node::new("va", "p1", "alpha");
    let mut b = Node::new("vb", "p1", "beta");
    a.make_ca();
    a.issue(&a);
    a.issue(&b);
    a.set_trust(&[&a, &b]);
    b.set_trust(&[&a, &b]);
    let base =
        serde_json::json!({"buses": [BUS], "tls": {}, "poll_ms": 50, "repair_seconds": 3600});
    let mut ca = base.clone();
    ca["listen"] = serde_json::json!([ep]);
    let mut cb = base;
    cb["connect"] = serde_json::json!([ep]);
    a.set_config(&ca);
    b.set_config(&cb);
    a.start();
    b.start();

    let line = |n: u32, msg: &str| {
        v2(
            &format!("01JCD4ZQ8N3W5X7Y9A2B4C6R{n:02}"),
            &format!("2026-11-12T10:{n:02}:00Z"),
            "internal",
            "p1",
            "update",
            msg,
        )
    };
    let before = line(1, "b before removal");
    b.append("internal", &before);
    a.wait_for("internal", &before, &b);
    let to_b = line(2, "a before removal");
    a.append("internal", &to_b);
    b.wait_for("internal", &to_b, &a);

    a.set_trust(&[&a]);
    let start = std::time::Instant::now();
    let status = loop {
        if let Some(s) = a.exited() {
            break s;
        }
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "A did not exit after the removal\n{}",
            a.log_text()
        );
        std::thread::sleep(Duration::from_millis(100));
    };
    let log = a.log_text();
    assert!(log.contains("trust.json no longer trusts p1.beta"), "{log}");
    assert!(!status.success(), "A exited 0, which no unit restarts");

    // What the unit does: start it again, with the narrowed trust.
    a.start();
    let after = line(3, "b after removal");
    b.append("internal", &after);
    let own = line(4, "a after removal");
    a.append("internal", &own);
    std::thread::sleep(Duration::from_secs(4));
    assert_eq!(
        count(&a.content("internal"), &after),
        0,
        "a removed machine's event reached A\n{}",
        a.log_text()
    );
    assert_eq!(
        count(&b.content("internal"), &own),
        0,
        "a removed machine received A's new line\n{}",
        b.log_text()
    );
    assert_eq!(count(&a.content("internal"), &before), 1);
}

/// Design 14.2 and 39.5 C7: every line that arrives from another computer
/// is checked against its signature and trust.json before it is written.
/// From a peer whose certificate and name the session admits, four
/// envelopes are put on A's internal namespace: one signed by a trusted
/// machine key (accepted, the control), one with a forged signature, one
/// signed correctly by a key trust.json does not hold, and one whose line
/// was changed after signing. Each of the three is refused with its reason
/// and never reaches A's bus file.
#[test]
fn only_a_well_signed_line_from_a_trusted_key_reaches_the_bus_file() {
    use base64::Engine;
    use ed25519_dalek::SigningKey;
    use foremain_core::bus::sign;
    let pa = free_port();
    let mut a = Node::new("ga", "p1", "alpha");
    let d = Node::new("gd", "p1", "delta");
    a.make_ca();
    a.issue(&a);
    a.issue(&d);
    a.set_trust(&[&a, &d]);
    let ep = tls_listen(pa);
    a.set_config(
        &serde_json::json!({"buses": [BUS], "tls": {}, "listen": [ep], "poll_ms": 50, "repair_seconds": 3600}),
    );
    a.start();

    let b64 = base64::engine::general_purpose::STANDARD;
    let key_bytes: [u8; 32] = b64
        .decode(
            std::fs::read_to_string(d.home.join("config/agent-bus/machine.key"))
                .unwrap()
                .trim(),
        )
        .unwrap()
        .try_into()
        .unwrap();
    let trusted = SigningKey::from_bytes(&key_bytes);
    let outsider = SigningKey::from_bytes(&[7u8; 32]);
    let line = |n: u32, msg: &str| {
        v2(
            &format!("01JCD4ZQ8N3W5X7Y9A2B4C6S{n:02}"),
            &format!("2026-11-12T11:{n:02}:00Z"),
            "internal",
            "p1",
            "update",
            msg,
        )
    };
    let id = |l: &str| {
        serde_json::from_str::<serde_json::Value>(l).unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let env = |k: &SigningKey, l: &str| sign(k, "p1", "internal", BUS, &id(l), l);

    let good = line(1, "signed by a trusted key");
    let forged_line = line(2, "forged signature");
    let mut forged = env(&trusted, &forged_line);
    forged.sig = b64.encode([0u8; 64]);
    let outsider_line = line(3, "signed by a key nobody trusts");
    let unknown = env(&outsider, &outsider_line);
    let tampered_line = line(4, "as signed");
    let mut tampered = env(&trusted, &tampered_line);
    tampered.line = tampered.line.replace("as signed", "changed after signing");

    let rt = tokio::runtime::Runtime::new().unwrap();
    let root = a.tls("ca.crt");
    let peer = RawPeer::open(
        &rt,
        peer_config(std::slice::from_ref(&ep), &[], Some((&d, &root))),
    );
    wait_until(
        || peer.connected(&rt),
        "the peer to connect",
        || a.log_text(),
    );
    let key = format!("agentbus/v1/p1/internal/{BUS}/update");
    for e in [&forged, &unknown, &tampered] {
        peer.put(&rt, &key, serde_json::to_string(e).unwrap().as_bytes());
    }
    // The control goes last: once it is in the file, the three before it
    // have arrived and been judged.
    peer.put(
        &rt,
        &key,
        serde_json::to_string(&env(&trusted, &good))
            .unwrap()
            .as_bytes(),
    );
    wait_until(
        || count(&a.content("internal"), &good) == 1,
        "the well-signed line to reach A",
        || a.log_text(),
    );
    std::thread::sleep(Duration::from_millis(500));
    let file = a.content("internal");
    let log = a.log_text();
    for (what, l, reason) in [
        (
            "a forged signature",
            &forged_line,
            "signature does not verify",
        ),
        ("an unknown key", &outsider_line, "unknown signer"),
        (
            "a changed line",
            &tampered.line,
            "signature does not verify",
        ),
    ] {
        assert!(
            !file.contains(&id(l)),
            "{what} reached the bus file:\n{file}"
        );
        assert!(
            log.lines()
                .any(|x| x.contains(&format!("dropped {}", id(l))) && x.contains(reason)),
            "{what}: no refusal saying {reason:?}:\n{log}"
        );
    }
}
