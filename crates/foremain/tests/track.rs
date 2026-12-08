//! `foremain track`: behaviour beyond the `work` parity scenarios, including
//! each deliberate change from `work`.

use crate::inproc;

use std::fs;

use inproc::Fixture;

const TD: &str = ".foremain/tracks";

fn active(name: &str) -> String {
    format!("{TD}/tracks/{name}.yaml")
}

fn done(name: &str) -> String {
    format!("{TD}/recently_completed/{name}.yaml")
}

const RECORD: &str = "name: demo\nowner: tester\npicked_up_at: 2026-05-21T13:00:00Z\nlast_activity_at: 2026-05-21T14:00:00Z\nstatus: active\n";

#[test]
fn without_a_marker_foremain_uses_its_own_layout_and_work_keeps_its_own() {
    let f = Fixture::new();
    let r = f.run(&["track", "pickup", "demo"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(f.exists(&active("demo")));
    assert_eq!(f.read(&format!("{TD}/_schema_version")), "2\n");
    let r = f.work(&["pickup", "other"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(f.exists("docs/project/active-work/tracks/other.yaml"));
}

#[test]
fn without_a_marker_existing_v1_records_are_read_in_place() {
    let f = Fixture::new();
    f.write("docs/project/active-work/tracks/demo.yaml", RECORD);
    let r = f.run(&["track", "list"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(r.out.contains("demo"), "{}", r.out);
    assert!(r.err.contains("foremain config migrate"), "{}", r.err);
    let r = f.run(&["config", "show"]);
    assert!(
        r.out.contains("inferred from docs/project/active-work"),
        "{}",
        r.out
    );
    assert!(
        r.out.contains("tracker_dir: docs/project/active-work"),
        "{}",
        r.out
    );
    // Nothing is written into the repo.
    assert!(!f.exists(".foremain.yaml"));
    assert!(!f.exists(".foremain"));
    // Records already in foremAIn's own layout win over the inference.
    f.write(
        ".foremain/tracks/tracks/mine.yaml",
        &RECORD.replace("demo", "mine"),
    );
    let r = f.run(&["track", "list"]);
    assert!(
        r.out.contains("mine") && !r.out.contains("demo"),
        "{}",
        r.out
    );
}

#[test]
fn a_v2_marker_decides_the_tracker_dir() {
    let f = Fixture::new();
    f.write(
        ".foremain.yaml",
        "schema_version: 2\ntracker_dir: coord/tracks\n",
    );
    assert_eq!(f.run(&["track", "pickup", "demo"]).code, 0);
    assert!(f.exists("coord/tracks/tracks/demo.yaml"));
    // A broken marker stops every command, with the fix.
    f.write(
        ".foremain.yaml",
        "schema_version: 2\ntracker_dir: ../outside\n",
    );
    let r = f.run(&["track", "list"]);
    assert_eq!(r.code, 1);
    assert!(
        r.err.contains("leaves the repo") && r.err.contains("fix:"),
        "{}",
        r.err
    );
}

#[test]
fn unknown_fields_survive_update_and_are_carried_into_the_release() {
    let f = Fixture::new();
    f.write(
        &active("demo"),
        &format!("{RECORD}harness: codex\nbaseline:\n  result: pass\n  commit: 540e1234\n"),
    );
    let r = f.run(&["track", "update", "demo", "--status", "review"]);
    assert_eq!(r.code, 0, "{}", r.err);
    let text = f.read(&active("demo"));
    assert!(
        text.ends_with(
            "status: review\nharness: codex\nbaseline:\n  result: pass\n  commit: 540e1234\n"
        ),
        "{text}"
    );
    let r = f.run(&["track", "release", "demo", "--allow-unmerged", "fixture"]);
    assert_eq!(r.code, 0, "{}", r.err);
    let text = f.read(&done("demo"));
    assert!(text.contains("harness: codex\nbaseline:\n"), "{text}");
}

#[test]
fn release_never_replaces_an_earlier_release_of_the_same_name() {
    let f = Fixture::new();
    f.write(&active("demo"), RECORD);
    let earlier = "name: demo\nowner: o\npicked_up_at: 2026-01-01T00:00:00Z\nreleased_at: 2026-01-02T00:00:00Z\nsummary: |\n  Keep me.\n";
    f.write(&done("demo"), earlier);
    let r = f.run(&["track", "release", "demo", "--allow-unmerged", "x"]);
    assert_eq!(r.code, 1);
    assert!(
        r.err.contains("earlier release") && r.err.contains("demo-1"),
        "{}",
        r.err
    );
    assert_eq!(f.read(&done("demo")), earlier);
    assert_eq!(f.read(&active("demo")), RECORD);
    // The pickup of a name with an earlier release warns ahead of time.
    let f = Fixture::new();
    f.write(&done("demo"), earlier);
    let r = f.run(&["track", "pickup", "demo"]);
    assert_eq!(r.code, 0);
    assert!(r.err.contains("earlier release"), "{}", r.err);
}

#[test]
fn names_that_cannot_be_record_files_are_refused() {
    let f = Fixture::new();
    for bad in ["_schema", ".hidden", "a/b", ".."] {
        let r = f.run(&["track", "pickup", bad]);
        assert_eq!(r.code, 1, "{bad}");
        assert!(r.err.contains("cannot be a track name"), "{bad}: {}", r.err);
    }
    let r = f.run(&["track", "pickup", ""]);
    assert_ne!(r.code, 0);
    assert!(!f.exists(&format!("{TD}/tracks")));
}

#[test]
fn commit_without_paths_lists_the_shared_index_and_commits_nothing() {
    let f = Fixture::new();
    f.write(&active("demo"), RECORD);
    f.write("mine.txt", "x\n");
    f.write("theirs.txt", "y\n");
    f.git(&["add", "theirs.txt"]);
    let head = f.git(&["rev-parse", "HEAD"]);
    let r = f.run(&["track", "commit", "demo", "-m", "feat: x"]);
    assert_eq!(r.code, 1);
    for want in [
        "--paths is required",
        "staged now:",
        "theirs.txt",
        "untracked now:",
        "mine.txt",
        "fix:",
    ] {
        assert!(r.err.contains(want), "missing {want:?}: {}", r.err);
    }
    assert_eq!(f.git(&["rev-parse", "HEAD"]), head);
    let r = f.run(&["track", "commit", "demo", "--paths", "mine.txt"]);
    assert_eq!(r.code, 1);
    assert!(r.err.contains("a message is required"), "{}", r.err);
}

#[test]
fn commit_takes_repeated_or_comma_separated_paths() {
    let f = Fixture::new();
    f.write(&active("demo"), RECORD);
    for p in ["a.txt", "b.txt", "c.txt", "left.txt"] {
        f.write(p, p);
    }
    f.git(&["add", "a.txt", "b.txt", "c.txt", "left.txt"]);
    let r = f.run(&[
        "track",
        "commit",
        "demo",
        "-m",
        "feat: three",
        "--paths",
        "a.txt,b.txt",
        "--paths",
        "c.txt",
    ]);
    assert_eq!(r.code, 0, "{}", r.err);
    let files = f.git(&["show", "--name-only", "--format=", "HEAD"]);
    assert_eq!(files, "a.txt\nb.txt\nc.txt\n");
    assert!(
        f.git(&["log", "-1", "--format=%B"])
            .contains("[track: demo]")
    );
    assert!(
        f.read(&active("demo"))
            .contains("last_activity_at: 2026-06-01T12:00:00Z")
    );
}

#[test]
fn commit_takes_a_new_file_named_in_paths() {
    let f = Fixture::new();
    f.write(&active("demo"), RECORD);
    f.write("new.txt", "fresh\n");
    f.write("other.txt", "not mine\n");
    let r = f.run(&[
        "track",
        "commit",
        "demo",
        "-m",
        "feat: new",
        "--paths",
        "new.txt",
    ]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(
        f.git(&["show", "--name-only", "--format=", "HEAD"]),
        "new.txt\n"
    );
    assert!(f.git(&["status", "--porcelain"]).contains("?? other.txt"));
}

#[test]
fn lint_reports_every_problem_with_a_fix() {
    let f = Fixture::new();
    f.write(&active("ok"), "name: ok\nowner: a\nstatus: active\n");
    let r = f.run(&["track", "lint"]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert!(
        r.out
            .contains("1 record(s) under .foremain/tracks, 0 problem(s)"),
        "{}",
        r.out
    );

    f.write(&active("dup"), "name: dup\nnotes: a\nnotes: b\n");
    f.write(&active("copy"), "name: original\n");
    f.write(&done("noname"), "owner: a\n");
    f.write(
        &format!("{TD}/queued/item.yaml"),
        "name: item\nwhy: a\nwhy: b\n",
    );
    f.write(&format!("{TD}/clusters/c.yaml"), "name: other\n");
    f.write(
        &format!("{TD}/file_claims/abcd__x.yaml"),
        "path: x\nowner: a\n",
    );
    f.write(&format!("{TD}/_schema_version"), "9\n");
    let r = f.run(&["track", "lint"]);
    assert_eq!(r.code, 1);
    for want in [
        "tracks/dup.yaml: duplicate entry with key \"notes\"",
        "merge the two values into one key",
        "tracks/copy.yaml: record name \"original\" does not match",
        "recently_completed/noname.yaml: record has no name",
        "queued/item.yaml: duplicate entry",
        "clusters/c.yaml: record name \"other\" does not match",
        "_schema_version: layout version \"9\"",
        "6 problem(s)",
        "\nwhy: ",
    ] {
        assert!(r.out.contains(want), "missing {want:?}:\n{}", r.out);
    }
    assert!(!r.out.contains("file_claims"), "{}", r.out);

    let r = f.run(&["ci", "track-lint", "--json"]);
    assert_eq!(r.code, 1);
    let v: serde_json::Value = serde_json::from_str(&r.out).unwrap();
    assert_eq!(v["ok"], false);
    assert_eq!(v["findings"].as_array().unwrap().len(), 6);
    assert!(v["findings"][0]["fix"].as_str().is_some());
}

#[test]
fn reads_skip_a_broken_record_loudly_and_writes_refuse() {
    let f = Fixture::new();
    f.write(&active("dup"), "name: dup\nnotes: a\nnotes: b\n");
    f.write(&active("ok"), "name: ok\nowner: a\npicked_up_at: 2026-05-01T00:00:00Z\nlast_activity_at: 2026-05-01T00:00:00Z\nstatus: active\n");
    let r = f.run(&["track", "list"]);
    assert_eq!(r.code, 0);
    assert!(r.out.contains("\nok\ta\tactive"), "{}", r.out);
    assert!(
        r.err.contains("skipping .foremain/tracks/tracks/dup.yaml"),
        "{}",
        r.err
    );
    for args in [
        &["track", "pickup", "new"][..],
        &["track", "update", "ok", "--status", "x"],
        &["track", "release", "ok", "--allow-unmerged", "x"],
    ] {
        let r = f.run(args);
        assert_eq!(r.code, 1, "{args:?}");
        assert!(r.err.contains("dup.yaml"), "{args:?}: {}", r.err);
    }
    assert_eq!(f.read(&active("dup")), "name: dup\nnotes: a\nnotes: b\n");
}

#[test]
fn json_output_for_list_and_check_stale() {
    let f = Fixture::new();
    f.write(
        &active("demo"),
        &format!("{RECORD}scope: [a, b]\nextra_field: 3\n"),
    );
    let r = f.run(&["track", "list", "--json"]);
    assert_eq!(r.code, 0);
    let v: serde_json::Value = serde_json::from_str(&r.out).unwrap();
    assert_eq!(v[0]["name"], "demo");
    assert_eq!(v[0]["scope"][1], "b");
    assert_eq!(v[0]["extra_field"], 3);
    let r = f.run(&["track", "check-stale", "--json"]);
    assert_eq!(r.code, 1);
    let v: serde_json::Value = serde_json::from_str(&r.out).unwrap();
    assert_eq!(v[0]["name"], "demo");
    assert!(v[0]["hours"].as_f64().unwrap() > 24.0);
    let r = f.run(&["track", "check-stale", "--threshold", "soon"]);
    assert_eq!(r.code, 1);
    assert!(r.err.contains("not a duration"), "{}", r.err);
}

#[test]
fn a_writer_waits_for_the_lock_held_by_another() {
    let f = Fixture::new();
    let common = f.root.join(".git");
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(common.join("foremain-tracks.lock"))
        .unwrap();
    lock.lock().unwrap();
    let release = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(300));
        drop(lock);
    });
    let started = std::time::Instant::now();
    let r = f.run(&["track", "pickup", "demo"]);
    release.join().unwrap();
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(started.elapsed() >= std::time::Duration::from_millis(250));
    assert!(f.exists(&active("demo")));
}

#[test]
fn a_leftover_worktree_gets_a_non_destructive_hint() {
    let f = Fixture::new();
    f.git(&[
        "worktree",
        "add",
        "-q",
        "-b",
        "track/demo",
        ".foremain/worktrees/demo",
    ]);
    f.write(&active("demo"), &format!("{RECORD}mode: master\n"));
    let r = f.run(&["track", "release", "demo", "--allow-unmerged", "x"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(r.err.contains("git branch -d track/demo"), "{}", r.err);
    assert!(!r.err.contains("branch -D"), "{}", r.err);
    assert!(f.exists(".foremain/worktrees/demo"));
}

#[test]
fn whoami_needs_no_repo_and_start_needs_one() {
    let dir = tempfile::tempdir().unwrap();
    let r = inproc::run(dir.path(), &["track", "whoami"], false);
    assert_eq!((r.code, r.out.as_str()), (0, "alice\n"));
    // `start` is built (tests/track_start.rs); outside a repo it refuses.
    let r = inproc::run(dir.path(), &["track", "start", "x", "--no-launch"], false);
    assert_eq!(r.code, 1);
    assert!(r.err.contains("not inside a git worktree"), "{}", r.err);
}

#[test]
fn the_work_alias_takes_only_work_verbs() {
    use std::ffi::OsString;
    let to = |v: &[&str]| v.iter().map(OsString::from).collect::<Vec<_>>();
    assert_eq!(
        foremain::work_alias(to(&["work", "pickup", "x", "--note", "y"])).unwrap(),
        to(&["foremain", "track", "pickup", "x", "--note", "y"])
    );
    assert_eq!(
        foremain::work_alias(to(&["work"])).unwrap(),
        to(&["foremain", "track", "--help"])
    );
    for (verb, why) in [
        ("bus", "is `foremain bus` now"),
        ("cluster", "dropped"),
        ("migrate", "dropped"),
        ("nope", "not a `work` verb"),
    ] {
        let e = foremain::work_alias(to(&["work", verb])).unwrap_err();
        assert!(e.contains(why), "{verb}: {e}");
    }
}

#[test]
fn release_with_no_merge_proof_needs_a_reason() {
    // Regression: when the merge check could not run (no such branch here,
    // no remote) the release went through and recorded the work as done.
    let f = Fixture::new();
    f.write(&active("demo"), RECORD);
    let r = f.run(&["track", "release", "demo"]);
    assert_eq!(r.code, 1, "{}", r.err);
    assert!(r.err.contains("the merge check could not run"), "{}", r.err);
    assert!(r.err.contains("--allow-unmerged"), "{}", r.err);
    assert_eq!(f.read(&active("demo")), RECORD, "nothing changed");
    assert!(!f.exists(&done("demo")));
    let r = f.run(&[
        "track",
        "release",
        "demo",
        "--allow-unmerged",
        "landed by hand",
    ]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(
        r.err
            .contains("released with --allow-unmerged: landed by hand"),
        "{}",
        r.err
    );
    assert!(f.exists(&done("demo")));
}

const AUTH: &str = "fn a() {}\nfn check(t: &T) -> bool {\n    t.expires_at > now()\n}\n";
const CLAIM: &str = "code: src/auth.rs:3 `t.expires_at > now()` rejects expired tokens";

/// `track update demo --done-when <item> [--evidence <evidence>]`.
fn done_when(f: &Fixture, item: &str, evidence: &str) -> inproc::Run {
    let mut args = vec!["track", "update", "demo", "--done-when", item];
    if !evidence.is_empty() {
        args.extend(["--evidence", evidence]);
    }
    f.run(&args)
}

/// A fixture with `src/auth.rs` committed and an active `demo` track.
fn with_auth() -> Fixture {
    let f = Fixture::new();
    f.write("src/auth.rs", AUTH);
    f.git(&["add", "src/auth.rs"]);
    f.git(&["commit", "-q", "-m", "auth"]);
    f.write(&active("demo"), RECORD);
    f
}

#[test]
fn release_refuses_done_when_items_without_evidence() {
    let f = with_auth();
    for (item, evidence) in [
        ("tests pass", ""),
        ("expired tokens are rejected", CLAIM),
        ("ci green", "ran: gh pr checks 7 -> all checks passed"),
        ("docs", ""),
    ] {
        let r = done_when(&f, item, evidence);
        assert_eq!(r.code, 0, "{}", r.err);
    }
    let text = f.read(&active("demo"));
    assert!(
        text.contains("done_when:\n  - item: tests pass\n  - item: expired tokens"),
        "{text}"
    );
    let r = done_when(&f, "docs", "it works");
    assert_eq!(r.code, 1, "evidence must have a checkable form");
    assert!(
        r.err.contains("not evidence") && r.err.contains("fix:"),
        "{}",
        r.err
    );

    let r = f.run(&["track", "release", "demo"]);
    assert_eq!(r.code, 1);
    assert!(r.err.contains("2 done-when item(s)"), "{}", r.err);
    assert!(
        r.err.contains("tests pass: no evidence") && r.err.contains("docs: no evidence"),
        "{}",
        r.err
    );
    assert!(
        r.err.contains("why:") && r.err.contains("fix:"),
        "{}",
        r.err
    );
    assert!(!f.exists(&done("demo")));
}

#[test]
fn release_rechecks_cited_evidence_at_head_and_keeps_it() {
    let f = with_auth();
    for (item, evidence) in [
        ("tests pass", "test: auth::expired_is_rejected"),
        ("expired tokens are rejected", CLAIM),
        ("docs", "read: src/auth.rs:9"),
    ] {
        let r = done_when(&f, item, evidence);
        assert_eq!(r.code, 0, "{}", r.err);
    }
    let r = f.run(&["track", "release", "demo"]);
    assert!(
        r.err.contains("docs: src/auth.rs has 4 lines"),
        "a cited line must exist: {}",
        r.err
    );

    done_when(&f, "docs", "read: src/auth.rs:2");
    // A code claim whose cited lines changed no longer counts.
    f.write("src/auth.rs", &format!("// header\n{AUTH}"));
    f.git(&["commit", "-q", "-am", "header"]);
    let r = f.run(&["track", "release", "demo"]);
    assert!(
        r.err.contains("expired tokens are rejected: lines 3-3"),
        "{}",
        r.err
    );

    done_when(
        &f,
        "expired tokens are rejected",
        &CLAIM.replace(":3 ", ":4 "),
    );
    // Every item holds: the release goes on to the merge check.
    let r = f.run(&["track", "release", "demo"]);
    assert!(r.err.contains("the merge check could not run"), "{}", r.err);
    let r = f.run(&["track", "release", "demo", "--allow-unmerged", "fixture"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(
        f.read(&done("demo"))
            .contains("code: src/auth.rs:4 `t.expires_at > now()`"),
        "the evidence is kept in the release"
    );
}

#[test]
fn commit_takes_the_activity_bump_and_leaves_the_tree_clean() {
    let f = Fixture::new();
    f.write(&active("demo"), RECORD);
    f.git(&["add", "-A"]);
    f.git(&["commit", "-q", "-m", "start demo"]);
    f.write("work.txt", "done\n");
    let r = f.run(&[
        "track",
        "commit",
        "demo",
        "-m",
        "feat: work",
        "--paths",
        "work.txt",
    ]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(
        f.git(&["show", "--name-only", "--format=", "HEAD"]),
        format!("{TD}/_schema_version\n{}\nwork.txt\n", active("demo"))
    );
    assert!(
        f.git(&["show", &format!("HEAD:{}", active("demo"))])
            .contains("last_activity_at: 2026-06-01T12:00:00Z")
    );
    assert_eq!(f.git(&["status", "--porcelain"]), "");
}

#[test]
fn a_failed_commit_puts_the_record_and_its_index_entry_back() {
    let f = Fixture::new();
    f.write(&active("demo"), RECORD);
    f.git(&["add", "-A"]);
    f.git(&["commit", "-q", "-m", "start demo"]);
    f.git(&["config", "core.hooksPath", ".git/hooks"]);
    let hook = f.write(".git/hooks/pre-commit", "#!/bin/sh\nexit 1\n");
    let mut perm = fs::metadata(&hook).unwrap().permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut perm, 0o755);
    fs::set_permissions(&hook, perm).unwrap();
    f.write("work.txt", "done\n");
    let head = f.git(&["rev-parse", "HEAD"]);
    let r = f.run(&[
        "track",
        "commit",
        "demo",
        "-m",
        "feat: work",
        "--paths",
        "work.txt",
    ]);
    assert_ne!(r.code, 0);
    assert_eq!(f.git(&["rev-parse", "HEAD"]), head);
    assert_eq!(f.read(&active("demo")), RECORD);
    let status = f.git(&["status", "--porcelain"]);
    assert!(!status.contains("tracks/demo.yaml"), "{status}");
}
