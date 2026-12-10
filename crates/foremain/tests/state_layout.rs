//! Every file one scripted session writes, with its mode (refactor plan step
//! 1.4).
//!
//! In a hermetic world (`common::Fx`) a session adopts a repository, starts a
//! track, sends three hook events, posts on the bus, leaves a cold-start
//! marker and initialises convergence. `tests/fixtures/state-layout.txt`
//! records each step's exit code, then every file and directory under the
//! home, state, config and temp directories and the repository's work tree
//! (no `.git` internals), with its permission bits less group write (the
//! umask decides that one). The golden assumes a umask of 022 or 002: on a
//! host with 077 the bits for others differ and this test fails. Long digit
//! and hex runs in names (times, ids) read `#`. The steps that move paths or modes (C1,
//! C2, C7, E1) edit this file in the same pull request.
//! `FOREMAIN_UPDATE_GOLDEN=1` accepts a deliberate change.

mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

use common::Fx;

/// `name` with each run of 8 or more hex digits as `#`.
fn normalise(name: &str) -> String {
    let mut out = String::new();
    let mut run = String::new();
    for c in name.chars().chain(std::iter::once('/')) {
        if c.is_ascii_hexdigit() {
            run.push(c);
            continue;
        }
        if run.len() >= 8 && run.chars().any(|c| c.is_ascii_digit()) {
            out.push('#');
        } else {
            out.push_str(&run);
        }
        run.clear();
        out.push(c);
    }
    out.pop();
    out
}

fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) {
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.file_name().is_some_and(|n| n == ".git") {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(&p) else {
            continue;
        };
        let rel = normalise(&p.strip_prefix(root).unwrap().to_string_lossy());
        let kind = if meta.is_symlink() {
            "link"
        } else if meta.is_dir() {
            "dir "
        } else {
            "file"
        };
        // Without the group-write bit: files written without an explicit
        // mode follow the umask, 022 on CI and 002 on many build hosts.
        out.push(format!(
            "{kind} {:04o} {rel}",
            meta.permissions().mode() & 0o7757
        ));
        if meta.is_dir() && !meta.is_symlink() {
            walk(root, &p, out);
        }
    }
}

#[test]
fn one_session_writes_the_files_the_golden_file_records() {
    let path = format!(
        "{}/tests/fixtures/state-layout.txt",
        env!("CARGO_MANIFEST_DIR")
    );
    let fx = Fx::new();
    let repo = fx.newrepo("repo");
    let event = |name: &str| {
        serde_json::json!({
            "session_id": "sess-1",
            "cwd": repo,
            "hook_event_name": name,
            "prompt": "hello",
            "source": "startup",
        })
        .to_string()
    };
    let mut steps = Vec::new();
    let mut step = |label: &str, ran: common::Ran| {
        steps.push(format!("step {label}: exit {:?}", ran.code));
    };
    step("adopt", fx.run(&repo, &["adopt"]));
    step(
        "track start",
        fx.run(
            &repo,
            &["track", "start", "t1", "--no-launch", "--no-check"],
        ),
    );
    for e in ["session.start", "prompt.submit", "session.end"] {
        step(
            &format!("hook {e}"),
            fx.run_stdin(&repo, &["hook", "--harness", "claude-code", e], &event(e)),
        );
    }
    step("bus post", fx.run(&repo, &["bus", "post", "info", "hello"]));
    step(
        "coldstart leave",
        fx.run_stdin(
            &repo,
            &["coldstart", "leave"],
            "# resume\n\n## Then\n\n- run the tests\n",
        ),
    );
    // converge init reads the signers file and records the repo; it fetches
    // nothing, so an empty directory and an unused key do.
    let desired = fx.p("desired-state");
    fs::create_dir_all(&desired).unwrap();
    let signers = fx.p("allowed-signers");
    fs::write(
        &signers,
        "alice@example.com ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIStateLayoutProbeKey\n",
    )
    .unwrap();
    step(
        "converge init",
        fx.run(
            &repo,
            &[
                "converge",
                "init",
                desired.to_str().unwrap(),
                "--signers",
                signers.to_str().unwrap(),
                "--machine",
                "m1",
            ],
        ),
    );
    let mut files = Vec::new();
    for d in [&fx.home, &fx.state, &fx.config, &fx.tmp, &repo] {
        walk(&fx.root, d, &mut files);
    }
    files.sort();
    let got = format!("{}\n\n{}\n", steps.join("\n"), files.join("\n"));
    if std::env::var_os("FOREMAIN_UPDATE_GOLDEN").is_some() {
        fs::write(&path, &got).unwrap();
    }
    let want = fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("{path}: {e}; run with FOREMAIN_UPDATE_GOLDEN=1"));
    assert_eq!(
        got, want,
        "the files one session writes changed; run with FOREMAIN_UPDATE_GOLDEN=1 to accept a deliberate change"
    );
}
