//! `foremain canary list|run` (design 44): the runtime priors catalog and its
//! canaries, run against fake agent CLIs and the binary's own inchworm gate.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output};

fn foremain(args: &[&str], env: &[(&str, &str)]) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_foremain"));
    c.args(args);
    for (k, v) in env {
        c.env(k, v);
    }
    c.output().expect("run foremain")
}

fn out(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

/// A fake agent CLI: `--version`, and headless turns that print a JSON
/// result whose session id is kept on `--resume` unless `FAKE_NEW_ID` is set.
fn fake_agent(dir: &Path) -> String {
    let p = dir.join("fake-agent");
    fs::write(
        &p,
        "#!/bin/sh\n\
         if [ \"$1\" = --version ]; then echo '9.9.9 (Fake Agent)'; exit 0; fi\n\
         id=11111111-2222-3333-4444-555555555555; prev=\n\
         while [ $# -gt 0 ]; do if [ \"$1\" = --resume ]; then shift; prev=$1; fi; shift; done\n\
         if [ -n \"$prev\" ]; then id=${FAKE_NEW_ID:-$prev}; fi\n\
         printf '{\"type\":\"result\",\"is_error\":false,\"result\":\"ok\",\"session_id\":\"%s\"}\\n' \"$id\"\n",
    )
    .expect("write fake agent");
    fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).expect("chmod");
    // A process forked by a parallel test while the file was open for
    // writing holds that descriptor until it execs, and running the file
    // meanwhile fails with ETXTBSY. Once one run succeeds no such descriptor
    // is left, so the canaries that run it later cannot see it busy.
    for _ in 0..100 {
        match Command::new(&p).arg("--version").output() {
            Err(e) if e.raw_os_error() == Some(ETXTBSY) => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            r => {
                r.expect("run fake agent");
                return p.to_string_lossy().into_owned();
            }
        }
    }
    panic!("{} stayed busy for 2 s", p.display());
}

/// `ETXTBSY` on Linux and macOS.
const ETXTBSY: i32 = 26;

#[test]
fn list_names_every_canary_and_counts_the_bundled_catalog() {
    let o = foremain(&["canary", "list"], &[]);
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    let s = out(&o);
    for name in [
        "a1-pane-shell-after-exit",
        "a2-resume-keeps-id",
        "a6-usage-limit-record",
        "r4-long-job-held",
        "r7-pool-tools",
    ] {
        assert!(s.contains(name), "{name} missing:\n{s}");
    }
    assert!(s.contains("catalog on "), "{s}");
    let e = foremain(&["canary", "list", "--entries"], &[]);
    assert!(out(&e).contains("canary a2-resume-keeps-id"), "{}", out(&e));
}

#[test]
fn r4_holds_a_long_job_with_an_unfixed_failure() {
    let o = foremain(&["canary", "run", "r4-long-job-held"], &[]);
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    assert!(out(&o).starts_with("pass r4-long-job-held"), "{}", out(&o));
    assert!(out(&o).contains("held at step"), "{}", out(&o));
}

#[test]
fn a2_pass_verifies_its_entry_and_a_failure_marks_it_drifted() {
    let t = tempfile::tempdir().expect("tmp");
    let agent = fake_agent(t.path());
    let cat = t.path().join("priors.json");
    fs::write(&cat, foremain_core::runtime_priors::BUNDLED).expect("catalog");
    let cat_s = cat.to_string_lossy().into_owned();
    let args = [
        "canary",
        "run",
        "a2-resume-keeps-id",
        "--agent",
        &agent,
        "--catalog",
        &cat_s,
        "--write",
    ];

    let o = foremain(&args, &[]);
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    assert!(out(&o).contains("pass a2-resume-keeps-id"), "{}", out(&o));
    assert!(out(&o).contains("[9.9.9 (Fake Agent)]"), "{}", out(&o));
    let c = foremain_core::runtime_priors::parse(&fs::read_to_string(&cat).expect("read"))
        .expect("parse");
    let e = c
        .entries
        .iter()
        .find(|e| e.canary.as_deref() == Some("a2-resume-keeps-id"))
        .expect("entry");
    assert_eq!(
        e.verified_by,
        foremain_core::runtime_priors::VerifiedBy::Canary
    );
    assert_eq!(e.observed_on.as_deref(), Some("9.9.9 (Fake Agent)"));

    let o = foremain(&args, &[("FAKE_NEW_ID", "99999999-0000")]);
    assert_eq!(o.status.code(), Some(1), "{}", out(&o));
    assert!(out(&o).contains("resumed as 99999999-0000"), "{}", out(&o));
    let c = foremain_core::runtime_priors::parse(&fs::read_to_string(&cat).expect("read"))
        .expect("parse");
    let e = c
        .entries
        .iter()
        .find(|e| e.canary.as_deref() == Some("a2-resume-keeps-id"))
        .expect("entry");
    assert_eq!(e.state, foremain_core::runtime_priors::State::Drifted);
}

#[test]
fn a_missing_agent_skips_and_bad_input_exits_2() {
    let o = foremain(
        &[
            "canary",
            "run",
            "a2-resume-keeps-id",
            "--agent",
            "/nonexistent/agent",
        ],
        &[],
    );
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    assert!(
        out(&o).starts_with("skip a2-resume-keeps-id"),
        "{}",
        out(&o)
    );
    let o = foremain(&["canary", "run", "no-such-canary"], &[]);
    assert_eq!(o.status.code(), Some(2), "{}", out(&o));
    assert!(
        out(&o).contains("fix: one of a1-pane-shell-after-exit"),
        "{}",
        out(&o)
    );
    let o = foremain(&["canary", "run", "r4-long-job-held", "--write"], &[]);
    assert_eq!(
        o.status.code(),
        Some(2),
        "--write needs --catalog: {}",
        out(&o)
    );
}

#[test]
fn a1_in_a_real_tmux_pane_when_tmux_is_installed() {
    if Command::new("tmux").arg("-V").output().is_err() {
        eprintln!("skipped: tmux not installed");
        return;
    }
    let o = foremain(
        &[
            "canary",
            "run",
            "a1-pane-shell-after-exit",
            "--agent",
            "cat",
        ],
        &[],
    );
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    assert!(
        out(&o).starts_with("pass a1-pane-shell-after-exit"),
        "{}",
        out(&o)
    );
}
