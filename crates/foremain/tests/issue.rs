//! `foremain issue take|release|list|check` without a forge (design 21.5):
//! two teammates, each on their own machine (their own clone and state
//! directory), share one bare remote. Claims are files on its
//! `foremain/claims` branch. Teammate B's agent is refused an issue
//! teammate A holds, by `issue take`, `issue check`, `track start --issue`
//! and the agent hooks, and every refusal names A.

mod common;

use std::path::{Path, PathBuf};

use common::{Fx, Ran};
use serde_json::json;

struct Mate {
    clone: PathBuf,
    env: Vec<(String, String)>,
}

impl Mate {
    fn env(&self) -> Vec<(&str, &str)> {
        self.env
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect()
    }
}

fn mate(fx: &Fx, origin: &Path, name: &str, party: &str, agent: Option<&str>) -> Mate {
    let clone = fx.p(name);
    fx.git(
        &fx.root,
        &[
            "clone",
            "-q",
            origin.to_str().unwrap(),
            clone.to_str().unwrap(),
        ],
    );
    let state = fx.p(&format!("{name}-state"));
    std::fs::create_dir_all(&state).unwrap();
    let mut env = vec![
        ("FOREMAIN_OWNER".to_owned(), name.to_owned()),
        ("FOREMAIN_BUS_PARTY".to_owned(), party.to_owned()),
        ("XDG_STATE_HOME".to_owned(), state.display().to_string()),
        ("GIT_AUTHOR_NAME".to_owned(), name.to_owned()),
        ("GIT_COMMITTER_NAME".to_owned(), name.to_owned()),
        ("GIT_AUTHOR_EMAIL".to_owned(), format!("{name}@example.com")),
        (
            "GIT_COMMITTER_EMAIL".to_owned(),
            format!("{name}@example.com"),
        ),
    ];
    if let Some(session) = agent {
        env.push(("FOREMAIN_HARNESS".into(), "codex".into()));
        env.push(("FOREMAIN_SESSION_ID".into(), session.into()));
    }
    Mate { clone, env }
}

fn run(fx: &Fx, m: &Mate, dir: &Path, args: &[&str]) -> Ran {
    fx.run_env(dir, args, &m.env())
}

fn claims(fx: &Fx, origin: &Path) -> String {
    if !fx.git_ok(
        origin,
        &["rev-parse", "--verify", "-q", "refs/heads/foremain/claims"],
    ) {
        return String::new();
    }
    fx.git(origin, &["ls-tree", "--name-only", "foremain/claims"])
}

fn bus_text(state: &str) -> String {
    let mut out = String::new();
    let base = Path::new(state).join("agent-bus");
    let mut stack = vec![base];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x == "jsonl") {
                out.push_str(&std::fs::read_to_string(&p).unwrap_or_default());
            }
        }
    }
    out
}

fn state_of(m: &Mate) -> String {
    m.env
        .iter()
        .find(|(k, _)| k == "XDG_STATE_HOME")
        .map(|(_, v)| v.clone())
        .unwrap()
}

fn setup(stale_after: &str) -> (Fx, PathBuf, Mate, Mate) {
    let fx = Fx::new();
    let seed = fx.newrepo("seed");
    fx.commit(
        &seed,
        ".foremain.yaml",
        &format!("schema_version: 2\npolicies:\n  issue_stale_after: {stale_after}\n"),
        "chore: marker",
    );
    fx.git(&seed, &["push", "-q", "origin", "main"]);
    let origin = fx.p("seed.origin.git");
    let a = mate(&fx, &origin, "teammate-a", "party-a", None);
    let b = mate(&fx, &origin, "teammate-b", "party-b", Some("s-b"));
    (fx, origin, a, b)
}

#[test]
#[allow(clippy::too_many_lines, clippy::many_single_char_names)]
fn one_holder_per_issue_across_teammates_and_their_agents() {
    let (fx, origin, a, b) = setup("48h");

    // A takes the issue: a claim file on the claims branch, a claim event
    // on A's bus, and a track tied to the issue.
    let took = run(
        &fx,
        &a,
        &a.clone,
        &["issue", "take", "login-timeout", "--eta", "Friday"],
    );
    assert_eq!(took.code, Some(0), "{}", took.all());
    assert!(
        claims(&fx, &origin).contains("login-timeout.yaml"),
        "{}",
        took.all()
    );
    let wt = PathBuf::from(took.out.trim());
    assert!(
        wt.ends_with(".foremain/worktrees/issue-login-timeout"),
        "{}",
        took.out
    );
    let rec = std::fs::read_to_string(wt.join(".foremain/tracks/tracks/issue-login-timeout.yaml"))
        .unwrap();
    assert!(rec.contains("issue: login-timeout"), "{rec}");
    let bus = bus_text(&state_of(&a));
    assert!(
        bus.contains(
            r#"\"schema\":\"claim.v1\",\"subject\":\"lock:login-timeout\",\"action\":\"take\""#
        ),
        "a claim.v1 take: {bus}"
    );
    let claim = fx.git(&origin, &["show", "foremain/claims:login-timeout.yaml"]);
    assert!(
        claim.contains("owner: teammate-a") && claim.contains("party: party-a"),
        "{claim}"
    );

    // Taking your own again changes nothing.
    let again = run(
        &fx,
        &a,
        &a.clone,
        &["issue", "take", "login-timeout", "--no-track"],
    );
    assert_eq!(again.code, Some(0), "{}", again.all());
    assert!(
        again.err.contains("you already hold issue login-timeout"),
        "{}",
        again.err
    );

    // B's agent is refused by every door, and each names A.
    let t = run(&fx, &b, &b.clone, &["issue", "take", "login-timeout"]);
    assert_eq!(t.code, Some(1), "{}", t.all());
    assert!(t.err.contains("held by teammate-a"), "{}", t.err);
    assert!(
        t.err.contains("fix: ask teammate-a to release it"),
        "{}",
        t.err
    );
    let c = run(&fx, &b, &b.clone, &["issue", "check", "login-timeout"]);
    assert_eq!(c.code, Some(1), "{}", c.all());
    assert!(
        c.err
            .contains("work on issue login-timeout refused: it is held by teammate-a"),
        "{}",
        c.err
    );
    let s = run(
        &fx,
        &b,
        &b.clone,
        &[
            "track",
            "start",
            "mine",
            "--issue",
            "login-timeout",
            "--no-launch",
        ],
    );
    assert_ne!(s.code, Some(0), "{}", s.all());
    assert!(s.err.contains("held by teammate-a"), "{}", s.err);
    assert!(
        !b.clone.join(".foremain/worktrees/mine").exists(),
        "no worktree was made"
    );

    // B sees who holds what.
    let l = run(&fx, &b, &b.clone, &["issue", "list"]);
    assert_eq!(l.code, Some(0), "{}", l.all());
    assert!(l.out.contains("login-timeout\tteammate-a"), "{}", l.out);
    let free = run(&fx, &b, &b.clone, &["issue", "list", "--free"]);
    assert!(!free.out.contains("login-timeout"), "{}", free.out);

    // Only the holder releases.
    let r = run(&fx, &b, &b.clone, &["issue", "release", "login-timeout"]);
    assert_eq!(r.code, Some(1), "{}", r.all());
    assert!(
        r.err.contains("held by teammate-a, not by you"),
        "{}",
        r.err
    );
    let r = run(
        &fx,
        &a,
        &a.clone,
        &[
            "issue",
            "release",
            "login-timeout",
            "--note",
            "handing over",
        ],
    );
    assert_eq!(r.code, Some(0), "{}", r.all());
    assert!(!claims(&fx, &origin).contains("login-timeout.yaml"));
    let bus = bus_text(&state_of(&a));
    assert!(
        bus.contains(r#"\"action\":\"release\",\"reason\":\"handing over\""#),
        "{bus}"
    );

    // Now B's agent takes it; its claim names the session.
    let t = run(
        &fx,
        &b,
        &b.clone,
        &["issue", "take", "login-timeout", "--no-track"],
    );
    assert_eq!(t.code, Some(0), "{}", t.all());
    let claim = fx.git(&origin, &["show", "foremain/claims:login-timeout.yaml"]);
    assert!(
        claim.contains("owner: teammate-b") && claim.contains("session_id: s-b"),
        "{claim}"
    );

    // A's agent, still on A's track for the issue, learns the new holder
    // and its writes and commits are refused, naming B. Reads are not.
    let c = run(
        &fx,
        &a,
        &wt,
        &["issue", "check", "login-timeout", "--quiet"],
    );
    assert_eq!(c.code, Some(1), "{}", c.all());
    let hook = |input: serde_json::Value| {
        fx.run_env_stdin(
            &wt,
            &["hook", "--harness", "claude-code", "tool.before"],
            &a.env(),
            &input.to_string(),
        )
    };
    let write = hook(json!({
        "session_id": "s-a", "cwd": wt, "hook_event_name": "PreToolUse",
        "tool_name": "Write", "tool_input": {"file_path": wt.join("x.txt"), "content": "x"},
    }));
    assert_eq!(write.code, Some(2), "{}", write.all());
    assert!(write.err.contains("held by teammate-b"), "{}", write.err);
    assert!(
        write.err.contains("FOREMAIN_ALLOW=issue-claim"),
        "{}",
        write.err
    );
    let commit = hook(json!({
        "session_id": "s-a", "cwd": wt, "hook_event_name": "PreToolUse",
        "tool_name": "Bash", "tool_input": {"command": "git commit -m wip"},
    }));
    assert_eq!(commit.code, Some(2), "{}", commit.all());
    let read = hook(json!({
        "session_id": "s-a", "cwd": wt, "hook_event_name": "PreToolUse",
        "tool_name": "Bash", "tool_input": {"command": "git status"},
    }));
    assert_eq!(read.code, Some(0), "{}", read.all());
    let warn = fx.run_env_stdin(
        &wt,
        &["hook", "--harness", "claude-code", "tool.before"],
        &[a.env(), vec![("FOREMAIN_ISSUE_CHECK", "warn")]].concat(),
        &json!({
            "session_id": "s-a", "cwd": wt, "hook_event_name": "PreToolUse",
            "tool_name": "Write", "tool_input": {"file_path": wt.join("x.txt"), "content": "x"},
        })
        .to_string(),
    );
    assert_eq!(
        warn.code,
        Some(0),
        "warn mode refuses nothing: {}",
        warn.all()
    );
}

#[test]
fn a_stale_claim_nudges_its_holder() {
    let (fx, _origin, a, b) = setup("1s");
    let took = run(
        &fx,
        &a,
        &a.clone,
        &["issue", "take", "flaky-test", "--no-track"],
    );
    assert_eq!(took.code, Some(0), "{}", took.all());
    std::thread::sleep(std::time::Duration::from_secs(2));
    let t = run(&fx, &b, &b.clone, &["issue", "take", "flaky-test"]);
    assert_eq!(t.code, Some(1), "a stale claim is still held: {}", t.all());
    assert!(
        t.err
            .contains("stale: no activity for longer than 1s; teammate-a has been nudged"),
        "{}",
        t.err
    );
    let bus = bus_text(&state_of(&b));
    assert!(
        bus.contains(r#"\"action\":\"nudge\""#)
            && bus.contains(r#"\"holder\":{\"owner\":\"teammate-a\",\"party\":\"party-a\"}"#),
        "the nudge names A as holder: {bus}"
    );
}

#[test]
fn a_forge_issue_number_is_refused_on_plain_git_only_when_unparseable() {
    let (fx, _origin, a, _b) = setup("48h");
    let bad = run(&fx, &a, &a.clone, &["issue", "take", "Not An Issue"]);
    assert_eq!(bad.code, Some(1), "{}", bad.all());
    assert!(bad.err.contains("is not an issue"), "{}", bad.err);
    // A number is a fine claim name without a forge.
    let n = run(&fx, &a, &a.clone, &["issue", "take", "#12", "--no-track"]);
    assert_eq!(n.code, Some(0), "{}", n.all());
}
