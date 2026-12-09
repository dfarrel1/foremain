#![allow(clippy::too_many_lines)] // each test is one scenario, read top to bottom
//! Asks and claims between two people (design 20.2), on the built binary.
//! Each person has their own HOME, party and bus files; the team space's
//! lines are carried from one to the other the way `abusd` carries them
//! (byte for byte, tested in `crates/abusd/tests/team.rs`).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

const TEAM_NS_FILE: &str = "state/agent-bus/buses/b/shared/team-acme.jsonl";

struct Person {
    _dir: tempfile::TempDir,
    root: PathBuf,
    repo: PathBuf,
    owner: &'static str,
}

fn directory() -> String {
    serde_json::json!({
        "schema_version": 1, "team": "acme", "admins": ["admin-a"],
        "people": [
            {"handle": "admin-a", "party": "party-a", "authority_fingerprint": "sha256:aa"},
            {"handle": "teammate-b", "party": "party-b", "authority_fingerprint": "sha256:bb", "roles": ["reviewer"]},
            {"handle": "teammate-c", "party": "party-c", "authority_fingerprint": "sha256:cc"}
        ],
        "machines": [], "spaces": []
    })
    .to_string()
}

fn person(owner: &'static str, party: &str) -> Person {
    let dir = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    let cfg = root.join("config/agent-bus");
    fs::create_dir_all(&cfg).unwrap();
    fs::write(
        cfg.join("config.yaml"),
        format!("party: {party}\nmachine: {owner}-host\n"),
    )
    .unwrap();
    let team = root.join("config/foremain/converged/team");
    fs::create_dir_all(&team).unwrap();
    fs::write(team.join("directory.json"), directory()).unwrap();
    let repo = root.join("repo");
    fs::create_dir_all(&repo).unwrap();
    let p = Person {
        _dir: dir,
        root,
        repo,
        owner,
    };
    p.git(&["init", "-q"]);
    p.git(&[
        "commit",
        "-q",
        "--allow-empty",
        "--no-gpg-sign",
        "-m",
        "init",
    ]);
    fs::write(p.repo.join(".agent-bus.yaml"), "bus: b\n").unwrap();
    p
}

impl Person {
    fn git(&self, args: &[&str]) {
        let o = Command::new("git")
            .arg("-C")
            .arg(&self.repo)
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .output()
            .unwrap();
        assert!(o.status.success(), "git {args:?}");
    }

    fn run(&self, extra: &[(&str, &str)], args: &[&str]) -> Output {
        let r = |p: &str| self.root.join(p).to_string_lossy().into_owned();
        let mut c = Command::new(env!("CARGO_BIN_EXE_foremain"));
        c.env_clear()
            .current_dir(&self.repo)
            .args(args)
            .env("HOME", &self.root)
            .env("XDG_STATE_HOME", r("state"))
            .env("XDG_CONFIG_HOME", r("config"))
            .env("FOREMAIN_OWNER", self.owner)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("PATH", std::env::var("PATH").unwrap_or_default());
        for (k, v) in extra {
            c.env(k, v);
        }
        c.output().unwrap()
    }

    fn ok(&self, extra: &[(&str, &str)], args: &[&str]) -> (String, String) {
        let o = self.run(extra, args);
        let (out, err) = (
            String::from_utf8_lossy(&o.stdout).into_owned(),
            String::from_utf8_lossy(&o.stderr).into_owned(),
        );
        assert!(o.status.success(), "{args:?}:\n{out}\n{err}");
        (out, err)
    }

    fn team_file(&self) -> PathBuf {
        self.root.join(TEAM_NS_FILE)
    }
}

/// Carry the team space's lines `from` → `to` that `to` lacks, as the
/// daemons do.
fn relay(from: &Person, to: &Person) {
    let src = fs::read_to_string(from.team_file()).unwrap_or_default();
    let dst_path = to.team_file();
    fs::create_dir_all(dst_path.parent().unwrap()).unwrap();
    let mut dst = fs::read_to_string(&dst_path).unwrap_or_default();
    for line in src.lines() {
        if !dst.lines().any(|l| l == line) {
            dst.push_str(line);
            dst.push('\n');
        }
    }
    fs::write(dst_path, dst).unwrap();
}

fn lines(p: &Path) -> Vec<Value> {
    fs::read_to_string(p)
        .unwrap_or_default()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

const SHARED: [(&str, &str); 2] = [("FOREMAIN_BUS_SHARED", "1"), ("FOREMAIN_SESSION_ID", "s-a")];

/// An ask routed to a teammate lands on the teammate's queue, not the
/// asker's; the teammate's answer comes back and is applied to the asker's
/// own ask, first answer winning.
#[test]
fn a_routed_ask_reaches_its_person_and_the_answer_comes_back() {
    let a = person("admin-a", "party-a");
    let b = person("teammate-b", "party-b");
    let c = person("teammate-c", "party-c");

    // Without the person's approval the ask stays on A's machine and says why.
    let o = a.run(
        &[("FOREMAIN_SESSION_ID", "s-a")],
        &[
            "asks",
            "raise",
            "Review the bus change?",
            "--route",
            "person:teammate-b",
            "-o",
            "*yes",
            "-o",
            "no",
            "--json",
        ],
    );
    assert!(o.status.success());
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("FOREMAIN_BUS_SHARED=1"),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );

    let (out, _) = a.ok(
        &SHARED,
        &[
            "asks",
            "raise",
            "Merge the bus change?",
            "--route",
            "person:teammate-b",
            "-o",
            "*yes",
            "-o",
            "no",
            "--json",
        ],
    );
    let id = serde_json::from_str::<Value>(&out).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let posted = lines(&a.team_file());
    let ev = posted
        .iter()
        .find(|e| e["topic"] == "ask")
        .expect("ask event");
    assert_eq!(ev["ref_id"], id.as_str());
    assert_eq!(ev["party"], "party-a");
    assert!(ev.get("host").is_none() && ev.get("cwd").is_none(), "{ev}");

    // Not on the asker's queue.
    let (list_a, _) = a.ok(&[], &["asks", "list"]);
    assert!(!list_a.contains("Merge the bus change?"), "{list_a}");

    // On the teammate's, once the daemons carry it.
    relay(&a, &b);
    let (list_b, _) = b.ok(&[], &["asks", "list"]);
    assert!(list_b.contains("Merge the bus change?"), "{list_b}");
    assert!(list_b.contains("admin-a@party-a"), "{list_b}");

    // A third teammate holds the event but not the ask on their queue, and
    // may not answer it.
    relay(&a, &c);
    let (list_c, _) = c.ok(&[], &["asks", "list"]);
    assert!(!list_c.contains("Merge the bus change?"), "{list_c}");
    let o = c.run(
        &[("FOREMAIN_BUS_SHARED", "1")],
        &["asks", "answer", &id, "no"],
    );
    let err = String::from_utf8_lossy(&o.stderr);
    assert_eq!(o.status.code(), Some(1), "{err}");
    assert!(err.contains("is not who the ask is for"), "{err}");

    let (ans, _) = b.ok(
        &[("FOREMAIN_BUS_SHARED", "1")],
        &["asks", "answer", &id, "1"],
    );
    assert!(ans.contains("answered") && ans.contains("yes"), "{ans}");
    let again = b.run(
        &[("FOREMAIN_BUS_SHARED", "1")],
        &["asks", "answer", &id, "no"],
    );
    assert_eq!(again.status.code(), Some(1), "a second answer is refused");

    // The answer comes back and is applied to A's own ask.
    relay(&b, &a);
    let (all, _) = a.ok(&[], &["asks", "list", "--all", "--json"]);
    let asks: Vec<Value> = serde_json::from_str(&all).unwrap();
    let mine = asks.iter().find(|x| x["id"] == id.as_str()).unwrap();
    assert_eq!(mine["status"], "answered", "{mine}");
    assert_eq!(mine["answer"], "yes");
    assert_eq!(mine["answered_by"], "teammate-b");
}

/// A track claimed by one person is refused to the other by name, and a
/// pickup whose paths overlap another person's claim warns, both ways.
#[test]
fn claims_cross_people_with_conflict_warnings() {
    let a = person("admin-a", "party-a");
    let b = person("teammate-b", "party-b");
    let (_, err) = a.ok(
        &SHARED,
        &["track", "pickup", "bus-link", "--scope", "crates/abusd"],
    );
    assert!(err.contains("claim posted on shared/team-acme"), "{err}");
    relay(&a, &b);

    let o = b.run(
        &[("FOREMAIN_BUS_SHARED", "1")],
        &["track", "pickup", "bus-link"],
    );
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(!o.status.success(), "{err}");
    assert!(err.contains("claimed by admin-a@party-a"), "{err}");

    let (_, err) = b.ok(
        &[("FOREMAIN_BUS_SHARED", "1")],
        &[
            "track",
            "pickup",
            "tls-fix",
            "--scope",
            "crates/abusd/src/tls.rs",
        ],
    );
    assert!(
        err.contains("warning: track:bus-link held by admin-a@party-a claims crates/abusd"),
        "{err}"
    );
    relay(&b, &a);

    // A sees B's claim too.
    let (_, err) = a.ok(
        &SHARED,
        &["track", "pickup", "tls-docs", "--scope", "crates/abusd/src"],
    );
    assert!(
        err.contains("track:tls-fix held by teammate-b@party-b"),
        "{err}"
    );

    // Without approval a claim stays on internal and says so.
    let (_, err) = a.ok(&[], &["track", "pickup", "solo", "--scope", "docs"]);
    assert!(err.contains("posted on internal only"), "{err}");
}

#[test]
fn a_team_directory_that_does_not_read_refuses_the_post_instead_of_going_internal() {
    let a = person("admin-a", "party-a");
    let dir_file = a.root.join("config/foremain/converged/team/directory.json");
    for (bad, why) in [
        ("{ not json", "parse"),
        (
            r#"{"schema_version": 1, "team": "acme", "admins": ["nobody"], "people": [], "machines": [], "spaces": []}"#,
            "admin nobody",
        ),
    ] {
        fs::write(&dir_file, bad).unwrap();
        let o = a.run(
            &SHARED,
            &[
                "asks",
                "raise",
                "Review?",
                "--route",
                "person:teammate-b",
                "-o",
                "yes",
            ],
        );
        let err = String::from_utf8_lossy(&o.stderr);
        assert!(!o.status.success(), "asks raise with {why}: {err}");
        assert!(err.contains("directory.json"), "{why}: {err}");

        let o = a.run(&SHARED, &["track", "pickup", "bus-link"]);
        let err = String::from_utf8_lossy(&o.stderr);
        assert!(!o.status.success(), "track pickup with {why}: {err}");
        assert!(err.contains("directory.json"), "{why}: {err}");
        assert!(
            !a.root
                .join("state/agent-bus/buses/b/internal.jsonl")
                .exists()
        );
    }
}

/// Design 39.5 C12: after party-c leaves the directory, `team status
/// --removed party-c` on A's machine lists what it held there: the claim it
/// still has, the open ask routed to it, and the team-space events it sent
/// and could have received.
#[test]
fn a_removed_member_s_claims_and_asks_are_listed() {
    let a = person("admin-a", "party-a");
    let c = person("teammate-c", "party-c");
    c.ok(
        &[("FOREMAIN_BUS_SHARED", "1"), ("FOREMAIN_SESSION_ID", "s-c")],
        &["track", "pickup", "c-work", "--scope", "crates/abusd"],
    );
    relay(&c, &a);
    let (out, _) = a.ok(
        &SHARED,
        &[
            "asks",
            "raise",
            "Review C's change?",
            "--route",
            "person:teammate-c",
            "-o",
            "*yes",
            "-o",
            "no",
            "--json",
        ],
    );
    let ask = serde_json::from_str::<Value>(&out).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();

    // party-b is still a member: nothing to list.
    let o = a.run(&[], &["team", "status", "--removed", "party-b"]);
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("still in team acme"));

    // A's machine applies a directory without party-c.
    let mut dir: Value = serde_json::from_str(&directory()).unwrap();
    dir["people"]
        .as_array_mut()
        .unwrap()
        .retain(|p| p["party"] != "party-c");
    fs::write(
        a.root.join("config/foremain/converged/team/directory.json"),
        dir.to_string(),
    )
    .unwrap();

    let (out, _) = a.ok(&[], &["team", "status", "--removed", "party-c", "--json"]);
    let held: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(held["handles"], serde_json::json!(["teammate-c"]), "{held}");
    assert_eq!(
        held["claims"],
        serde_json::json!([["track:c-work", ["crates/abusd"]]]),
        "{held}"
    );
    assert_eq!(held["asks_for_them"], serde_json::json!([ask]), "{held}");
    assert!(held["sent"]["events"].as_u64().unwrap() >= 1, "{held}");
    assert!(held["received"]["events"].as_u64().unwrap() >= 1, "{held}");
    assert!(held["removed_at"].is_string(), "{held}");
    let (text, _) = a.ok(&[], &["team", "status", "--removed", "party-c"]);
    assert!(
        text.contains("claim still held: track:c-work (crates/abusd)"),
        "{text}"
    );
    assert!(
        text.contains("next: release or take over each claim"),
        "{text}"
    );
}
