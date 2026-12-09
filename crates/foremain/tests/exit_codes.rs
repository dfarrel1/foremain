//! The exit code each kind of failure returns, in one table (refactor plan
//! step 1.3), matching `foremain_core::refusal::Exit` since step C4b: 1 for a
//! refusal, a failure or a check that found problems, 2 for a usage error or
//! a command designed and not built, 3 for a time limit. Any change to a code
//! fails here.
//!
//! Every row runs the built binary in a hermetic world (`common::Fx`). A run
//! of the test reports every row that differs, not only the first.

mod common;

use std::fs;

use common::Fx;

/// Where a row runs.
#[derive(Clone, Copy)]
enum At {
    /// A repository with a pushed `main` (`Fx::newrepo`).
    Repo,
    /// A directory that is not in a git worktree.
    Plain,
}

struct Row {
    what: &'static str,
    at: At,
    args: &'static [&'static str],
    stdin: Option<&'static str>,
    want: i32,
}

const fn row(what: &'static str, args: &'static [&'static str], want: i32) -> Row {
    Row {
        what,
        at: At::Repo,
        args,
        stdin: None,
        want,
    }
}

const ROWS: &[Row] = &[
    // Usage errors.
    row("unknown command", &["nosuch"], 2),
    row("unknown flag", &["doctor", "--nosuch"], 2),
    row("group without a verb", &["track"], 2),
    row("missing required argument", &["wait", "file"], 2),
    row(
        "value not in the list",
        &["wait", "pr", "1", "sometimes"],
        2,
    ),
    row(
        "harness not in the list",
        &["adapter", "install", "nosuch"],
        2,
    ),
    row(
        "unparseable duration",
        &["wait", "file", "x", "--timeout", "soon"],
        2,
    ),
    row("no command at all", &[], 2),
    // Designed, not built (the hidden stubs).
    row("stub: check run", &["check", "run"], 2),
    row("stub: prompt-line", &["prompt-line"], 2),
    row("stub: instructions render", &["instructions", "render"], 2),
    row("stub: ci scan", &["ci", "scan"], 2),
    row("stub: converge service", &["converge", "service"], 2),
    row("stub: adopt --ci", &["adopt", "--ci"], 2),
    // Refusals through tools::common::refuse.
    Row {
        what: "refusal: coldstart marker without ## Then",
        at: At::Repo,
        args: &["coldstart", "leave"],
        stdin: Some("# a marker\n\nno steps\n"),
        want: 1,
    },
    // An operation that could not run where it was asked.
    Row {
        what: "config get outside a worktree",
        at: At::Plain,
        args: &["config", "get", "forge.kind"],
        stdin: None,
        want: 1,
    },
    Row {
        what: "track start outside a worktree",
        at: At::Plain,
        args: &["track", "start", "t1"],
        stdin: None,
        want: 1,
    },
    // Refusals through the per-module copies.
    Row {
        what: "adapter: hermes outside a git worktree",
        at: At::Plain,
        args: &["adapter", "status", "hermes"],
        stdin: None,
        want: 1,
    },
    row("loop: status of no loop", &["loop", "status", "nosuch"], 1),
    // Forge errors.
    row(
        "forge: pull request on plain git",
        &["forge", "pr", "checks", "1"],
        1,
    ),
    // Checks that found problems.
    row(
        "ci no-personal finds a home path",
        &["ci", "no-personal"],
        1,
    ),
    // Time limits.
    row(
        "wait file: time limit",
        &["wait", "file", "never-written", "--timeout", "1s"],
        3,
    ),
    row(
        "wait job: time limit",
        &["wait", "job", "j1", "--dir", "jobs", "--timeout", "1s"],
        3,
    ),
    // Nothing to do.
    row("doctor", &["doctor", "--json"], 0),
    row("forge status", &["forge", "status"], 0),
];

#[test]
fn every_failure_kind_returns_the_code_in_the_table() {
    let fx = Fx::new();
    let repo = fx.newrepo("r");
    // ci no-personal: one home path in a tracked file.
    let home_path = ["", "home", "alice", "notes"].join("/");
    fx.commit(&repo, "notes.txt", &format!("see {home_path}\n"), "notes");
    fs::create_dir_all(repo.join("jobs")).unwrap();
    let plain = fx.p("plain");
    fs::create_dir_all(&plain).unwrap();
    let mut bad = Vec::new();
    for r in ROWS {
        let dir = match r.at {
            At::Repo => &repo,
            At::Plain => &plain,
        };
        let ran = match r.stdin {
            Some(input) => fx.run_stdin(dir, r.args, input),
            None => fx.run(dir, r.args),
        };
        if ran.code != Some(r.want) {
            let first = ran.err.lines().next().unwrap_or_default().to_owned();
            bad.push(format!(
                "{}: foremain {} -> {:?}, table says {} ({first})",
                r.what,
                r.args.join(" "),
                ran.code,
                r.want
            ));
        }
    }
    assert!(
        bad.is_empty(),
        "{} rows differ:\n{}",
        bad.len(),
        bad.join("\n")
    );
    assert!(ROWS.len() >= 20);
}
