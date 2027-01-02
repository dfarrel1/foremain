//! `foremain track start|status|stop` on the built binary, in a temp repo.

mod hook_fixture;

use std::path::Path;
use std::process::{Command, Output, Stdio};

use hook_fixture::{BIN, Fixture, git};
use serde_json::Value;

fn foremain(f: &Fixture, dir: &Path, args: &[&str]) -> Output {
    Command::new(BIN)
        .args(args)
        .current_dir(dir)
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", &f.home)
        .env("XDG_STATE_HOME", &f.state)
        .env("XDG_CONFIG_HOME", f.root.join("config"))
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .env("FOREMAIN_OWNER", "alice")
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

fn v2_repo(f: &Fixture, check: &str) -> std::path::PathBuf {
    let r = f.plain.clone();
    std::fs::write(
        r.join(".foremain.yaml"),
        format!("schema_version: 2\ncheck: {check}\n"),
    )
    .unwrap();
    std::fs::write(r.join(".worktreeinclude"), "local.env\n# comment\n*.key\n").unwrap();
    std::fs::write(r.join("local.env"), "X=1\n").unwrap();
    git(&r, &["add", ".foremain.yaml", ".worktreeinclude"]);
    git(
        &r,
        &[
            "-c",
            "user.email=t@example.com",
            "-c",
            "user.name=t",
            "commit",
            "-q",
            "-m",
            "marker",
        ],
    );
    r
}

#[test]
fn start_creates_worktree_picks_up_and_records_baseline() {
    let f = Fixture::new();
    let r = v2_repo(&f, "\"true\"");
    let o = foremain(&f, &r, &["track", "start", "fix-a", "--json"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let v: Value = serde_json::from_slice(&o.stdout).unwrap();
    let wt = r.join(".foremain/worktrees/fix-a");
    assert_eq!(v["worktree"], wt.display().to_string());
    assert_eq!(v["resumed"], false);
    assert_eq!(v["baseline"], "pass");
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains("copied local.env"), "{err}");
    assert!(err.contains("skipped \"*.key\""), "{err}");
    assert_eq!(
        std::fs::read_to_string(wt.join("local.env")).unwrap(),
        "X=1\n"
    );
    let rec = std::fs::read_to_string(wt.join(".foremain/tracks/tracks/fix-a.yaml")).unwrap();
    assert!(
        rec.contains("baseline:\n  result: pass\n  commit: "),
        "{rec}"
    );
    assert!(rec.contains("harness: claude-code"), "{rec}");

    // Starting again resumes the same worktree and keeps the record.
    let o = foremain(&f, &r, &["track", "start", "fix-a", "--json"]);
    let v: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["resumed"], true);
    assert_eq!(v["picked_up"], false);

    let o = foremain(&f, &wt, &["track", "status", "--json"]);
    let v: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["track"], "fix-a");
    assert_eq!(v["main_checkout"], false);
    let o = foremain(&f, &r, &["track", "status"]);
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(
        out.contains("not in a track worktree") && out.contains("fix-a:"),
        "{out}"
    );

    let o = foremain(&f, &wt, &["track", "stop"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(
        String::from_utf8_lossy(&o.stdout).trim(),
        r.display().to_string()
    );
    let rec = std::fs::read_to_string(wt.join(".foremain/tracks/tracks/fix-a.yaml")).unwrap();
    assert!(rec.contains("status: paused"), "{rec}");
}

#[test]
fn a_track_s_worktree_takes_a_lease_of_work_until_its_branch_is_merged() {
    let f = Fixture::new();
    let r = v2_repo(&f, "\"true\"");
    let o = foremain(&f, &r, &["track", "start", "fix-a", "--json", "--no-check"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let file = f.state.join("foremain/room/leases/track-fix-a.json");
    let l: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    let wt = std::fs::canonicalize(r.join(".foremain/worktrees/fix-a")).unwrap();
    assert_eq!(l["path"], wt.to_str().unwrap(), "{l}");
    assert_eq!(l["content"], "work", "{l}");
    assert_eq!(l["until"]["kind"], "branch-merged", "{l}");
    assert_eq!(l["until"]["branch"], "track/fix-a", "{l}");
    assert_eq!(l["gib"], 5, "{l}");
    // Started again, it keeps the lease it has.
    let before = std::fs::read_to_string(&file).unwrap();
    let o = foremain(&f, &r, &["track", "start", "fix-a", "--json", "--no-check"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), before);
}

#[test]
fn a_failing_baseline_is_recorded_not_fatal() {
    let f = Fixture::new();
    let r = v2_repo(&f, "\"false\"");
    let o = foremain(&f, &r, &["track", "start", "fix-b", "--json"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let v: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["baseline"], "fail");
}

#[test]
fn start_refuses_a_bad_name_and_a_foreign_directory() {
    let f = Fixture::new();
    let r = v2_repo(&f, "\"true\"");
    let o = foremain(&f, &r, &["track", "start", "../escape", "--no-launch"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains("track name"));
    std::fs::create_dir_all(r.join(".foremain/worktrees/taken")).unwrap();
    let o = foremain(&f, &r, &["track", "start", "taken", "--no-launch"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains("is not a worktree"));
}

#[test]
fn a_stale_worktree_whose_directory_is_gone_does_not_block_start() {
    let f = Fixture::new();
    let r = v2_repo(&f, "\"true\"");
    let gone = f.root.join("gone-worktree");
    git(
        &r,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "other",
            gone.to_str().unwrap(),
        ],
    );
    std::fs::remove_dir_all(&gone).unwrap();
    let o = foremain(
        &f,
        &r,
        &["track", "start", "fix-c", "--no-launch", "--json"],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let v: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["resumed"], false);
}

#[test]
fn stop_outside_a_track_says_so() {
    let f = Fixture::new();
    let o = foremain(&f, &f.plain, &["track", "stop"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains("not in a track worktree"));
}

#[test]
fn pickup_records_the_party_when_one_is_configured() {
    let f = Fixture::new();
    let r = v2_repo(&f, "\"true\"");
    let o = Command::new(BIN)
        .args(["track", "pickup", "with-party"])
        .current_dir(&r)
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", &f.home)
        .env("XDG_STATE_HOME", &f.state)
        .env("XDG_CONFIG_HOME", f.root.join("config"))
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("FOREMAIN_OWNER", "alice")
        .env("FOREMAIN_BUS_PARTY", "acme")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let rec = std::fs::read_to_string(r.join(".foremain/tracks/tracks/with-party.yaml")).unwrap();
    assert!(
        rec.contains("owner: alice\n") && rec.contains("party: acme\n"),
        "{rec}"
    );
    // Without a party configured, the record is exactly as before.
    let o = foremain(&f, &r, &["track", "pickup", "no-party"]);
    assert!(o.status.success());
    let rec = std::fs::read_to_string(r.join(".foremain/tracks/tracks/no-party.yaml")).unwrap();
    assert!(!rec.contains("party:"), "{rec}");
}

#[test]
fn list_on_main_shows_a_track_whose_record_is_only_in_its_worktree() {
    let f = Fixture::new();
    let r = v2_repo(&f, "\"true\"");
    let o = foremain(&f, &r, &["track", "start", "x", "--no-launch"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));

    let o = foremain(&f, &r, &["track", "list"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(
        out.contains("\nx (worktree only; record not on main yet)\t"),
        "{out}"
    );
    assert!(!out.contains("(no active tracks)"), "{out}");

    let o = foremain(&f, &r, &["track", "list", "--json"]);
    let v: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v[0]["name"], "x");
    assert_eq!(v[0]["worktree_only"], true);

    // Inside the worktree the record is its own: listed, not marked.
    let wt = r.join(".foremain/worktrees/x");
    let o = foremain(&f, &wt, &["track", "list", "--json"]);
    let v: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v[0]["name"], "x");
    assert!(v[0].get("worktree_only").is_none(), "{v}");
}

#[test]
fn start_without_origin_says_there_is_no_remote() {
    let f = Fixture::new();
    let r = v2_repo(&f, "\"true\"");
    let o = foremain(&f, &r, &["track", "start", "no-remote", "--no-launch"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        err.contains("note: no remote \"origin\"; starting from the local main"),
        "{err}"
    );
    assert!(!err.contains("could not fetch"), "{err}");

    // A remote that exists but cannot be fetched keeps the fetch note.
    git(
        &r,
        &[
            "remote",
            "add",
            "origin",
            &f.root.join("gone").display().to_string(),
        ],
    );
    let o = foremain(&f, &r, &["track", "start", "bad-remote", "--no-launch"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        err.contains("note: could not fetch origin/main; starting from the local main"),
        "{err}"
    );
}

#[test]
fn start_in_a_repo_never_adopted_names_foremain_adopt() {
    let f = Fixture::new();
    let o = foremain(&f, &f.plain, &["track", "start", "y", "--no-launch"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains("not adopted"), "{err}");
    assert!(err.contains("fix: run foremain adopt"), "{err}");

    let r = v2_repo(&f, "\"true\"");
    let o = foremain(&f, &r, &["track", "start", "z", "--no-launch"]);
    assert!(!String::from_utf8_lossy(&o.stderr).contains("not adopted"));
}
