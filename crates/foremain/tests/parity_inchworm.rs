//! `guard.inchworm` parity (design 9 and 13.3): every case of the inchworm
//! gate's probe suite (`inchworm-gate-probe.py`, the Claude Code hook the
//! guard replaces), replayed through each harness's hook input to the built
//! `foremain` binary, must get the same allow or refuse. Each suite runs once
//! per harness: `claude_code::<suite>`, `codex::<suite>`, `pi::<suite>`,
//! `hermes::<suite>`, `gemini::<suite>` and `antigravity::<suite>`.
//!
//! Transcription notes: the original cases name one person's work areas; here
//! they are generic (`bench-run.sh`, `sitectl standup`, `full-pass.sh`,
//! `jobq-submit.sh`) with a stable of the same shape (see `STABLE`). The
//! original's state directory is the records directory under the fixture's
//! `XDG_STATE_HOME`. Commands run from the fixture repo without a marker, so
//! no other guard takes part. The original allowed unreadable hook input;
//! foremAIn refuses it under `hook-input` (design 13.3), which is tested in
//! `hook_events.rs`; here the guard is shown to add nothing to an empty
//! command or another tool.

#![allow(clippy::too_many_lines, clippy::many_single_char_names)]

mod hook_fixture;

use std::path::PathBuf;

use hook_fixture::{Env, Fixture, Tally};
use serde_json::json;

/// The stable, in the format of `templates/inchworm/stable.example.tsv`.
const STABLE: &str = "# test stable\n\
(?:^|[\\s/\"'=])bench-run\\.sh\\b|\\.state/bench/\\S*\\.sh\\b\ta timed bench run\tseven timed runs each found a seconds-sized seam fault 34 to 73 minutes in\n\
(?:^|[\\s/\"'=])(?:ops/)?bench/rebaseline\\.sh\\b\ta bench rebaseline\ta 53-minute rebaseline ended on faults a host-key probe shows in seconds\n\
(?:^|[\\s/\"'=])site-standup\\.sh\\b|(?:sitectl\\S*|\\$\\{?(?:SC|SITECTL)\\}?\"?)\\s+standup\\b\ta site stand-up\tsixteen runs to find twelve missing inputs one static scan lists\n\
e2e/vm/full-pass\\.sh\\b\ta VM harness pass\tten 40-minute passes, each revealing one fact\n\
(?:^|[\\s/\"'=])jobq-submit\\.sh\\b|inbox/jobq/queue/\ta job resubmitted unchanged after it failed\tone job failed four times on one test, each resubmitted unprobed\tmode=resubmission\n";

struct Gate {
    f: Fixture,
    records: PathBuf,
}

impl Gate {
    fn new(harness: &'static str) -> Self {
        let f = Fixture::for_harness(harness);
        let stable = f.root.join("stable.tsv");
        std::fs::write(&stable, STABLE).unwrap();
        let cfg = f.root.join("config/foremain");
        std::fs::create_dir_all(&cfg).unwrap();
        std::fs::write(
            cfg.join("config.yaml"),
            format!(
                "inchworm:\n  stable: {}\n  ledger: ~/inbox/jobq/failures.tsv\n  done_dir: ~/inbox/jobq/done\n",
                stable.display()
            ),
        )
        .unwrap();
        let records = f.state.join("foremain/inchworm");
        Gate { f, records }
    }

    fn record(&self) -> PathBuf {
        self.records.join("sessions/parity/probes.md")
    }

    fn write_record(&self, text: &str) {
        let r = self.record();
        std::fs::create_dir_all(r.parent().unwrap()).unwrap();
        std::fs::write(r, text).unwrap();
    }

    fn append_record(&self, text: &str) {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(self.record())
            .unwrap();
        f.write_all(text.as_bytes()).unwrap();
    }

    fn run(&self, t: &mut Tally, label: &str, want: &str, cmds: &[String], e: &Env) {
        for c in cmds {
            let got = self.f.bash(&self.f.plain, c, e);
            t.check(label, want, got, c);
        }
    }
}

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|c| (*c).to_owned()).collect()
}

fn inchworm_gate_suite(harness: &'static str) {
    let g = Gate::new(harness);
    let f = &g.f;
    let e = Env::default();
    let mut t = Tally::default();

    g.run(
        &mut t,
        "must REFUSE with no record (bench and VM harness)",
        "deny",
        &s(&[
            r#"cd /x && ops/scripts/with-secrets env -u A "$B/bench-run.sh" "$T" attempt8 --timed"#,
            "nohup bash ~/.state/bench/night/staged/090-attempt7-resume.sh > x.log 2>&1 &",
            "mv $N/staged/082-attempt7-run.sh ~/.state/bench/night/queue/082.sh",
            "$SC standup lab --site lab-a --from 12",
            "sitectl standup dev --site dev-b",
            "ops/scripts/site-standup.sh prod",
            "bash ops/bench/rebaseline.sh /tmp/c1-run7b",
            "bash ops/e2e/vm/full-pass.sh",
            "cd ~/src/core && nohup ops/e2e/vm/full-pass.sh --then overlay > pass.log 2>&1 &",
        ]),
        &e,
    );
    g.run(
        &mut t,
        "must ALLOW: other sites, other verbs, other sessions' work",
        "allow",
        &s(&[
            "sitectl join-node --class core --env e1 --site e1-b",
            "sitectl join-node --class obs --env lab --site lab-a",
            "sitectl teardown lab --site lab-a --services",
            "sitectl federate alpha --peer beta",
            "sitectl deploy portal --env e1",
            "sitectl release cli/v1.2.3-rc.1",
            "ops/scripts/rc.sh cli v1.2.3-rc.1",
            "bash ops/federation-e2e/fed-peering.sh",
            "bash ops/e2e/vm/types/example-services.sh",
            "bash ./resume.sh",
            "bash scripts/attempt2-retry.sh",
            "~/bin/resume-track org/core b t",
            "cargo run -p sitectl -- standup alpha --site z1 --mock fixtures/x",
            "cargo test -p sitectl standup",
            "cargo build --release -p sitectl",
            "cd ops/ansible && ../scripts/ansible-preflight.sh -i inventory/hosts.ini refresh.yml",
            "ops/scripts/deploy-component.sh map e1",
            "grep -n bench-run.sh ops/bench/README.md",
            "sed -n 1,20p ops/bench/bench-run.sh",
            "sitectl standup lab --site lab-a --dry-run",
            "bash ops/bench/rebaseline.sh /x --verify",
            "ls -la ~/.state/bench/attempt7",
            "gh pr merge 1442 -R org/core --squash",
            r#"ssh buildhost "bash ops/e2e/vm/full-pass.sh""#,
            r#"INCHWORM_OK=1 INCHWORM_REASON="restoring a down site" sitectl standup e1 --site e1 --from 5"#,
            "cat > x.sh <<'EOF'\nbash bench-run.sh\nEOF",
            "git -C /x log --oneline -- ops/bench/bench-run.sh",
            "bash -n ops/bench/bench-run.sh",
            "cat ~/.state/bench/night/queue/done/050-legb-from11.sh",
            "tail -5 ~/.state/bench/attempt7/progress.log",
            "rm -f ~/.state/bench/night/staged/x.sh",
            "chmod +x ~/.state/bench/night/staged/x.sh",
        ]),
        &e,
    );
    g.run(
        &mut t,
        "must ALLOW everything when switched off by variable",
        "allow",
        &s(&[
            "bash ops/e2e/vm/full-pass.sh",
            "bash ops/bench/bench-run.sh /x a",
        ]),
        &Env::default().var("INCHWORM_GATE", "off"),
    );
    g.run(
        &mut t,
        "must ALLOW everything when switched off by the foremAIn variable",
        "allow",
        &s(&["bash ops/e2e/vm/full-pass.sh"]),
        &Env::default().var("FOREMAIN_INCHWORM", "off"),
    );
    std::fs::create_dir_all(&g.records).unwrap();
    std::fs::write(g.records.join("OFF"), "").unwrap();
    g.run(
        &mut t,
        "must ALLOW everything when switched off by file",
        "allow",
        &s(&["bash ops/e2e/vm/full-pass.sh"]),
        &e,
    );
    std::fs::remove_file(g.records.join("OFF")).unwrap();

    // The guard adds nothing to an empty command or another tool.
    g.run(
        &mut t,
        "must ALLOW an empty command",
        "allow",
        &s(&[""]),
        &e,
    );
    let read_in = json!({"session_id": "parity", "tool_name": "Read", "tool_input": {"file_path": "bench-run.sh"}, "cwd": f.plain});
    let other = if harness == "antigravity" {
        f.decide(&f.plain, &read_in, &e)
    } else {
        let o = f.hook("tool.before", &f.plain, &read_in, &e);
        if o.status.code() == Some(0) && o.stdout.is_empty() {
            "allow"
        } else {
            "deny"
        }
    };
    t.check(
        "must ALLOW another tool",
        "allow",
        other,
        "Read bench-run.sh",
    );

    g.write_record(
        "RUN: probe of the gate itself\nPROBE store :: the account list shows the account -> pass\nPROBE browser :: phase11 --preflight -> pass\nPROBE hosts :: ssh true on three boards -> pass\n",
    );
    g.run(
        &mut t,
        "must ALLOW with a fresh good record",
        "allow",
        &s(&["bash ops/bench/bench-run.sh /x attempt8"]),
        &e,
    );
    g.append_record("PROBE purge :: /opt empty on the board -> FAIL\n");
    g.run(
        &mut t,
        "must REFUSE when a probe failed",
        "deny",
        &s(&["bash ops/bench/bench-run.sh /x attempt8"]),
        &e,
    );
    std::fs::remove_file(g.record()).unwrap();

    // A job resubmitted unchanged after it failed (stable mode "resubmission").
    let dir = &f.plain;
    let inbox = f.home.join("inbox/jobq");
    std::fs::create_dir_all(inbox.join("queue")).unwrap();
    std::fs::create_dir_all(inbox.join("done/old-1")).unwrap();
    let failed = dir.join("job.sh");
    let body = "#!/bin/bash\ngit checkout -q 7bf76e4a\ncargo test\n";
    std::fs::write(&failed, body).unwrap();
    let changed = dir.join("job2.sh");
    std::fs::write(
        &changed,
        "#!/bin/bash\ngit checkout -q 7bf76e4a\ncargo test -- --test-threads 1\n",
    )
    .unwrap();
    std::fs::create_dir_all(dir.join("staged")).unwrap();
    std::fs::write(dir.join("staged/run.sh"), body).unwrap();
    let key = foremain_core::resubmit::job_key(body.as_bytes());
    std::fs::write(
        inbox.join("failures.tsv"),
        format!("2026-01-02T16:05:00Z\told-1\t{key}\t7bf76e4a\tabc\t1\tsess\t\tdef\n"),
    )
    .unwrap();
    std::fs::write(
        inbox.join("done/old-1/failure-tail"),
        "test runner::tests::x ... FAILED\n",
    )
    .unwrap();
    let fd = failed.display();
    let cd = changed.display();
    let dd = dir.display();
    g.run(
        &mut t,
        "must REFUSE an identical resubmission with no record",
        "deny",
        &[
            format!("jobq-submit.sh old-2 {fd}"),
            format!(
                "~/inbox/jobq/jobq-submit.sh old-2 {fd} --rerun-because 'the host was repaired today'"
            ),
            "jobq-submit.sh old-2 job.sh".to_owned(),
            format!(
                "mkdir -p ~/inbox/jobq/queue/old-2 && cp {fd} ~/inbox/jobq/queue/old-2/run.sh"
            ),
            format!("mv {dd}/staged ~/inbox/jobq/queue/old-2"),
        ],
        &e,
    );
    g.run(
        &mut t,
        "must ALLOW a changed script, a missing script, and reading the queue",
        "allow",
        &[
            format!("jobq-submit.sh new-1 {cd}"),
            "jobq-submit.sh new-1 /no/such/job.sh".to_owned(),
            format!("cp {cd} ~/inbox/jobq/queue/new-1/run.sh"),
            "cat ~/inbox/jobq/done/old-1/run.log".to_owned(),
            format!("jobq-guard.sh key {fd}"),
        ],
        &e,
    );
    g.write_record(
        "RUN: probe of the gate itself\nPROBE store :: a -> pass\nPROBE browser :: b -> pass\nPROBE hosts :: c -> pass\n",
    );
    g.run(
        &mut t,
        "must REFUSE an identical resubmission when the record has no CHANGED line",
        "deny",
        &[format!("jobq-submit.sh old-2 {fd}")],
        &e,
    );
    g.write_record(
        "CHANGED: upstream main gained the safe.directory fix\nPROBE the failing test :: cargo test -p sitectl progress_json -> pass\n",
    );
    g.run(
        &mut t,
        "must ALLOW an identical resubmission with CHANGED and a passing probe",
        "allow",
        &[format!(
            "jobq-submit.sh old-2 {fd} --rerun-because 'upstream main gained the fix'"
        )],
        &e,
    );
    g.append_record("PROBE the other test :: cargo test x -> FAIL\n");
    g.run(
        &mut t,
        "must REFUSE it when a probe failed",
        "deny",
        &[format!("jobq-submit.sh old-2 {fd}")],
        &e,
    );
    std::fs::remove_file(g.record()).unwrap();
    g.run(
        &mut t,
        "must ALLOW it with INCHWORM_OK",
        "allow",
        &[format!(
            "INCHWORM_OK=1 INCHWORM_REASON='the person said so' jobq-submit.sh old-2 {fd}"
        )],
        &e,
    );
    g.run(
        &mut t,
        "must ALLOW it with FOREMAIN_ALLOW=inchworm",
        "allow",
        &[
            format!("FOREMAIN_ALLOW=inchworm jobq-submit.sh old-2 {fd}"),
            "FOREMAIN_ALLOW=inchworm bash ops/e2e/vm/full-pass.sh".to_owned(),
        ],
        &e,
    );
    t.finish("inchworm-gate", 65);
}

/// The refusal says what, why (the stable's evidence), where the record goes
/// and how to pass one command; decisions land in `gate.log`.
fn refusal_text_and_gate_log(harness: &'static str) {
    if harness == "antigravity" {
        // Its refusal reason is checked by `Fixture::decide`; the text is
        // the same core text.
        return;
    }
    let g = Gate::new(harness);
    let f = &g.f;
    let input = json!({
        "session_id": "parity",
        "cwd": f.plain,
        "hook_event_name": "PreToolUse",
        "tool_name": "Bash",
        "tool_input": {"command": "bash ops/e2e/vm/full-pass.sh"},
    });
    let o = f.hook("tool.before", &f.plain, &input, &Env::default());
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    for want in [
        "a VM harness pass",
        "ten 40-minute passes",
        "sessions/parity/probes.md",
        "INCHWORM_OK=1",
        "FOREMAIN_ALLOW=inchworm",
    ] {
        assert!(text.contains(want), "{want} missing from: {text}");
    }
    f.bash(
        &f.plain,
        "INCHWORM_OK=1 INCHWORM_REASON='a down site' bash ops/e2e/vm/full-pass.sh",
        &Env::default(),
    );
    let log = std::fs::read_to_string(g.records.join("gate.log")).unwrap();
    assert!(
        log.contains("REFUSE Refused: this command starts a VM harness pass"),
        "{log}"
    );
    assert!(
        log.contains("BYPASS a VM harness pass: a down site"),
        "{log}"
    );
    let audit = std::fs::read_to_string(f.state.join("foremain/audit.jsonl")).unwrap();
    assert!(audit.contains(r#""guard":"inchworm""#), "{audit}");
}

/// With no stable configured nothing is gated, and a stable that cannot be
/// read, or a pattern that does not compile, lets commands through.
fn no_stable_gates_nothing(harness: &'static str) {
    let f = Fixture::for_harness(harness);
    let e = Env::default();
    assert_eq!(
        f.bash(&f.plain, "bash ops/e2e/vm/full-pass.sh", &e),
        "allow"
    );
    let missing = Env::default().var(
        "FOREMAIN_INCHWORM_STABLE",
        &f.root.join("no-such.tsv").display().to_string(),
    );
    assert_eq!(
        f.bash(&f.plain, "bash ops/e2e/vm/full-pass.sh", &missing),
        "allow"
    );
    let bad = f.root.join("bad.tsv");
    std::fs::write(&bad, "full-pass(\ta pass\tx\n").unwrap();
    let bad_env = Env::default().var("FOREMAIN_INCHWORM_STABLE", &bad.display().to_string());
    assert_eq!(
        f.bash(&f.plain, "bash ops/e2e/vm/full-pass.sh", &bad_env),
        "allow"
    );
    let log = std::fs::read_to_string(f.state.join("foremain/foremain.log")).unwrap_or_default();
    assert!(log.contains("does not compile"), "{log}");
}

/// The safety guards decide first: a destructive git command in a stable
/// area is refused by `destructive-git`, not by `inchworm`.
fn safety_guards_decide_first(harness: &'static str) {
    let g = Gate::new(harness);
    let f = &g.f;
    let input = json!({
        "session_id": "parity",
        "cwd": f.plain,
        "hook_event_name": "PreToolUse",
        "tool_name": "Bash",
        "tool_input": {"command": "git reset --hard && bash ops/e2e/vm/full-pass.sh"},
    });
    assert_eq!(f.decide(&f.plain, &input, &Env::default()), "deny");
    let audit = std::fs::read_to_string(f.state.join("foremain/audit.jsonl")).unwrap();
    assert!(audit.contains(r#""guard":"destructive-git""#), "{audit}");
    assert!(!audit.contains(r#""guard":"inchworm""#), "{audit}");
}

/// Every suite above, once per harness: one `mod` per harness, the names in
/// `COVERED`, and a test that `COVERED` is every harness in `Harness::ALL`.
macro_rules! per_harness {
    ($($suite:ident),* $(,)?) => {
        per_harness!(@each [$($suite),*]
            claude_code = "claude-code",
            codex = "codex",
            pi = "pi",
            hermes = "hermes",
            gemini = "gemini",
            antigravity = "antigravity",
            testbed = "testbed",
        );
    };
    (@each $suites:tt $($m:ident = $name:literal),* $(,)?) => {
        /// The harnesses the suites run under, one `mod` each.
        const COVERED: &[&str] = &[$($name),*];

        #[test]
        fn per_harness_covers_every_harness() {
            hook_fixture::assert_covers_every_harness(COVERED);
        }

        $( per_harness!(@mod $m $name $suites); )*
    };
    (@mod $m:ident $name:literal [$($suite:ident),*]) => {
        mod $m {
            $( #[test] fn $suite() { super::$suite($name) } )*
        }
    };
}

per_harness!(
    inchworm_gate_suite,
    refusal_text_and_gate_log,
    no_stable_gates_nothing,
    safety_guards_decide_first,
);
