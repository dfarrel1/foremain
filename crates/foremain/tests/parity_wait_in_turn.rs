//! `guard.wait-in-turn` parity (design 9 and 13.3): the seventeen cases of
//! the wait-in-turn guard's suite (`wait-in-turn-guard-tests.sh`, the Claude
//! Code hook the guard replaces), replayed through each harness's hook input
//! to the built `foremain` binary. Each suite runs once per harness:
//! `claude_code::<suite>`, `codex::<suite>`, `pi::<suite>`, `hermes::<suite>`,
//! `gemini::<suite>` and `antigravity::<suite>`.
//!
//! Claude Code gets the original's decisions. Every other harness allows
//! every case: the guard acts only where the harness can run a shell call in
//! the background and give the session a new turn when it exits, and refusing
//! a wait the harness offers no other way to hold would do harm. Each other
//! harness's input carries its own time-limit field where it has one, to show
//! that field does not turn the guard on.
//!
//! Transcription notes: the original is on unless switched off; foremAIn's
//! guard is off by default (design 13.1), so the suite turns it on in the
//! fixture's config. The original's "not a Bash call (empty command)" case is
//! an empty command here too. Commands run from the fixture repo without a
//! marker, so no other guard takes part.

#![allow(clippy::too_many_lines)]

mod hook_fixture;

use std::path::{Path, PathBuf};

use hook_fixture::{Env, Fixture, Tally};
use serde_json::{Value, json};

const UNTIL: &str = "timeout 590 bash -c 'until [ -f ~/x.done ]; do sleep 30; done'; cat ~/x.done";
const SEQ: &str = "for i in $(seq 1 50); do [ -f j/run5.done ] && break; sleep 10; done";
const ON: &str = "wait_in_turn:\n  guard: on\n";

/// Turn the guard on in the config directory `dir`.
fn turn_on(dir: &Path) {
    let cfg = dir.join("foremain");
    std::fs::create_dir_all(&cfg).unwrap();
    std::fs::write(cfg.join("config.yaml"), ON).unwrap();
}

/// A fixture for `harness` with the guard on, and a directory of scripts.
fn on_fixture(harness: &'static str) -> (Fixture, PathBuf) {
    let f = Fixture::for_harness(harness);
    turn_on(&f.root.join("config"));
    let scripts = f.root.join("scripts");
    std::fs::create_dir_all(&scripts).unwrap();
    std::fs::write(
        scripts.join("watch.sh"),
        "#!/bin/bash\nwhile true; do\n  [ -f /tmp/x.done ] && break\n  sleep 30\ndone\n",
    )
    .unwrap();
    std::fs::write(scripts.join("build.sh"), "#!/bin/bash\necho hello\n").unwrap();
    (f, scripts)
}

/// The shell call in `harness`'s own input shape, with its own time-limit
/// field where it has one: Claude Code `timeout` (ms) and
/// `run_in_background`; Codex CLI and Gemini CLI get the same fields, which
/// their adapters do not read; pi's `bash` `timeout` (s); Hermes's
/// `terminal` `timeout` (s) and `background`; Antigravity's `run_command`
/// `WaitMsBeforeAsync`.
fn shell_input(
    harness: &str,
    cwd: &Path,
    cmd: &str,
    timeout_ms: Option<u64>,
    background: bool,
) -> Value {
    let base = json!({
        "session_id": "parity",
        "cwd": cwd,
        "hook_event_name": "PreToolUse",
    });
    let mut v = base;
    let obj = v.as_object_mut().unwrap();
    match harness {
        "pi" => {
            let mut ti = json!({ "command": cmd });
            if let Some(t) = timeout_ms {
                ti["timeout"] = json!(t / 1000);
            }
            obj.insert("tool_name".into(), json!("bash"));
            obj.insert("tool_input".into(), ti);
        }
        "hermes" => {
            let mut ti = json!({ "command": cmd, "background": background });
            if let Some(t) = timeout_ms {
                ti["timeout"] = json!(t / 1000);
            }
            obj.insert("tool_name".into(), json!("terminal"));
            obj.insert("tool_input".into(), ti);
        }
        "antigravity" => {
            let mut args = json!({ "CommandLine": cmd });
            if let Some(t) = timeout_ms {
                args["WaitMsBeforeAsync"] = json!(t);
            }
            return json!({
                "conversationId": "parity",
                "cwd": cwd,
                "toolCall": { "id": "call_1", "name": "run_command", "args": args },
            });
        }
        _ => {
            let mut ti = json!({ "command": cmd, "run_in_background": background });
            if let Some(t) = timeout_ms {
                ti["timeout"] = json!(t);
            }
            obj.insert("tool_name".into(), json!("Bash"));
            obj.insert("tool_input".into(), ti);
        }
    }
    v
}

struct Case {
    label: String,
    want: &'static str,
    cmd: String,
    timeout_ms: Option<u64>,
    background: bool,
    env: Env,
}

fn case(label: &str, want: &'static str, cmd: &str, timeout_ms: Option<u64>) -> Case {
    Case {
        label: label.to_owned(),
        want,
        cmd: cmd.to_owned(),
        timeout_ms,
        background: false,
        env: Env::default(),
    }
}

/// Claude Code's decision is the original's; every other harness allows.
fn expected(harness: &str, want: &str) -> &'static str {
    if harness == "claude-code" && want == "deny" {
        "deny"
    } else {
        "allow"
    }
}

fn wait_guard_suite(harness: &'static str) {
    let (f, scripts) = on_fixture(harness);
    let watch = scripts.join("watch.sh").display().to_string();
    let build = scripts.join("build.sh").display().to_string();

    let mut background = case(
        "until-loop in the background",
        "allow",
        UNTIL,
        Some(600_000),
    );
    background.background = true;
    let mut guard_off = case("FOREMAIN_WAIT_GUARD=off", "allow", UNTIL, Some(600_000));
    guard_off.env = Env::default().var("FOREMAIN_WAIT_GUARD", "off");
    let mut default_raised = case("default timeout raised to 600 s", "deny", UNTIL, None);
    default_raised.env = Env::default().var("BASH_DEFAULT_TIMEOUT_MS", "600000");

    let cases = vec![
        // Allowed.
        case("until-loop under the default timeout", "allow", UNTIL, None),
        case(
            "until-loop with 120 s timeout",
            "allow",
            UNTIL,
            Some(120_000),
        ),
        background,
        case(
            "long build, no loop",
            "allow",
            "cargo test --workspace",
            Some(600_000),
        ),
        case(
            "loop without sleep",
            "allow",
            r#"for f in *.md; do wc -l "$f"; done"#,
            Some(600_000),
        ),
        case(
            "sleep without loop",
            "allow",
            "make deploy && sleep 5 && curl -fsS localhost",
            Some(600_000),
        ),
        case(
            "script with no wait",
            "allow",
            &format!("bash {build}"),
            Some(600_000),
        ),
        case(
            "single-shot override",
            "allow",
            &format!("FOREMAIN_ALLOW=wait-in-turn {UNTIL}"),
            Some(600_000),
        ),
        case(
            "not a Bash call (empty command)",
            "allow",
            "",
            Some(600_000),
        ),
        guard_off,
        // Refused.
        case(
            "until-loop, 590 s tool timeout",
            "deny",
            UNTIL,
            Some(600_000),
        ),
        case("seq loop with sleep, 600 s", "deny", SEQ, Some(600_000)),
        case(
            "while loop polling the bus",
            "deny",
            "while ! abus tail --bus team | grep -q done; do sleep 20; done",
            Some(300_000),
        ),
        case(
            "watch script file",
            "deny",
            &format!("bash {watch}"),
            Some(600_000),
        ),
        case(
            "watch command",
            "deny",
            "watch -n 30 gh pr checks 12",
            Some(600_000),
        ),
        case(
            "one long sleep, no loop",
            "deny",
            "sleep 540; tail -1 run.log",
            Some(600_000),
        ),
        case(
            "one long sleep held by the group in the background",
            "allow",
            "(sleep 540; tail -1 run.log) &",
            Some(600_000),
        ),
        default_raised,
    ];
    assert_eq!(cases.len(), 18);

    let mut t = Tally::default();
    for c in &cases {
        let input = shell_input(harness, &f.plain, &c.cmd, c.timeout_ms, c.background);
        let got = f.decide(&f.plain, &input, &c.env);
        t.check(&c.label, expected(harness, c.want), got, &c.cmd);
    }
    t.finish("wait-in-turn-guard", 18);
}

/// Off by default: with no config, every waiting call passes on every
/// harness; `FOREMAIN_WAIT_GUARD=on` turns it on, `FOREMAIN_WAIT_GUARD=off`
/// beats a config that turns it on.
fn off_by_default_and_switches(harness: &'static str) {
    let f = Fixture::for_harness(harness);
    let input = shell_input(harness, &f.plain, UNTIL, Some(600_000), false);
    assert_eq!(f.decide(&f.plain, &input, &Env::default()), "allow");
    let var = "FOREMAIN_WAIT_GUARD";
    let on = Env::default().var(var, "on");
    assert_eq!(
        f.decide(&f.plain, &input, &on),
        expected(harness, "deny"),
        "{var}=on"
    );
    turn_on(&f.root.join("config"));
    assert_eq!(
        f.decide(&f.plain, &input, &Env::default()),
        expected(harness, "deny")
    );
    let off = Env::default().var("FOREMAIN_WAIT_GUARD", "off");
    assert_eq!(f.decide(&f.plain, &input, &off), "allow");
    let allow = shell_input(
        harness,
        &f.plain,
        &format!("FOREMAIN_ALLOW=wait-in-turn {UNTIL}"),
        Some(600_000),
        false,
    );
    assert_eq!(f.decide(&f.plain, &allow, &Env::default()), "allow");
    let bad_default = shell_input(harness, &f.plain, UNTIL, None, false);
    let bad = Env::default().var("BASH_DEFAULT_TIMEOUT_MS", "ten minutes");
    assert_eq!(f.decide(&f.plain, &bad_default, &bad), "allow");
}

/// The refusal says what, why, the alternative and the override, and is a
/// line in the audit log under `wait-in-turn`.
fn refusal_text_and_audit(harness: &'static str) {
    if harness != "claude-code" {
        return;
    }
    let (f, scripts) = on_fixture(harness);
    let cmd = format!("bash {}", scripts.join("watch.sh").display());
    let input = shell_input(harness, &f.plain, &cmd, Some(600_000), false);
    let o = f.hook("tool.before", &f.plain, &input, &Env::default());
    assert_eq!(o.status.code(), Some(2));
    let text = String::from_utf8_lossy(&o.stderr);
    for want in [
        "Refused: a foreground sleep loop (in ",
        "watch.sh) with a 600 s time limit",
        "run_in_background: true",
        "FOREMAIN_WAIT_GUARD=off",
        "FOREMAIN_ALLOW=wait-in-turn <command>",
    ] {
        assert!(text.contains(want), "{want} missing from: {text}");
    }
    let audit = std::fs::read_to_string(f.state.join("foremain/audit.jsonl")).unwrap();
    assert!(audit.contains(r#""guard":"wait-in-turn""#), "{audit}");
}

/// The safety guards decide first: a destructive git command before a wait
/// is refused by `destructive-git`, not by `wait-in-turn`.
fn safety_guards_decide_first(harness: &'static str) {
    let (f, _) = on_fixture(harness);
    let input = shell_input(
        harness,
        &f.plain,
        &format!("git reset --hard && {UNTIL}"),
        Some(600_000),
        false,
    );
    assert_eq!(f.decide(&f.plain, &input, &Env::default()), "deny");
    let audit = std::fs::read_to_string(f.state.join("foremain/audit.jsonl")).unwrap();
    assert!(audit.contains(r#""guard":"destructive-git""#), "{audit}");
    assert!(!audit.contains(r#""guard":"wait-in-turn""#), "{audit}");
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
    wait_guard_suite,
    off_by_default_and_switches,
    refusal_text_and_audit,
    safety_guards_decide_first,
);
