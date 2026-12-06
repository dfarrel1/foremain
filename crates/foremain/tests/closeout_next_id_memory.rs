//! Parity for `foremain closeout check`, `foremain next-id` and
//! `foremain memory seed|budget`: the closeout-check, next-id and
//! aw-seed-memories cases of today's agent-tools suite
//! (`agent-tools/tests/run.sh`), replayed on fixture repositories.

use crate::common;

use std::fs;

use common::Fx;

// --- closeout check -------------------------------------------------------

/// Today: "no gh is NOT a pass", "repo from origin".
#[test]
fn closeout_without_gh_is_not_a_pass_and_names_the_repo() {
    let fx = Fx::new();
    fx.forge_is_github();
    let r = fx.newrepo("close");
    let out = fx.run(&r, &["closeout", "check"]);
    assert_eq!(out.code, Some(1), "{}", out.all());
    let first = out.out.lines().next().unwrap_or_default();
    assert!(
        first.starts_with("==> closeout check on ") && first.ends_with("/close.origin"),
        "{first}"
    );
    assert!(
        out.out
            .contains("NOT RUN (not a pass): gh not found on PATH"),
        "{}",
        out.out
    );
    assert!(out.out.contains("REPO NOT CLEAN"));
}

/// Today: "dirt is OUTSTANDING".
#[test]
fn closeout_dirt_is_outstanding() {
    let fx = Fx::new();
    let r = fx.newrepo("close");
    fs::write(r.join("dirt"), "x").unwrap();
    let out = fx.run(&r, &["closeout", "check"]);
    assert!(
        out.out.contains("OUTSTANDING: 1 uncommitted"),
        "{}",
        out.out
    );
}

/// With every check able to run and nothing left, the verdict is clean;
/// a linked worktree, an open PR and key material each make it not clean.
#[test]
fn closeout_clean_then_each_leftover() {
    let fx = Fx::new();
    fx.fake_gh();
    let r = fx.newrepo("close");
    let scratch = fx.p("scratch");
    fs::create_dir(&scratch).unwrap();
    let s = scratch.to_str().unwrap();
    let out = fx.run(&r, &["closeout", "check", "--scratch", s]);
    assert_eq!(out.code, Some(0), "{}", out.all());
    assert!(out.out.contains("REPO CLEAN"));
    assert!(
        out.out.contains("open items"),
        "the classification rules are printed"
    );

    let wt = fx.p("close-wt-a");
    fx.git(
        &r,
        &[
            "worktree",
            "add",
            "-q",
            wt.to_str().unwrap(),
            "-b",
            "track/a",
        ],
    );
    fx.gh_answer(
        "open",
        r#"[{"number":4,"title":"a change","headRefName":"track/a"}]"#,
    );
    fs::write(
        scratch.join("id_test"),
        ["-----BEGIN ", "OPENSSH PRIVATE KEY-----\n"].concat(),
    )
    .unwrap();
    let out = fx.run(&r, &["closeout", "check", "--scratch", s, "--json"]);
    assert_eq!(out.code, Some(1), "{}", out.all());
    let v: serde_json::Value = serde_json::from_str(&out.out).expect("json");
    assert_eq!(v["clean"], false);
    let status = |id: &str| {
        v["checks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == id)
            .unwrap()["status"]
            .clone()
    };
    assert_eq!(status("worktrees"), "outstanding");
    assert_eq!(status("open-prs"), "outstanding");
    assert_eq!(status("keys"), "outstanding");
    assert_eq!(status("uncommitted"), "pass");
    assert_eq!(status("track"), "skipped");
}

/// `--track`: a merged track branch still on the remote is outstanding,
/// judged by content (a squash merge makes a new commit).
#[test]
fn closeout_track_branch_judged_by_content() {
    let fx = Fx::new();
    fx.fake_gh();
    let r = fx.newrepo("close");
    fx.git(&r, &["checkout", "-q", "-b", "track/t"]);
    fx.commit(&r, "t.txt", "t", "track work");
    fx.git(&r, &["push", "-q", "origin", "track/t"]);
    fx.git(&r, &["checkout", "-q", "main"]);
    fs::write(r.join("t.txt"), "t").unwrap();
    fx.git(&r, &["add", "t.txt"]);
    fx.git(&r, &["commit", "-q", "-m", "squashed"]);
    fx.git(&r, &["push", "-q", "origin", "main"]);
    fx.gh_answer(
        "all",
        r#"[{"number":9,"state":"MERGED","title":"track work"}]"#,
    );
    let out = fx.run(
        &r,
        &[
            "closeout",
            "check",
            "--track",
            "t",
            "--scratch",
            fx.tmp.to_str().unwrap(),
        ],
    );
    assert_eq!(out.code, Some(1), "{}", out.all());
    assert!(
        out.out
            .contains("track/t is still on origin; its content is in main"),
        "{}",
        out.out
    );
    assert!(out.out.contains("fix: git push origin --delete track/t"));
    assert!(out.out.contains("#9 MERGED track work"));
    assert!(
        !out.out.contains("is not released"),
        "no open record yet: {}",
        out.out
    );

    // An open record (phase 1's layout: <tracker_dir>/tracks/<name>.yaml),
    // read with phase 1's parser.
    let pickup = fx.run(&r, &["track", "pickup", "t"]);
    assert_eq!(pickup.code, Some(0), "{}", pickup.all());
    let out = fx.run(
        &r,
        &[
            "closeout",
            "check",
            "--track",
            "t",
            "--scratch",
            fx.tmp.to_str().unwrap(),
        ],
    );
    assert!(
        out.out
            .contains(".foremain/tracks/tracks/t.yaml is not released (status "),
        "{}",
        out.out
    );
}

// --- next-id --------------------------------------------------------------

/// Today: "sees the unmerged branch's ADR", "next finding", "`adr_dir` from
/// the marker". Deliberate change: the next ADR prints zero-padded (`0010`),
/// the way its file is named.
#[test]
fn next_id_sees_unmerged_branches_and_the_marker_layout() {
    let fx = Fx::new();
    let r = fx.newrepo("ids");
    fx.commit(&r, "docs/adr/0007-a.md", "", "a");
    fx.commit(&r, "docs/findings/F-012-x.md", "", "x");
    fx.git(&r, &["push", "-q", "origin", "main"]);
    fx.git(&r, &["checkout", "-q", "-b", "side"]);
    fx.commit(&r, "docs/adr/0009-b.md", "", "b");
    fx.git(&r, &["push", "-q", "origin", "side"]);
    fx.git(&r, &["checkout", "-q", "main"]);
    fx.git(&r, &["branch", "-q", "-D", "side"]);
    fx.git(&r, &["fetch", "-q", "origin"]);
    let out = fx.run(&r, &["next-id"]);
    assert!(out.out.contains("ADR      0010\n"), "{}", out.all());
    assert!(out.out.contains("finding  F-013\n"));
    assert_eq!(fx.run(&r, &["next-id", "adr"]).out, "0010\n");
    assert_eq!(fx.run(&r, &["next-id", "finding"]).out, "F-013\n");

    fs::create_dir_all(r.join(".claude")).unwrap();
    fs::write(
        r.join(".claude/agent-workflow.yaml"),
        "adr_dir: records/decisions\n",
    )
    .unwrap();
    fx.commit(&r, "records/decisions/0040-c.md", "", "c");
    fx.git(&r, &["push", "-q", "origin", "main"]);
    assert_eq!(fx.run(&r, &["next-id", "adr"]).out, "0041\n");
    // A version 2 marker without schema_version is refused by the one
    // marker reader, with its fix, rather than read loosely.
    fs::write(
        r.join(".foremain.yaml"),
        "records:\n  adr_dir: records/decisions\n",
    )
    .unwrap();
    let out = fx.run(&r, &["next-id", "adr"]);
    assert_eq!(out.code, Some(2), "{}", out.all());
    assert!(out.err.contains(".foremain.yaml"), "{}", out.err);
    assert!(out.err.contains("fix"), "{}", out.err);
    fs::write(
        r.join(".foremain.yaml"),
        "schema_version: 2\nrecords:\n  adr_dir: records/decisions\n",
    )
    .unwrap();
    assert_eq!(
        fx.run(&r, &["next-id", "adr"]).out,
        "0041\n",
        "the version 2 nested key"
    );
}

/// Two different documents under one number is a collision; merged wins.
#[test]
fn next_id_collisions() {
    let fx = Fx::new();
    let r = fx.newrepo("ids");
    fx.commit(&r, "docs/adr/0003-x.md", "", "x");
    fx.git(&r, &["push", "-q", "origin", "main"]);
    fx.git(&r, &["checkout", "-q", "-b", "other", "HEAD~1"]);
    fx.commit(&r, "docs/adr/0003-y.md", "", "y");
    fx.git(&r, &["push", "-q", "origin", "other"]);
    let out = fx.run(&r, &["next-id", "--collisions"]);
    assert!(out.out.contains("ADR 0003"), "{}", out.out);
    assert!(
        out.out
            .lines()
            .any(|l| l.contains(" x ") || (l.contains('x') && l.contains("MERGED"))),
        "{}",
        out.out
    );
    assert!(out.out.contains("unmerged moves to a free number"));
    let out = fx.run(&r, &["next-id", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&out.out).unwrap();
    assert_eq!(v["collisions"][0]["id"], "0003");
}

#[test]
fn next_id_unknown_kind_refuses_with_the_fix() {
    let fx = Fx::new();
    let r = fx.newrepo("ids");
    let out = fx.run(&r, &["next-id", "measurement"]);
    assert_eq!(out.code, Some(2));
    assert!(out.err.contains("fix: foremain next-id adr"));
}

// --- memory ---------------------------------------------------------------

fn memory_dir(fx: &Fx, repo: &std::path::Path) -> std::path::PathBuf {
    let slug: String = repo
        .display()
        .to_string()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    fx.home.join(".claude/projects").join(slug).join("memory")
}

/// Today: "files seeded", "index lines added", "never overwrites", "no
/// duplicate index lines".
#[test]
fn memory_seed_adds_once_and_never_overwrites() {
    let fx = Fx::new();
    let r = fx.newrepo("seed");
    let mem = memory_dir(&fx, &r);
    let out = fx.run(&r, &["memory", "seed"]);
    assert_eq!(out.code, Some(0), "{}", out.all());
    assert!(
        mem.join("feedback_main_worktree_readonly.md").is_file(),
        "{}",
        out.out
    );
    let lines = |p: &std::path::Path| {
        fs::read_to_string(p)
            .unwrap()
            .lines()
            .filter(|l| l.starts_with("- ["))
            .count()
    };
    assert_eq!(lines(&mem.join("MEMORY.md")), 8);
    fs::write(mem.join("feedback_bus_post_at_release.md"), "mine").unwrap();
    fx.run(&r, &["memory", "seed"]);
    assert_eq!(
        fs::read_to_string(mem.join("feedback_bus_post_at_release.md")).unwrap(),
        "mine"
    );
    assert_eq!(lines(&mem.join("MEMORY.md")), 8);
    let out = fx.run(
        &r,
        &[
            "memory",
            "seed",
            "--dry-run",
            "--dir",
            fx.p("elsewhere").to_str().unwrap(),
        ],
    );
    assert!(out.out.contains("would add"));
    assert!(!fx.p("elsewhere").exists(), "dry run writes nothing");
}

#[test]
fn memory_budget_flags_over_cap_and_names_the_heaviest_lines() {
    let fx = Fx::new();
    let dir = fx.p("mem");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("a.md"), "x").unwrap();
    let mut idx = String::from("- [a](a.md) — short\n- [gone](gone.md) — missing file\n");
    idx.push_str(&format!("- [fat]({}.md) — {}\n", "a", "y".repeat(400)));
    fs::write(dir.join("MEMORY.md"), &idx).unwrap();
    let d = dir.to_str().unwrap();
    let out = fx.run(&fx.root, &["memory", "budget", "--dir", d]);
    assert_eq!(out.code, Some(0), "{}", out.all());
    assert!(out.out.contains("dangling link: gone.md"));
    let out = fx.run(
        &fx.root,
        &["memory", "budget", "--dir", d, "--cap-bytes", "100"],
    );
    assert_eq!(out.code, Some(1), "{}", out.all());
    assert!(out.out.contains("OVER CAP"));
    assert!(
        out.out.contains("L3"),
        "the heaviest line is named: {}",
        out.out
    );
}
