//! Today's Go bus package tests (`agent-bus/bus/bus_test.go`), replayed
//! against foremain-bus: bus resolution, file layout, appends, reads,
//! rotation, cursors and configuration. ULID, derived-ID, validation and
//! addressing cases are in `foremain-core` (`bus::ulid`, `bus::event`).

mod common;
use common::*;

use std::fs;
use std::time::{Duration, SystemTime};

use foremain_bus::file::Bus;
use foremain_bus::identity::Identity;
use foremain_bus::location::{self, Source, path_hash, resolve_bus};
use foremain_core::bus::{INTERNAL, derived_id};

#[test]
fn resolve_bus_order_and_conflicts() {
    let mut sb = sandbox(&[]);
    let repo = repo(&sb.root, "repo", &[]);
    let (name, src) = resolve_bus(&sb.env, &repo, None).unwrap();
    assert_eq!(
        (name.as_str(), src),
        (path_hash(&repo).as_str(), Source::PathHash)
    );
    // The version 1 rule: SHA-256 of the main worktree path, 12 hex characters.
    assert_eq!(name.len(), 12);

    write(
        &repo.join(".claude/agent-workflow.yaml"),
        "version: 1\nbus: \"team-x\"  # shared\n",
    );
    assert_eq!(
        resolve_bus(&sb.env, &repo, None).unwrap(),
        ("team-x".into(), Source::LegacyMarker)
    );
    write(&repo.join(".agent-bus.yaml"), "bus: team-x\n");
    assert_eq!(
        resolve_bus(&sb.env, &repo, None).unwrap(),
        ("team-x".into(), Source::Declared)
    );
    write(&repo.join(".agent-bus.yaml"), "bus: other\n");
    assert!(
        resolve_bus(&sb.env, &repo, None).is_err(),
        "conflicting names accepted"
    );
    write(&repo.join(".claude/agent-workflow.yaml"), "version: 1\n");
    let err = resolve_bus(&sb.env, &repo, None).unwrap_err().to_string();
    assert!(err.contains("delivery hook"), "{err}");

    sb.env.set("FOREMAIN_BUS", "env-bus");
    assert_eq!(
        resolve_bus(&sb.env, &repo, None).unwrap(),
        ("env-bus".into(), Source::Explicit)
    );
    sb.env.set("FOREMAIN_BUS", "fm-bus");
    assert_eq!(resolve_bus(&sb.env, &repo, None).unwrap().0, "fm-bus");
    assert_eq!(
        resolve_bus(&sb.env, &repo, Some("flag-bus")).unwrap().0,
        "flag-bus"
    );
    assert!(resolve_bus(&sb.env, &repo, Some("a/b")).is_err());
    sb.env.set("FOREMAIN_BUS", "");
    sb.env.set("FOREMAIN_BUS", "");
    assert!(
        resolve_bus(&sb.env, &sb.root, None).is_err(),
        "outside a repo without a name"
    );
}

#[test]
fn foremain_marker_declares_a_bus() {
    let sb = sandbox(&[]);
    let repo = repo(
        &sb.root,
        "repo",
        &[(".foremain.yaml", "schema_version: 2\nbus: fm\n")],
    );
    assert_eq!(
        resolve_bus(&sb.env, &repo, None).unwrap(),
        ("fm".into(), Source::Declared)
    );
    assert!(location::has_bus_file(&repo));
    write(&repo.join(".agent-bus.yaml"), "bus: fm\n");
    assert_eq!(resolve_bus(&sb.env, &repo, None).unwrap().0, "fm");
    write(&repo.join(".agent-bus.yaml"), "bus: other\n");
    let err = resolve_bus(&sb.env, &repo, None).unwrap_err().to_string();
    assert!(
        err.contains(".foremain.yaml names bus") && err.contains("make them match"),
        "{err}"
    );
}

#[test]
fn resolve_bus_from_linked_worktree() {
    let sb = sandbox(&[]);
    let repo = repo(&sb.root, "repo", &[]);
    let wt = sb.root.join("wt");
    git(&repo, &["worktree", "add", "-q", wt.to_str().unwrap()]);
    let a = resolve_bus(&sb.env, &repo, None).unwrap().0;
    let b = resolve_bus(&sb.env, &wt, None).unwrap().0;
    assert_eq!(a, b);
    assert_eq!(a, path_hash(&repo));
}

/// `.agent-bus.yaml` is an untracked file in the main worktree, excluded
/// through `.git/info/exclude`, and found from every linked worktree.
#[test]
fn untracked_bus_file_found_from_linked_worktree() {
    let sb = sandbox(&[]);
    let repo = repo(&sb.root, "repo", &[(".agent-bus.yaml", "bus: team-y\n")]);
    write(&repo.join(".git/info/exclude"), ".agent-bus.yaml\n");
    assert_eq!(git(&repo, &["status", "--porcelain"]), "");
    for wt in [
        sb.root.join("beside"),
        repo.join(".claude/worktrees/inside"),
    ] {
        git(&repo, &["worktree", "add", "-q", wt.to_str().unwrap()]);
        assert!(!wt.join(".agent-bus.yaml").exists());
        assert_eq!(
            resolve_bus(&sb.env, &wt, None).unwrap(),
            ("team-y".into(), Source::Declared)
        );
        let sub = wt.join("a/b");
        fs::create_dir_all(&sub).unwrap();
        assert_eq!(resolve_bus(&sb.env, &sub, None).unwrap().0, "team-y");
        assert!(location::has_bus_file(&wt));
    }
}

#[test]
fn legacy_hook_bus() {
    let sb = sandbox(&[]);
    let repo = repo(&sb.root, "repo", &[]);
    assert_eq!(location::legacy_hook_bus(&repo), None);
    write(&repo.join(".claude/agent-workflow.yaml"), "version: 1\n");
    assert_eq!(location::legacy_hook_bus(&repo), Some(path_hash(&repo)));
    write(&repo.join(".claude/agent-workflow.yaml"), "bus: named\n");
    assert_eq!(location::legacy_hook_bus(&repo).as_deref(), Some("named"));
}

fn post(b: &Bus, ns: &str, msg: &str) -> foremain_core::bus::Event {
    let id = Identity {
        owner: "o".into(),
        session_id: "s1".into(),
        party: "acme".into(),
        ..Identity::default()
    };
    let mut ev = b.new_event(&id).unwrap();
    ev.ns = ns.into();
    ev.msg = msg.into();
    b.append(&ev, false).unwrap();
    ev
}

fn legacy_env() -> Sandbox {
    sandbox(&[("FOREMAIN_BUS_LEGACY", "1")])
}

#[test]
fn legacy_layout_and_read_back() {
    let sb = legacy_env();
    let b = bus(&sb.env, "lay");
    let ev = post(&b, INTERNAL, "one");
    let legacy = sb.root.join(".claude/state/session-bus-lay.jsonl");
    let link = sb.root.join("state/agent-bus/buses/lay/internal.jsonl");
    assert!(
        fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(fs::read_link(&link).unwrap(), legacy);
    assert!(fs::symlink_metadata(&legacy).unwrap().is_file());

    // A version 1 line written straight to the file reads back with a derived id.
    let v1 = r#"{"ts":"2026-11-11T14:02:07Z","level":"info","msg":"legacy","owner":"o","session_id":"p1"}"#;
    append_raw(&legacy, &[v1]);
    let (recs, end) = b.read(INTERNAL, 0).unwrap();
    assert_eq!(recs.len(), 2);
    assert_eq!(
        (recs[0].event.id.as_str(), recs[0].legacy(), recs[0].offset),
        (ev.id.as_str(), false, 0)
    );
    assert!(recs[1].legacy());
    assert_eq!(recs[1].effective_id(), derived_id(v1));
    assert_eq!(recs[1].event.effective_ns(), INTERNAL);
    assert_eq!(b.size(INTERNAL).unwrap(), end);
    assert_eq!(b.read(INTERNAL, end).unwrap().0.len(), 0);
    assert_eq!(b.read(INTERNAL, recs[1].offset).unwrap().0.len(), 1);

    // A regular file at the new path while legacy mode is on is refused.
    fs::remove_file(&link).unwrap();
    write(&link, "");
    let mut ev2 = b
        .new_event(&Identity {
            owner: "o".into(),
            ..Identity::default()
        })
        .unwrap();
    ev2.msg = "two".into();
    let err = b.append(&ev2, false).unwrap_err().to_string();
    assert!(
        err.contains("regular file but legacy mode is on") && err.contains("fix:"),
        "{err}"
    );
}

#[test]
fn default_layout_is_not_legacy() {
    let sb = sandbox(&[]);
    let b = bus(&sb.env, "new");
    post(&b, INTERNAL, "x");
    let p = sb.root.join("state/agent-bus/buses/new/internal.jsonl");
    assert!(fs::symlink_metadata(&p).unwrap().is_file());
    assert!(
        !sb.root.join(".claude").exists(),
        "default layout created ~/.claude"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&p).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    // A link left by the version 1 layout, with legacy mode off, is refused with the fix.
    let sb = sandbox(&[]);
    let legacy = sb.root.join(".claude/state/session-bus-old.jsonl");
    append_raw(&legacy, &[]);
    let link = sb.root.join("state/agent-bus/buses/old/internal.jsonl");
    fs::create_dir_all(link.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&legacy, &link).unwrap();
    let b = bus(&sb.env, "old");
    let mut ev = b
        .new_event(&Identity {
            owner: "o".into(),
            ..Identity::default()
        })
        .unwrap();
    ev.msg = "x".into();
    let err = b.append(&ev, false).unwrap_err().to_string();
    assert!(err.contains("legacy: true"), "{err}");
}

#[test]
fn namespaces_are_separate_files() {
    let sb = legacy_env();
    let b = bus(&sb.env, "ns");
    post(&b, INTERNAL, "inside");
    let shared = post(&b, "shared/joint", "outside");
    let data =
        fs::read_to_string(sb.root.join("state/agent-bus/buses/ns/shared/joint.jsonl")).unwrap();
    assert!(!data.contains("inside") && data.contains("outside"));
    let legacy = fs::read_to_string(sb.root.join(".claude/state/session-bus-ns.jsonl")).unwrap();
    assert!(!legacy.contains("outside"));
    assert_eq!(b.namespaces().unwrap(), ["internal", "shared/joint"]);
    // Events leaving the party carry no host or working directory.
    let line = data.lines().next().unwrap();
    assert!(
        !line.contains("\"host\"") && !line.contains("\"cwd\""),
        "{line}"
    );
    assert_ne!(shared.party, "");
}

#[test]
fn rate_limit() {
    let sb = legacy_env();
    let mut b = bus(&sb.env, "rl");
    post(&b, INTERNAL, "same");
    let id = Identity {
        owner: "o".into(),
        ..Identity::default()
    };
    let mut ev = b.new_event(&id).unwrap();
    ev.msg = "same".into();
    let err = b.append(&ev, false).unwrap_err().to_string();
    assert!(
        err.contains("rate-limited") && err.contains("--force"),
        "{err}"
    );
    b.append(&ev, true).unwrap();
    let later = now_ms() + 2 * 60_000;
    b.clock = std::sync::Arc::new(move || later);
    let mut ev2 = b.new_event(&id).unwrap();
    ev2.msg = "same".into();
    b.append(&ev2, false).unwrap();
}

#[test]
fn rotation_keeps_link_working() {
    let sb = legacy_env();
    let b = bus(&sb.env, "rot");
    post(&b, INTERNAL, "last month");
    let legacy = sb.root.join(".claude/state/session-bus-rot.jsonl");
    let old = SystemTime::now() - Duration::from_hours(40 * 24);
    fs::File::options()
        .write(true)
        .open(&legacy)
        .unwrap()
        .set_modified(old)
        .unwrap();
    b.store_cursor(INTERNAL, "s9", 10_000).unwrap();
    post(&b, INTERNAL, "this month");

    let old_secs = i64::try_from(
        old.duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_secs(),
    )
    .unwrap();
    let month = &foremain_core::bus::time::format_ts(old_secs)[..7];
    assert!(
        sb.root
            .join(format!(".claude/state/session-bus-rot.jsonl-{month}"))
            .exists()
    );
    let data =
        fs::read_to_string(sb.root.join("state/agent-bus/buses/rot/internal.jsonl")).unwrap();
    assert!(!data.contains("last month") && data.contains("this month"));
    // A stored cursor past the end of the rotated file restarts at 0.
    let c = b.load_cursor(INTERNAL, "s9").unwrap();
    let (recs, _) = b.read(INTERNAL, c).unwrap();
    assert_eq!(recs.len(), 1);
    assert_eq!(recs[0].event.msg, "this month");
}

#[test]
fn cursor_round_trip() {
    let sb = legacy_env();
    let b = bus(&sb.env, "cur");
    assert_eq!(b.load_cursor("shared/joint", "a/b c").unwrap(), 0);
    b.store_cursor("shared/joint", "a/b c", 42).unwrap();
    assert_eq!(b.load_cursor("shared/joint", "a/b c").unwrap(), 42);
    let p = b.layout.cursor_file("shared/joint", "a/b c").unwrap();
    assert!(
        p.ends_with("cursors/cur/shared/joint/a_b_c"),
        "{}",
        p.display()
    );
    assert_eq!(fs::read_to_string(p).unwrap(), "42\n");
}

#[test]
fn partial_last_line_is_not_consumed() {
    let sb = legacy_env();
    let b = bus(&sb.env, "part");
    post(&b, INTERNAL, "whole");
    let legacy = sb.root.join(".claude/state/session-bus-part.jsonl");
    let mut f = fs::OpenOptions::new().append(true).open(&legacy).unwrap();
    std::io::Write::write_all(&mut f, br#"{"ts":"2026-11-11T00:00:00Z","level":"info""#).unwrap();
    let (recs, end) = b.read(INTERNAL, 0).unwrap();
    assert_eq!(recs.len(), 1);
    assert_eq!(end, recs[0].line.len() as u64 + 1);
}

#[test]
fn config() {
    let mut sb = sandbox(&[]);
    let c = location::load_config(&sb.env).unwrap();
    assert!(!c.legacy, "legacy mode must be off by default");
    assert_eq!(c.party, "");
    write(
        &sb.root.join("config/agent-bus/config.yaml"),
        "party: acme\nmachine: box\nlegacy: true\n",
    );
    let c = location::load_config(&sb.env).unwrap();
    assert_eq!(
        (c.party.as_str(), c.machine.as_str(), c.legacy),
        ("acme", "box", true)
    );
    sb.env.set("FOREMAIN_BUS_LEGACY", "0");
    assert!(!location::load_config(&sb.env).unwrap().legacy);
    sb.env.set("FOREMAIN_BUS_PARTY", "Bad Party");
    assert!(
        location::load_config(&sb.env).is_err(),
        "invalid party accepted"
    );
}

/// The shared-namespace rule lives in `ops`, so every door that posts
/// through it (CLI, MCP, commands foremAIn runs) inherits it.
#[test]
fn ops_refuses_shared_posts_without_approval() {
    use foremain_bus::ops::{self, PostOpts};
    let sb = sandbox(&[("FOREMAIN_BUS_PARTY", "acme")]);
    let b = bus(&sb.env, "rule");
    let id = Identity {
        owner: "o".into(),
        session_id: "s1".into(),
        party: "acme".into(),
        ..Identity::default()
    };
    let mut o = PostOpts {
        ns: "shared/x".into(),
        msg: "m".into(),
        ..PostOpts::default()
    };
    let err = ops::post(&b, &id, &o).unwrap_err().to_string();
    assert!(err.contains("refused"), "{err}");
    assert_eq!(b.size("shared/x").unwrap(), 0);
    o.shared_ok = true;
    let ev = ops::post(&b, &id, &o).unwrap();
    assert!(ops::ack(&b, &id, "shared/x", &ev.id, "", false).is_err());
    assert!(!ops::shared_approved(&foremain_bus::Env::from_pairs([(
        "FOREMAIN_BUS_SHARED",
        "0"
    )])));
    assert!(ops::shared_approved(&foremain_bus::Env::from_pairs([(
        "FOREMAIN_BUS_MCP_SHARED",
        "1"
    )])));
}

/// A structured message (one JSON object, such as `claim.v1`) posted with
/// recipients keeps its text: the recipients go in `to`, and the version 1
/// `TO ...:` prefix, which would break the JSON, is only for plain text.
#[test]
fn a_structured_message_with_recipients_keeps_its_text() {
    use foremain_bus::ops::{self, PostOpts};
    let sb = sandbox(&[("FOREMAIN_BUS_PARTY", "acme")]);
    let b = bus(&sb.env, "structured");
    let id = Identity {
        owner: "o".into(),
        session_id: "s1".into(),
        party: "acme".into(),
        ..Identity::default()
    };
    let mut c = foremain_core::claim::Claim::new("issue:7", foremain_core::claim::Action::Nudge);
    c.idle_secs = Some(90);
    let msg = foremain_core::claim::claim_event(&c);
    let ev = ops::post(
        &b,
        &id,
        &PostOpts {
            topic: "claim".into(),
            msg: msg.clone(),
            to: vec!["session:s2".into(), "party:acme".into()],
            ..PostOpts::default()
        },
    )
    .unwrap();
    assert_eq!(ev.msg, msg);
    assert_eq!(ev.to, ["session:s2", "party:acme"]);
    let (recs, _) = b.read(INTERNAL, 0).unwrap();
    let back = foremain_core::claim::claim_of(&recs[0].event).expect("still a claim");
    assert_eq!(back, c);

    // Plain text keeps the version 1 prefix its readers look for.
    let plain = ops::post(
        &b,
        &id,
        &PostOpts {
            msg: "hello".into(),
            to: vec!["session:s2".into()],
            force: true,
            ..PostOpts::default()
        },
    )
    .unwrap();
    assert_eq!(plain.msg, "TO session s2: hello");
}
