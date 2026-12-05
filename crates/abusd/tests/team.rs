#![allow(clippy::too_many_lines)] // each test is one scenario, read top to bottom
//! Team mode over peer links (docs/design.md section 20): each daemon takes
//! the team space, its member parties, the keys it trusts and its link from
//! the applied team directory, and applies a changed directory without a
//! restart.

mod common;
use common::*;
use std::time::Duration;

const TEAM: &str = "acme";
const NS: &str = "shared/team-acme";

/// Where convergence would apply the directory; relative to the agent-bus
/// configuration directory.
const DIRECTORY: &str = "team/directory.json";

/// The directory entry of one party's person and machine.
fn member(
    n: &Node,
    handle: &str,
    party: &str,
    machine: &str,
    endpoint: &str,
) -> (serde_json::Value, serde_json::Value) {
    let entry = n.trust_entry();
    let (kid, e) = entry.as_object().unwrap().iter().next().unwrap();
    let ca = std::fs::read_to_string(n.tls("ca.crt")).ok();
    let fingerprint = ca
        .as_deref()
        .and_then(foremain_core::team::pem_fingerprint)
        .unwrap_or_else(|| format!("sha256:{party}"));
    let mut person = serde_json::json!({
        "handle": handle, "party": party, "authority_fingerprint": fingerprint
    });
    if let Some(pem) = ca {
        person["authority_certificate"] = pem.into();
    }
    let machine = serde_json::json!({
        "party": party, "key_id": kid, "certificate_name": format!("{party}.{machine}"),
        "endpoints": [endpoint], "public": e["public"]
    });
    (person, machine)
}

fn directory(
    members: &[&(serde_json::Value, serde_json::Value)],
    space: Option<&[&str]>,
) -> serde_json::Value {
    let mut d = serde_json::json!({
        "schema_version": 1, "team": TEAM, "admins": [members[0].0["handle"]],
        "people": members.iter().map(|m| m.0.clone()).collect::<Vec<_>>(),
        "machines": members.iter().map(|m| m.1.clone()).collect::<Vec<_>>(),
        "spaces": []
    });
    if let Some(parties) = space {
        d["spaces"] = serde_json::json!([{"name": "team-acme", "parties": parties}]);
    }
    d
}

fn set_directory(n: &Node, d: &serde_json::Value) {
    let p = n.home.join("config/agent-bus").join(DIRECTORY);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    // Written aside and renamed, as convergence applies a file.
    let tmp = p.with_extension("tmp");
    write_private(&tmp, &serde_json::to_string_pretty(d).unwrap());
    std::fs::rename(tmp, p).unwrap();
}

/// `own` is the own-party session's endpoint. No other daemon in these
/// tests connects to it, so it is port 0, which the kernel fills at bind
/// time, rather than a probed port that another process can take between
/// the probe and the bind.
fn team_config(own: &str, team_listen: &str, tls: bool) -> serde_json::Value {
    let mut v = serde_json::json!({
        "buses": [BUS], "listen": [own], "poll_ms": 50, "repair_seconds": 3600,
        "tls": if tls { serde_json::json!({}) } else { serde_json::json!(false) },
        "team": {"name": TEAM, "directory": DIRECTORY, "buses": [BUS], "listen": [team_listen], "reload_ms": 100}
    });
    if !tls {
        v["tls"] = false.into();
    }
    v
}

fn now() -> i64 {
    i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs(),
    )
    .unwrap()
}

/// A line on the team space from `party`, with a fresh id.
fn team_line(n: u32, party: &str, msg: &str) -> String {
    v2(
        &format!("01JCD4ZQ8N3W5X7Y9A2B4C7{n:03}"),
        &ts_at(now()),
        NS,
        party,
        "update",
        msg,
    )
}

/// Three parties, each with its own daemon and authority, carry the team
/// space over mutual TLS from the directory alone (no `spaces`, `links` or
/// other parties in trust.json). Removing one party from the directory
/// stops its events on both other daemons without a restart, while the two
/// remaining keep syncing; the removed daemon, which never applied the
/// removal, keeps trying.
#[test]
fn directory_drives_the_team_and_removal_needs_no_restart() {
    let (ea, eb, ec) = (
        format!("tls/127.0.0.1:{}", free_port()),
        format!("tls/127.0.0.1:{}", free_port()),
        format!("tls/127.0.0.1:{}", free_port()),
    );
    let mut a = Node::new("ta", "party-a", "host-a");
    let mut b = Node::new("tb", "party-b", "host-b");
    let mut c = Node::new("tc", "party-c", "host-c");
    for n in [&a, &b, &c] {
        n.make_ca();
        n.issue(n);
        n.set_trust(&[n]);
    }
    let ma = member(&a, "admin-a", "party-a", "host-a", &ea);
    let mb = member(&b, "teammate-b", "party-b", "host-b", &eb);
    let mc = member(&c, "teammate-c", "party-c", "host-c", &ec);
    let all = directory(&[&ma, &mb, &mc], None);
    for (n, ep) in [(&a, &ea), (&b, &eb), (&c, &ec)] {
        set_directory(n, &all);
        n.set_config(&team_config("tls/127.0.0.1:0", ep, true));
    }
    let check = a.run_ok(&["check"]);
    assert!(check.contains("members party-a party-b party-c"), "{check}");
    assert!(check.contains("session link team-acme:"), "{check}");
    a.start();
    b.start();
    c.start();

    let from_a = team_line(1, "party-a", "a to the team");
    a.append(NS, &from_a);
    b.wait_for(NS, &from_a, &a);
    c.wait_for(NS, &from_a, &a);
    let from_c = team_line(2, "party-c", "c to the team");
    c.append(NS, &from_c);
    a.wait_for(NS, &from_c, &c);
    b.wait_for(NS, &from_c, &c);

    // Remove party-c on A and B; C never applies it.
    let without_c = directory(&[&ma, &mb], None);
    set_directory(&a, &without_c);
    set_directory(&b, &without_c);
    for n in [&a, &b] {
        wait_until(
            || n.log_text().contains("removed party-c"),
            "the removal to apply",
            || n.log_text(),
        );
    }
    let late_c = team_line(3, "party-c", "c after removal");
    c.append(NS, &late_c);
    let from_b = team_line(4, "party-b", "b after removal");
    b.append(NS, &from_b);
    a.wait_for(NS, &from_b, &b);
    // C is cut off at the link: A and B dropped its authority from the
    // team bundle when they applied the removal. (A refused relay of a
    // removed party's event is staged in team_e2e scenario 6.)
    std::thread::sleep(Duration::from_secs(1));
    for n in [&a, &b] {
        assert_eq!(
            count(&n.content(NS), &late_c),
            0,
            "a removed party's event reached {}\n{}",
            n.home.display(),
            n.log_text()
        );
    }
    assert!(
        a.exited().is_none() && b.exited().is_none(),
        "a daemon restarted"
    );
    assert_eq!(occurrences(&a.log_text(), "abusd: ready"), 1, "A restarted");
    assert_eq!(occurrences(&b.log_text(), "abusd: ready"), 1, "B restarted");
    // What reached A and B before the removal stays.
    assert_eq!(count(&a.content(NS), &from_c), 1);

    // Each daemon records its relays for the hop spans (design 26.1): the
    // accepted event from party-c, with the relaying party and never the
    // message.
    let hops = |n: &Node| {
        std::fs::read_to_string(n.home.join("state/foremain/otel/bus-hops.jsonl"))
            .unwrap_or_default()
    };
    let ha = hops(&a);
    assert!(
        ha.lines().any(
            |l| l.contains("\"event_id\":\"01JCD4ZQ8N3W5X7Y9A2B4C7002\"")
                && l.contains("\"hop\":\"relay\"")
                && l.contains("\"outcome\":\"accepted\"")
                && l.contains("\"party\":\"party-a\"")
                && l.contains("\"origin_party\":\"party-c\"")
        ),
        "{ha}"
    );
    assert!(
        !ha.contains("c to the team"),
        "message text in the hop spool"
    );

    // A directory that does not verify is refused and the last one kept.
    let mut bad = without_c.clone();
    bad["machines"][1]["key_id"] = "k_0000000000000000".into();
    set_directory(&a, &bad);
    wait_until(
        || a.log_text().contains("not applied"),
        "the bad directory to be refused",
        || a.log_text(),
    );
    let again = team_line(5, "party-b", "b after the bad directory");
    b.append(NS, &again);
    a.wait_for(NS, &again, &b);
}

/// With mutual TLS the team link trusts only the authorities the directory
/// carries (one bundle for every other party) and admits only their machine
/// names. A removed party's machine is cut off at the link: it receives
/// nothing published after the removal.
#[test]
fn tls_team_link_trusts_the_directory_and_cuts_off_a_removed_party() {
    let (ea, eb) = (
        format!("tls/127.0.0.1:{}", free_port()),
        format!("tls/127.0.0.1:{}", free_port()),
    );
    let mut a = Node::new("sa", "party-a", "host-a");
    let mut b = Node::new("sb", "party-b", "host-b");
    for n in [&a, &b] {
        n.make_ca();
        n.issue(n);
        n.set_trust(&[n]);
    }
    let ma = member(&a, "admin-a", "party-a", "host-a", &ea);
    let mb = member(&b, "teammate-b", "party-b", "host-b", &eb);
    let both = directory(&[&ma, &mb], None);
    for (n, ep) in [(&a, &ea), (&b, &eb)] {
        set_directory(n, &both);
        n.set_config(&team_config("tls/127.0.0.1:0", ep, true));
    }
    let check = a.run_ok(&["check"]);
    assert!(
        check.contains("allow   common names: party-b.host-b"),
        "{check}"
    );
    assert!(!check.contains("PROBLEM"), "{check}");
    let plan = a.zenoh_plan();
    let link = &plan["link team-acme"];
    assert_eq!(
        link["transport/link/tls/root_ca_certificate"],
        serde_json::json!(a.tls("team-acme.crt").display().to_string())
    );
    a.start();
    b.start();
    let s1 = team_line(11, "party-a", "a to b over tls");
    a.append(NS, &s1);
    b.wait_for(NS, &s1, &a);
    let s2 = team_line(12, "party-b", "b to a over tls");
    b.append(NS, &s2);
    a.wait_for(NS, &s2, &b);

    // A directory whose certificate does not match its fingerprint leaves
    // that party out of the link, and says so.
    let mut forged = both.clone();
    forged["people"][1]["authority_fingerprint"] = "sha256:00".into();
    set_directory(&a, &forged);
    let out = a.cmd().arg("check").output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(2), "{text}");
    assert!(
        text.contains("does not match authority_fingerprint"),
        "{text}"
    );
    set_directory(&a, &both);

    // Remove party-b on A only.
    set_directory(&a, &directory(&[&ma], None));
    wait_until(
        || a.log_text().contains("removed party-b"),
        "the removal to apply",
        || a.log_text(),
    );
    let after = team_line(13, "party-a", "a after removing b");
    a.append(NS, &after);
    std::thread::sleep(Duration::from_secs(4));
    assert_eq!(
        count(&b.content(NS), &after),
        0,
        "a removed party received an event published after its removal\n{}",
        b.log_text()
    );
    let late = team_line(14, "party-b", "b after its removal");
    b.append(NS, &late);
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(count(&a.content(NS), &late), 0, "{}", a.log_text());
    assert_eq!(occurrences(&a.log_text(), "abusd: ready"), 1, "A restarted");
}

/// Design 39.5 C8: a team link carries other people's events, so a daemon
/// with a `team` section refuses `"tls": false`, says why, and names the
/// fix; `abusd check` reports the same problem.
#[test]
fn a_team_link_refuses_to_run_without_tls() {
    let ep = format!("tcp/127.0.0.1:{}", free_port());
    let a = Node::new("na", "party-a", "host-a");
    a.set_trust(&[&a]);
    let ma = member(&a, "admin-a", "party-a", "host-a", &ep);
    set_directory(&a, &directory(&[&ma], None));
    a.set_config(&team_config("tcp/127.0.0.1:0", &ep, false));
    let out = a.cmd().arg("run").output().unwrap();
    assert!(!out.status.success(), "ran a team link without tls");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("team link") && err.contains("why:") && err.contains("fix:"),
        "{err}"
    );
    let out = a.cmd().arg("check").output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("PROBLEM a team link needs mutual TLS"),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
}
