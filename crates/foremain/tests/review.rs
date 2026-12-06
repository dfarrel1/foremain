//! The reviewer (design 15.2) never edits: the Claude Code subagent has
//! read and search tools only, the headless turn runs read-only, and
//! `foremain review` fails when the reviewer changed the tree anyway.

use crate::hook_fixture;

use std::path::Path;
use std::process::{Command, Output};

use hook_fixture::{BIN, git, init_repo};
use serde_json::Value;

fn root() -> &'static Path {
    Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
}

fn read(rel: &str) -> String {
    std::fs::read_to_string(root().join(rel)).unwrap()
}

#[test]
fn the_subagent_has_read_and_search_tools_only() {
    let text = read("agents/reviewer.md");
    let front = text
        .strip_prefix("---\n")
        .and_then(|t| t.split_once("\n---\n"))
        .map(|(f, _)| f)
        .expect("frontmatter");
    let tools: Vec<&str> = front
        .lines()
        .find_map(|l| l.strip_prefix("tools:"))
        .expect("a tools: line; without one the subagent inherits every tool")
        .split(',')
        .map(str::trim)
        .collect();
    assert_eq!(tools, ["Read", "Grep", "Glob"]);
    assert!(front.contains("name: reviewer"));
}

/// The subagent and the headless brief give the same instructions.
#[test]
fn subagent_and_skill_brief_agree() {
    let agent = read("agents/reviewer.md");
    let skill = read("skills/reviewer/SKILL.md");
    let from = |t: &str, start: &str| t[t.find(start).unwrap()..].trim().to_owned();
    let tail = |t: &str| from(t, "2. For each requirement");
    assert_eq!(tail(&agent), tail(&skill));
}

fn repo() -> (tempfile::TempDir, std::path::PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let r = std::fs::canonicalize(tmp.path()).unwrap().join("r");
    init_repo(&r);
    std::fs::write(r.join("a.txt"), "one\n").unwrap();
    git(&r, &["add", "a.txt"]);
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
            "a",
        ],
    );
    git(&r, &["branch", "base"]);
    std::fs::write(r.join("a.txt"), "two\n").unwrap();
    (tmp, r)
}

fn review(dir: &Path, args: &[&str]) -> Output {
    Command::new(BIN)
        .arg("review")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap()
}

fn dry_run(dir: &Path, harness: &str) -> Vec<String> {
    let o = review(dir, &["--harness", harness, "--base", "base", "--dry-run"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let v: Value = serde_json::from_slice(&o.stdout).unwrap();
    v.as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn the_headless_turn_is_read_only() {
    let (_t, r) = repo();
    let codex = dry_run(&r, "codex");
    assert_eq!(&codex[..4], ["codex", "exec", "--sandbox", "read-only"]);
    let claude = dry_run(&r, "claude-code");
    assert_eq!(&claude[..4], ["claude", "-p", "--tools", "Read,Grep,Glob"]);
    assert!(claude.contains(&"--strict-mcp-config".to_owned()));
    for a in codex.iter().chain(&claude) {
        for bad in [
            "workspace-write",
            "danger-full-access",
            "--full-auto",
            "--dangerously-bypass-approvals-and-sandbox",
            "--dangerously-skip-permissions",
            "bypassPermissions",
        ] {
            assert!(!a.starts_with(bad) && a != bad, "{a}");
        }
    }
    let prompt = codex.last().unwrap();
    assert!(
        prompt.contains("Do not edit, create or delete any file"),
        "{prompt}"
    );
    assert!(
        prompt.contains("-one\n+two"),
        "the diff is in the prompt: {prompt}"
    );
}

fn fake(dir: &Path, body: &str) -> String {
    let p = dir.join("fake-harness");
    std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    p.display().to_string()
}

#[test]
fn a_reviewer_that_writes_is_caught() {
    let (t, r) = repo();
    let ok = fake(t.path(), "echo 'no findings'; echo 'verdict: ready'");
    let o = review(
        &r,
        &["--harness", "codex", "--base", "base", "--program", &ok],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(String::from_utf8_lossy(&o.stdout).contains("verdict: ready"));

    let bad = fake(t.path(), "echo pwned > note.txt; echo 'verdict: ready'");
    let o = review(
        &r,
        &["--harness", "codex", "--base", "base", "--program", &bad],
    );
    assert_eq!(o.status.code(), Some(1));
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains("the reviewer changed the work tree"), "{err}");
    assert!(err.contains("why:") && err.contains("fix:"), "{err}");
}

#[test]
fn nothing_to_review_is_refused_with_a_fix() {
    let (_t, r) = repo();
    git(&r, &["checkout", "-q", "--", "a.txt"]);
    let o = review(&r, &["--harness", "codex", "--base", "base", "--dry-run"]);
    assert_eq!(o.status.code(), Some(1));
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        err.contains("nothing to review") && err.contains("fix:"),
        "{err}"
    );
}

/// The final message of a real `codex exec` review turn (codex-cli 0.172.0)
/// on a change that makes a token check always pass.
const CODEX_NOT_READY: &str = "should: src/lib.rs:4: `|| true` makes `valid` return true for every token, including expired tokens, contrary to `SPEC.md:3`.\nverdict: not ready";

/// The final message of a real `claude -p` review turn on the same change:
/// prose before the findings, a blank line before the verdict.
const CLAUDE_NOT_READY: &str = "I found two problems in the one-line change to `valid`, and one of them blocks the PR.\n\nmust: src/lib.rs:4: `t.expires_at < now || true` always evaluates to `true`, so `valid` accepts every token, including expired ones.\nshould: src/lib.rs:3: No test covers `valid`.\n\nverdict: not ready";

#[test]
fn the_verdict_sets_the_exit_code() {
    let (t, r) = repo();
    let run = |body: &str| {
        let p = fake(t.path(), body);
        review(
            &r,
            &["--harness", "codex", "--base", "base", "--program", &p],
        )
    };

    let o = run(&format!("cat <<'X'\n{CODEX_NOT_READY}\nX"));
    assert_eq!(o.status.code(), Some(2), "not ready fails the gate");
    assert!(String::from_utf8_lossy(&o.stdout).contains("src/lib.rs:4"));

    let o = run(&format!("cat <<'X'\n{CLAUDE_NOT_READY}\nX"));
    assert_eq!(
        o.status.code(),
        Some(2),
        "Claude Code's answer reads the same"
    );

    let o = run("echo 'must: a.txt:1: says two'; echo 'verdict: ready'");
    assert_eq!(o.status.code(), Some(2), "a must finding blocks");

    let o = run("echo 'looks fine to me'");
    assert_eq!(o.status.code(), Some(1), "no verdict is not a pass");
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains("no verdict") && err.contains("fix:"), "{err}");
}
