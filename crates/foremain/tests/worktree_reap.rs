//! Parity for `foremain worktree reap`: every worktree-reap case of
//! today's agent-tools suite (`agent-tools/tests/run.sh`), replayed on
//! fixture repositories, plus the cases design 13.2 adds (failed fetch,
//! snapshot failure, proven pull request, removal failure, live process,
//! no confirmation). Where the design deliberately changed behavior, the
//! test says so.

use crate::common;

use std::fs;

use common::{Fx, age};

/// Today: "merged worktree planned REAP", "dirty worktree held", "dry run
/// removes nothing", "--apply reaps merged", "--apply keeps the dirty one".
#[test]
fn merged_reaps_dirty_holds_dry_run_changes_nothing() {
    let fx = Fx::new();
    let r = fx.newrepo("reap");
    fx.git(
        &r,
        &[
            "worktree",
            "add",
            "-q",
            ".wt/done",
            "-b",
            "track/done",
            "origin/main",
        ],
    );
    fx.git(
        &r,
        &[
            "worktree",
            "add",
            "-q",
            ".wt/wip",
            "-b",
            "track/wip",
            "origin/main",
        ],
    );
    fs::write(r.join(".wt/wip/f"), "x").unwrap();
    let out = fx.run(&r, &["worktree", "reap"]);
    assert_eq!(out.code, Some(0), "{}", out.all());
    assert!(out.has_row("REAP", "track/done"), "{}", out.out);
    assert!(out.has_row("HOLD", "track/wip"), "{}", out.out);
    assert!(out.row("track/wip").contains("1 untracked file(s) (f)"));
    assert!(out.out.contains("dry run: nothing changed"));
    assert!(r.join(".wt/done").is_dir(), "dry run removed a worktree");

    let out = fx.run(&r, &["worktree", "reap", "--apply", "--yes"]);
    assert_eq!(out.code, Some(0), "{}", out.all());
    assert!(!r.join(".wt/done").exists(), "merged worktree not reaped");
    assert!(
        !fx.git_ok(
            &r,
            &["show-ref", "--verify", "--quiet", "refs/heads/track/done"]
        ),
        "merged branch not deleted"
    );
    assert!(r.join(".wt/wip/f").is_file(), "dirty worktree touched");
    let snaps: Vec<_> = fs::read_dir(r.join(".git/foremain/reap-snapshots"))
        .unwrap()
        .collect();
    assert_eq!(
        snaps.len(),
        1,
        "a bundle is written before a branch is deleted"
    );
}

/// Today (M1): "no remote trunk, not REAP", "dir kept", "branch kept",
/// "no remote, idle, still kept".
#[test]
fn no_remote_is_unknown_and_holds() {
    let fx = Fx::new();
    let r = fx.p("reap-noremote");
    fs::create_dir(&r).unwrap();
    fx.git(&r, &["init", "-q"]);
    fx.git(&r, &["commit", "-q", "--allow-empty", "-m", "init"]);
    let wt = fx.p("reap-noremote-wt");
    fx.git(
        &r,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "track/x",
            wt.to_str().unwrap(),
        ],
    );
    fx.commit(&wt, "f", "hi", "unpushed");
    let out = fx.run(&r, &["worktree", "reap", "--apply", "--yes"]);
    assert!(!out.has_row("REAP", "track/x"), "{}", out.out);
    assert!(out.has_row("HOLD", "track/x"));
    assert!(
        out.row("track/x").contains("merge state unknown"),
        "{}",
        out.out
    );
    assert!(wt.join("f").is_file());
    assert!(fx.git_ok(
        &r,
        &["show-ref", "--verify", "--quiet", "refs/heads/track/x"]
    ));
    age(&wt);
    let out = fx.run(
        &r,
        &["worktree", "reap", "--apply", "--yes", "--idle-days", "1"],
    );
    assert!(out.has_row("HOLD", "track/x"), "{}", out.out);
    assert!(wt.join("f").is_file(), "no remote, idle: still kept");
}

/// Design 13.2: a failed fetch is an unknown merge state, even when a stale
/// remote-tracking ref says merged.
#[test]
fn failed_fetch_holds_even_a_merged_worktree() {
    let fx = Fx::new();
    let r = fx.newrepo("reap-fetchfail");
    fx.git(
        &r,
        &[
            "worktree",
            "add",
            "-q",
            ".wt/m",
            "-b",
            "track/m",
            "origin/main",
        ],
    );
    fx.git(
        &r,
        &[
            "remote",
            "set-url",
            "origin",
            fx.p("gone.git").to_str().unwrap(),
        ],
    );
    let out = fx.run(&r, &["worktree", "reap", "--apply", "--yes"]);
    assert!(out.has_row("HOLD", "track/m"), "{}", out.all());
    assert!(
        out.row("track/m").contains("fetch of origin/main failed"),
        "{}",
        out.out
    );
    assert!(r.join(".wt/m").is_dir());
}

/// Today (M2/M3), "reap-snap": an old branch with uncommitted work while
/// every commit fails (broken signing). Today's tool snapshotted tracked
/// edits and pushed the commits; the design holds any change and never
/// pushes or commits, so the parity is that nothing is lost, nothing is
/// published, and no commit is made.
#[test]
fn uncommitted_work_with_broken_signing_holds_and_publishes_nothing() {
    let fx = Fx::new();
    let r = fx.newrepo("reap-snap");
    let w = fx.p("reap-snap-wt");
    fx.git(
        &r,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "track/y",
            w.to_str().unwrap(),
            "origin/main",
        ],
    );
    fs::write(w.join("g"), "work").unwrap();
    fx.git(&w, &["add", "g"]);
    fx.git_env(
        &w,
        &["commit", "-q", "-m", "old"],
        &[
            ("GIT_AUTHOR_DATE", "2026-01-01T00:00:00"),
            ("GIT_COMMITTER_DATE", "2026-01-01T00:00:00"),
        ],
    );
    fs::write(w.join("precious.txt"), "uncommitted precious edit").unwrap();
    let mut cfg = fs::read_to_string(&fx.gitconfig).unwrap();
    cfg.push_str("[commit]\n\tgpgsign = true\n[user]\n\tsigningkey = DEADBEEFNOTAKEY\n");
    fs::write(&fx.gitconfig, cfg).unwrap();

    let out = fx.run(
        &r,
        &["worktree", "reap", "--apply", "--yes", "--idle-days", "1"],
    );
    assert!(out.has_row("HOLD", "track/y"), "{}", out.all());
    assert!(out.row("track/y").contains("untracked"), "{}", out.out);
    assert!(w.join("precious.txt").is_file(), "untracked file survives");
    assert!(!out.out.contains("REAPED"), "never says reaped on a hold");

    fs::remove_file(w.join("precious.txt")).unwrap();
    fs::write(w.join("g"), "edited tracked file").unwrap();
    let out = fx.run(&r, &["worktree", "reap", "--idle-days", "1"]);
    assert!(
        out.row("track/y").contains("idle 0d"),
        "fresh edit on an old branch is not idle: {}",
        out.out
    );

    age(&w);
    let out = fx.run(
        &r,
        &["worktree", "reap", "--apply", "--yes", "--idle-days", "1"],
    );
    assert!(
        out.has_row("HOLD", "track/y"),
        "any change holds: {}",
        out.out
    );
    assert!(out.row("track/y").contains("1 changed file(s) (g)"));
    assert_eq!(
        fs::read_to_string(w.join("g")).unwrap(),
        "edited tracked file",
        "edit survives"
    );
    let origin = fx.p("reap-snap.origin.git");
    assert!(
        !fx.git_ok(
            &origin,
            &["rev-parse", "--verify", "--quiet", "refs/heads/track/y"]
        ),
        "nothing pushed"
    );
    assert_eq!(
        fx.git(&r, &["rev-list", "--count", "track/y"]).trim(),
        "2",
        "no commit made"
    );
    assert_eq!(
        fx.git(&r, &["for-each-ref", "refs/reap-snapshots/"]),
        "",
        "no snapshot commit or ref"
    );
}

/// Today: "gitignored file is HOLD", "survives", "--allow-ignored reaps it".
#[test]
fn gitignored_files_hold_until_allowed() {
    let fx = Fx::new();
    let r = fx.newrepo("reap-ign");
    fx.commit(&r, ".gitignore", ".env\n", "ign");
    fx.git(&r, &["push", "-q", "origin", "main"]);
    fx.git(
        &r,
        &[
            "worktree",
            "add",
            "-q",
            ".wt/m",
            "-b",
            "track/m",
            "origin/main",
        ],
    );
    fs::write(r.join(".wt/m/.env"), "SECRET=1").unwrap();
    let out = fx.run(&r, &["worktree", "reap", "--apply", "--yes"]);
    assert!(out.has_row("HOLD", "track/m"), "{}", out.all());
    assert!(
        out.row("track/m")
            .contains("1 gitignored path(s) exist only here (.env)")
    );
    assert!(r.join(".wt/m/.env").is_file());
    let out = fx.run(
        &r,
        &["worktree", "reap", "--apply", "--yes", "--allow-ignored"],
    );
    assert_eq!(out.code, Some(0), "{}", out.all());
    assert!(!r.join(".wt/m").exists(), "--allow-ignored reaps it");
}

/// Today: "locked worktree not deleted", "branch kept on failed removal".
/// The design reads the lock and holds instead of trying.
#[test]
fn locked_worktree_holds() {
    let fx = Fx::new();
    let r = fx.newrepo("reap-lock");
    fx.git(
        &r,
        &[
            "worktree",
            "add",
            "-q",
            ".wt/l",
            "-b",
            "track/l",
            "origin/main",
        ],
    );
    fx.commit(&r.join(".wt/l"), "inside-locked", "keep", "old");
    fx.git(&r, &["push", "-q", "origin", "track/l"]);
    fx.git(&r, &["worktree", "lock", ".wt/l"]);
    age(&r.join(".wt/l"));
    let out = fx.run(
        &r,
        &["worktree", "reap", "--apply", "--yes", "--idle-days", "1"],
    );
    assert!(out.has_row("HOLD", "track/l"), "{}", out.all());
    assert!(out.row("track/l").contains("locked"));
    assert!(r.join(".wt/l/inside-locked").is_file());
    assert!(fx.git_ok(
        &r,
        &["show-ref", "--verify", "--quiet", "refs/heads/track/l"]
    ));
}

/// Today: "removal failure reported", no rm -rf fallback. A worktree git
/// cannot remove (a read-only directory inside) is reported as FAILED, the
/// branch is kept, and the run exits 1.
#[cfg(unix)]
#[test]
fn failed_removal_is_reported_never_forced() {
    use std::os::unix::fs::PermissionsExt;
    if common::is_root() {
        return;
    }
    let fx = Fx::new();
    let r = fx.newrepo("reap-fail");
    fx.commit(&r, "ro/f", "x", "ro");
    fx.git(&r, &["push", "-q", "origin", "main"]);
    fx.git(
        &r,
        &[
            "worktree",
            "add",
            "-q",
            ".wt/f",
            "-b",
            "track/f",
            "origin/main",
        ],
    );
    let ro = r.join(".wt/f/ro");
    fs::set_permissions(&ro, fs::Permissions::from_mode(0o555)).unwrap();
    let out = fx.run(&r, &["worktree", "reap", "--apply", "--yes"]);
    fs::set_permissions(&ro, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(out.code, Some(1), "{}", out.all());
    assert!(out.out.contains("FAILED   track/f"), "{}", out.out);
    assert!(out.out.contains("no forced removal"));
    assert!(
        ro.join("f").is_file(),
        "the file git could not remove is still there"
    );
    assert!(
        fx.git_ok(
            &r,
            &["show-ref", "--verify", "--quiet", "refs/heads/track/f"]
        ),
        "branch kept"
    );
}

/// Design 13.2: a snapshot that cannot be written stops that worktree.
#[test]
fn snapshot_failure_leaves_worktree_and_branch() {
    let fx = Fx::new();
    let r = fx.newrepo("reap-snapfail");
    fx.git(
        &r,
        &[
            "worktree",
            "add",
            "-q",
            ".wt/s",
            "-b",
            "track/s",
            "origin/main",
        ],
    );
    fs::write(
        r.join(".git/foremain"),
        "a file where the snapshot directory goes",
    )
    .unwrap();
    let out = fx.run(&r, &["worktree", "reap", "--apply", "--yes"]);
    assert_eq!(out.code, Some(1), "{}", out.all());
    assert!(
        out.out
            .contains("SKIP     track/s: could not write the snapshot bundle"),
        "{}",
        out.out
    );
    assert!(r.join(".wt/s").is_dir());
    assert!(fx.git_ok(
        &r,
        &["show-ref", "--verify", "--quiet", "refs/heads/track/s"]
    ));
}

/// Design 13.2: `-D` only after a merged pull request with this exact tip;
/// a squash merge that git cherry cannot see.
#[test]
fn squash_merge_proven_by_pr_force_deletes_after_snapshot() {
    let fx = Fx::new();
    fx.fake_gh();
    let r = fx.newrepo("reap-squash");
    let w = r.join(".wt/q");
    fx.git(
        &r,
        &[
            "worktree",
            "add",
            "-q",
            ".wt/q",
            "-b",
            "track/q",
            "origin/main",
        ],
    );
    fx.commit(&w, "a", "1", "one");
    fx.commit(&w, "b", "2", "two");
    fx.git(&r, &["push", "-q", "origin", "track/q"]);
    // The squash commit lands on main through a second clone.
    let other = fx.p("other");
    fx.git(
        &fx.root,
        &[
            "clone",
            "-q",
            fx.p("reap-squash.origin.git").to_str().unwrap(),
            other.to_str().unwrap(),
        ],
    );
    fs::write(other.join("a"), "1").unwrap();
    fs::write(other.join("b"), "2").unwrap();
    fx.git(&other, &["add", "a", "b"]);
    fx.git(&other, &["commit", "-q", "-m", "squashed (#7)"]);
    fx.git(&other, &["push", "-q", "origin", "main"]);
    let tip = fx.git(&r, &["rev-parse", "track/q"]);
    fx.gh_answer(
        "merged",
        &format!("[{{\"number\":7,\"headRefOid\":\"{}\"}}]", tip.trim()),
    );

    let out = fx.run(&r, &["worktree", "reap"]);
    assert!(out.has_row("REAP", "track/q"), "{}", out.all());
    assert!(
        out.row("track/q")
            .contains("merged pull request #7 has this tip")
    );
    let out = fx.run(&r, &["worktree", "reap", "--apply", "--yes"]);
    assert_eq!(out.code, Some(0), "{}", out.all());
    assert!(!w.exists());
    assert!(!fx.git_ok(
        &r,
        &["show-ref", "--verify", "--quiet", "refs/heads/track/q"]
    ));
    assert!(
        out.out
            .contains("merged pull request #7 has its tip (snapshot:"),
        "{}",
        out.out
    );
    let bundle = fs::read_dir(r.join(".git/foremain/reap-snapshots"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let heads = fx.git(&r, &["bundle", "list-heads", bundle.to_str().unwrap()]);
    assert!(
        heads.contains(tip.trim()),
        "the bundle holds the deleted tip"
    );
}

/// Without a proven PR, a branch git cherry calls merged is deleted only
/// with `git branch -d`; when git refuses, the branch is kept and the
/// person is told how to delete it.
#[test]
fn cherry_merged_without_pr_uses_branch_d_and_keeps_on_refusal() {
    let fx = Fx::new();
    let r = fx.newrepo("reap-cherry");
    let w = r.join(".wt/c");
    fx.git(&r, &["worktree", "add", "-q", ".wt/c", "-b", "track/c"]);
    fx.commit(&w, "c", "1", "change");
    let sha = fx.git(&w, &["rev-parse", "HEAD"]);
    // Trunk moves first, so the picked commit is a new object.
    fx.commit(&r, "other", "o", "trunk moved");
    fx.git(&r, &["cherry-pick", sha.trim()]);
    fx.git(&r, &["push", "-q", "origin", "main"]);
    let out = fx.run(&r, &["worktree", "reap", "--apply", "--yes"]);
    assert_eq!(out.code, Some(0), "{}", out.all());
    assert!(!w.exists());
    assert!(
        out.out
            .contains("kept branch track/c: git does not see it merged"),
        "{}",
        out.out
    );
    assert!(out.out.contains("git branch -D track/c"));
    assert!(fx.git_ok(
        &r,
        &["show-ref", "--verify", "--quiet", "refs/heads/track/c"]
    ));
}

/// An unmerged branch fully pushed and idle: the clean worktree goes, the
/// branch stays.
#[test]
fn idle_pushed_unmerged_is_reclaimed_branch_kept() {
    let fx = Fx::new();
    let r = fx.newrepo("reap-reclaim");
    let w = r.join(".wt/p");
    fx.git(
        &r,
        &[
            "worktree",
            "add",
            "-q",
            ".wt/p",
            "-b",
            "track/p",
            "origin/main",
        ],
    );
    fx.commit(&w, "p", "1", "pushed, not merged");
    fx.git(&r, &["push", "-q", "origin", "track/p"]);
    age(&w);
    let out = fx.run(&r, &["worktree", "reap"]);
    assert!(
        out.has_row("HOLD", "track/p"),
        "no --idle-days, no reclaim: {}",
        out.out
    );
    let out = fx.run(
        &r,
        &["worktree", "reap", "--apply", "--yes", "--idle-days", "1"],
    );
    assert_eq!(out.code, Some(0), "{}", out.all());
    assert!(out.out.contains("RECLAIMED  track/p"), "{}", out.out);
    assert!(!w.exists());
    assert!(fx.git_ok(
        &r,
        &["show-ref", "--verify", "--quiet", "refs/heads/track/p"]
    ));
}

/// Today's live-process rule: a worktree that is a running process's
/// current directory is never touched.
#[test]
fn worktree_in_use_by_a_process_is_kept() {
    let fx = Fx::new();
    let r = fx.newrepo("reap-live");
    fx.git(
        &r,
        &[
            "worktree",
            "add",
            "-q",
            ".wt/u",
            "-b",
            "track/u",
            "origin/main",
        ],
    );
    let mut child = std::process::Command::new("sleep")
        .arg("30")
        .current_dir(r.join(".wt/u"))
        .spawn()
        .unwrap();
    let out = fx.run(&r, &["worktree", "reap", "--apply", "--yes"]);
    let _ = child.kill();
    let _ = child.wait();
    assert!(out.has_row("KEEP", "track/u"), "{}", out.all());
    assert!(out.row("track/u").contains("in use by running process"));
    assert!(r.join(".wt/u").is_dir());
}

/// A detached HEAD in the trunk is reaped (no branch); a directory already
/// gone is pruned and its merged branch deleted with `-d`; the current
/// directory is never touched.
#[test]
fn detached_gone_and_current_directory() {
    let fx = Fx::new();
    let r = fx.newrepo("reap-misc");
    fx.git(
        &r,
        &["worktree", "add", "-q", "--detach", ".wt/d", "origin/main"],
    );
    fx.git(
        &r,
        &[
            "worktree",
            "add",
            "-q",
            ".wt/g",
            "-b",
            "track/g",
            "origin/main",
        ],
    );
    fx.git(
        &r,
        &[
            "worktree",
            "add",
            "-q",
            ".wt/here",
            "-b",
            "track/here",
            "origin/main",
        ],
    );
    fs::remove_dir_all(r.join(".wt/g")).unwrap();
    let out = fx.run(
        &r.join(".wt/here"),
        &["worktree", "reap", "--apply", "--yes"],
    );
    assert_eq!(out.code, Some(0), "{}", out.all());
    assert!(
        out.out
            .lines()
            .any(|l| l.starts_with("REAP") && l.contains("(detached")),
        "{}",
        out.out
    );
    assert!(out.has_row("KEEP", "track/here"));
    assert!(!r.join(".wt/d").exists());
    assert!(out.out.contains("PRUNED   track/g"));
    assert!(!fx.git_ok(
        &r,
        &["show-ref", "--verify", "--quiet", "refs/heads/track/g"]
    ));
    assert!(r.join(".wt/here").is_dir());
}

/// `--apply` with no terminal and no `--yes` refuses and changes nothing.
#[test]
fn apply_without_confirmation_refuses() {
    let fx = Fx::new();
    let r = fx.newrepo("reap-confirm");
    fx.git(
        &r,
        &[
            "worktree",
            "add",
            "-q",
            ".wt/done",
            "-b",
            "track/done",
            "origin/main",
        ],
    );
    let out = fx.run(&r, &["worktree", "reap", "--apply"]);
    assert_eq!(out.code, Some(2), "{}", out.all());
    assert!(out.err.contains("standard input is not a terminal"));
    assert!(out.err.contains("fix: "));
    assert!(r.join(".wt/done").is_dir());
}

/// `--json` prints the plan as data.
#[test]
fn json_plan() {
    let fx = Fx::new();
    let r = fx.newrepo("reap-json");
    fx.git(
        &r,
        &[
            "worktree",
            "add",
            "-q",
            ".wt/done",
            "-b",
            "track/done",
            "origin/main",
        ],
    );
    let out = fx.run(&r, &["worktree", "reap", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&out.out).expect("json");
    assert_eq!(v["rows"][0]["action"], "reap");
    assert_eq!(v["rows"][0]["branch_delete"]["mode"], "safe");
}
