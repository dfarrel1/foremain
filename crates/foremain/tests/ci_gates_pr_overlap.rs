//! `foremain ci instructions-size`, `foremain ci agent-refs` (today's
//! `ci/check-claude-md-size.sh` and `ci/check-no-agent-references.sh`) and
//! `foremain pr overlap` (today's `pr-overlap`), on fixture repositories.

use crate::common;

use std::fs;

use common::Fx;

#[test]
fn instructions_size_passes_under_the_trip_line_and_fails_over_it() {
    let fx = Fx::new();
    let r = fx.newrepo("size");
    let out = fx.run(&r, &["ci", "instructions-size"]);
    assert_eq!(out.code, Some(0));
    assert!(out.out.contains("no instruction files"));
    fs::write(r.join("AGENTS.md"), format!("{}\nshort\n", "x".repeat(300))).unwrap();
    let out = fx.run(&r, &["ci", "instructions-size"]);
    assert_eq!(out.code, Some(0), "{}", out.all());
    let out = fx.run(
        &r,
        &["ci", "instructions-size", "--trip", "100", "--target", "50"],
    );
    assert_eq!(out.code, Some(1));
    assert!(out.err.contains("over the 100 trip line"), "{}", out.err);
    assert!(out.err.contains("fix: curate it to 50 bytes"));
    assert!(out.err.contains("   300  L1"));
}

fn vendor_url() -> String {
    ["https://", "claude", ".ai/chat/x"].concat()
}

#[test]
fn agent_refs_tree_staged_commits_allow_and_census() {
    let fx = Fx::new();
    let r = fx.newrepo("refs");
    fx.commit(&r, "src/a.txt", "plain\n", "a");
    let out = fx.run(&r, &["ci", "agent-refs"]);
    assert_eq!(out.code, Some(0), "{}", out.all());

    fx.commit(&r, "src/b.txt", &format!("see {}\n", vendor_url()), "b");
    fx.commit(
        &r,
        "CLAUDE.md",
        &format!("{}\n", vendor_url()),
        "allowed by name",
    );
    let out = fx.run(&r, &["ci", "agent-refs"]);
    assert_eq!(out.code, Some(1), "{}", out.all());
    assert!(out.out.contains("REFUSED  src/b.txt:1:"), "{}", out.out);
    assert!(
        !out.out.contains("CLAUDE.md"),
        "instruction files are allowed"
    );
    assert!(out.err.contains("fix: "));

    fs::create_dir_all(r.join(".foremain")).unwrap();
    fs::write(r.join(".foremain/agent-refs-allow"), "# tooling\nsrc/b*\n").unwrap();
    assert_eq!(
        fx.run(&r, &["ci", "agent-refs"]).code,
        Some(0),
        "allow-list glob"
    );

    fs::write(r.join("src/c.txt"), "Claude-Session: abc\n").unwrap();
    fx.git(&r, &["add", "src/c.txt"]);
    let out = fx.run(&r, &["ci", "agent-refs", "--staged"]);
    assert_eq!(out.code, Some(1));
    assert!(out.out.contains("src/c.txt:1: Claude-Session:"));
    fx.git(&r, &["reset", "-q", "src/c.txt"]);

    let base = fx.git(&r, &["rev-parse", "HEAD"]);
    fx.git(
        &r,
        &[
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "subject\n\nClaude-Session: abc",
        ],
    );
    let range = format!("{}..HEAD", base.trim());
    let out = fx.run(&r, &["ci", "agent-refs", "--commits", &range]);
    assert_eq!(out.code, Some(1), "{}", out.all());
    assert!(out.out.contains("commit "));
    let out = fx.run(&r, &["ci", "agent-refs", "--commits", &range, "--census"]);
    assert_eq!(out.code, Some(0));
    assert!(out.out.contains("census: 1 reference(s)"));
}

/// Two open pull requests on origin branches: one conflicts with trunk,
/// both change one file; a third names a branch that was never fetched.
#[test]
fn pr_overlap_conflicts_shared_files_branch_overlap_and_unknown() {
    let fx = Fx::new();
    fx.fake_gh();
    let r = fx.newrepo("ov");
    fx.commit(&r, "shared.txt", "base\n", "base");
    fx.git(&r, &["push", "-q", "origin", "main"]);
    for (b, content) in [("one", "one\n"), ("two", "two\n")] {
        fx.git(&r, &["checkout", "-q", "-b", b, "main"]);
        fx.commit(&r, "shared.txt", content, b);
        fx.commit(&r, &format!("{b}.txt"), "x", b);
        fx.git(&r, &["push", "-q", "origin", b]);
    }
    fx.git(&r, &["checkout", "-q", "main"]);
    fx.commit(&r, "shared.txt", "trunk moved\n", "trunk");
    fx.git(&r, &["push", "-q", "origin", "main"]);
    fx.gh_answer(
        "open",
        r#"[{"number":1,"headRefName":"one"},{"number":2,"headRefName":"two"},{"number":3,"headRefName":"from-a-fork"}]"#,
    );
    let out = fx.run(&r, &["pr", "overlap"]);
    assert_eq!(out.code, Some(0), "{}", out.all());
    assert!(
        out.out.contains("CONFLICTS-WITH-TRUNK #1 one"),
        "{}",
        out.out
    );
    assert!(out.out.contains("CONFLICTS-WITH-TRUNK #2 two"));
    assert!(out.out.contains("SHARED shared.txt: #1 #2"));
    assert!(out.out.contains("UNKNOWN #3 from-a-fork"));
    assert!(
        !out.out.contains("one.txt"),
        "a file only one PR changes is not shared"
    );

    fx.git(&r, &["checkout", "-q", "-b", "mine", "main"]);
    fx.commit(&r, "two.txt", "mine", "mine");
    fx.git(&r, &["checkout", "-q", "main"]);
    let out = fx.run(&r, &["pr", "overlap", "mine"]);
    assert!(out.out.contains("OVERLAP #2 two.txt"), "{}", out.out);
    assert!(!out.out.contains("SHARED"));
}

#[test]
fn pr_overlap_without_gh_refuses() {
    let fx = Fx::new();
    fx.forge_is_github();
    let r = fx.newrepo("ov");
    let out = fx.run(&r, &["pr", "overlap"]);
    assert_eq!(out.code, Some(2));
    assert!(out.err.contains("gh not found on PATH"));
}
