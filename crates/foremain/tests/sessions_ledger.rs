//! `foremain sessions ledger` and the dispatcher's `continuity.record` step
//! end to end in a hermetic home (design 36.2).

use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

fn fm(home: &Path, args: &[&str], stdin: Option<&str>, envs: &[(&str, &str)]) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_foremain"));
    c.args(args)
        .env_clear()
        .env("HOME", home)
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("XDG_STATE_HOME", home.join("state"))
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .current_dir(home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in envs {
        c.env(k, v);
    }
    let mut child = c.spawn().unwrap();
    if let Some(s) = stdin {
        child.stdin.take().unwrap().write_all(s.as_bytes()).unwrap();
    }
    drop(child.stdin.take());
    child.wait_with_output().unwrap()
}

fn out(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

fn list_json(home: &Path) -> Vec<serde_json::Value> {
    let o = fm(home, &["sessions", "ledger", "list", "--json"], None, &[]);
    assert!(o.status.success(), "{}", out(&o));
    serde_json::from_slice::<serde_json::Value>(&o.stdout)
        .unwrap()
        .as_array()
        .unwrap()
        .clone()
}

#[test]
fn launchers_record_hooks_keep_and_a_person_ending_closes() {
    let t = tempfile::tempdir().unwrap();
    let home = t.path().canonicalize().unwrap();
    let work = home.join("work");
    fs::create_dir_all(&work).unwrap();
    let w = work.display().to_string();

    let o = fm(
        &home,
        &[
            "sessions",
            "ledger",
            "record",
            "--session",
            "coord-1",
            "--cwd",
            &w,
            "--role",
            "coordinator",
            "--brief",
            "~/inbox/coord.md",
            "--next",
            "post the plan",
            "--loop",
            "20m: /check",
        ],
        None,
        &[("CLAUDE_CONFIG_DIR", "/h/.claude-acct-a")],
    );
    assert!(o.status.success(), "{}", out(&o));
    assert!(out(&o).starts_with("recorded coord-1"), "{}", out(&o));

    // A second record from another folder changes only what it names.
    let o = fm(
        &home,
        &[
            "sessions",
            "ledger",
            "record",
            "--session",
            "coord-1",
            "--doing",
            "planning",
        ],
        None,
        &[],
    );
    assert!(o.status.success(), "{}", out(&o));

    // The dispatcher's step records a session at its start.
    let start =
        format!(r#"{{"hook_event_name":"SessionStart","session_id":"hook-1","cwd":"{w}"}}"#);
    let o = fm(
        &home,
        &["hook", "--harness", "claude-code", "session.start"],
        Some(&start),
        &[],
    );
    assert!(o.status.success(), "{}", out(&o));

    let rows = list_json(&home);
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert_eq!(rows[0]["session_id"], "coord-1");
    assert_eq!(rows[0]["account"], "a");
    assert_eq!(rows[0]["cwd"], w.as_str());
    assert_eq!(rows[0]["next_step"], "post the plan");
    assert_eq!(rows[0]["doing"], "planning");
    assert_eq!(rows[0]["loop_cadence"], "20m: /check");
    assert_eq!(rows[1]["session_id"], "hook-1");
    assert_eq!(rows[1]["role"], "worker");

    // A restart's end keeps the entry; a person ending the session closes it.
    let other = r#"{"hook_event_name":"SessionEnd","session_id":"hook-1","reason":"other"}"#;
    fm(
        &home,
        &["hook", "--harness", "claude-code", "session.end"],
        Some(other),
        &[],
    );
    assert_eq!(list_json(&home).len(), 2);
    let exit =
        r#"{"hook_event_name":"SessionEnd","session_id":"hook-1","reason":"prompt_input_exit"}"#;
    fm(
        &home,
        &["hook", "--harness", "claude-code", "session.end"],
        Some(exit),
        &[],
    );
    assert_eq!(list_json(&home).len(), 1);

    let o = fm(
        &home,
        &["sessions", "ledger", "close", "coord-1"],
        None,
        &[],
    );
    assert!(out(&o).starts_with("closed coord-1"), "{}", out(&o));
    assert_eq!(list_json(&home).len(), 0);
    let o = fm(
        &home,
        &["sessions", "ledger", "list", "--closed"],
        None,
        &[],
    );
    assert!(out(&o).contains("2 entries"), "{}", out(&o));
}

/// A transcript as Claude Code writes it, under an account's config dir.
fn transcript(config: &Path, sid: &str, cwd: &str) {
    let dir = config.join("projects").join(cwd.replace('/', "-"));
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join(format!("{sid}.jsonl")),
        format!(
            "{{\"type\":\"user\",\"sessionId\":\"{sid}\",\"cwd\":\"{cwd}\",\"message\":{{\"content\":\"go\"}}}}\n"
        ),
    )
    .unwrap();
}

#[test]
fn restore_plans_coordinators_first_under_their_accounts_and_says_what_it_skips() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().canonicalize().unwrap();
    let (acct_a, acct_b) = (home.join(".claude-acct-a"), home.join(".claude-acct-b"));
    let work = home.join("work");
    fs::create_dir_all(&work).unwrap();
    let w = work.display().to_string();
    let record = |sid: &str, role: &str, config: &Path, cwd: &str| {
        let c = config.display().to_string();
        let o = fm(
            &home,
            &[
                "sessions",
                "ledger",
                "record",
                "--session",
                sid,
                "--cwd",
                cwd,
                "--role",
                role,
                "--next",
                "carry on",
            ],
            None,
            &[("CLAUDE_CONFIG_DIR", c.as_str())],
        );
        assert!(o.status.success(), "{}", out(&o));
    };
    record("worker-1", "worker", &acct_a, &w);
    transcript(&acct_a, "worker-1", &w);
    record("coord-1", "coordinator", &acct_b, &w);
    transcript(&acct_b, "coord-1", &w);
    let gone = home.join("gone").display().to_string();
    fs::create_dir_all(&gone).unwrap();
    record("lost-1", "lead", &acct_a, &gone);
    fs::remove_dir_all(&gone).unwrap();

    let o = fm(&home, &["sessions", "restore", "--dry-run"], None, &[]);
    let text = out(&o);
    assert!(o.status.success(), "{text}");
    let lines: Vec<&str> = text.lines().collect();
    let pos = |needle: &str| {
        lines
            .iter()
            .position(|l| l.contains(needle))
            .unwrap_or_else(|| panic!("no line with {needle:?} in:\n{text}"))
    };
    let (coord, worker) = (pos("resume coord-1"), pos("resume worker-1"));
    assert!(coord < worker, "coordinator first:\n{text}");
    assert!(
        lines[coord].contains("coordinator") && lines[coord].contains(" b "),
        "{text}"
    );
    assert!(lines[worker].contains(" a "), "{text}");
    assert!(
        lines[pos("skip lost-1")].contains("is gone and there is no pushed branch"),
        "{text}"
    );

    // Only one session, and nothing written by a dry run.
    let o = fm(
        &home,
        &["sessions", "restore", "--dry-run", "--only", "worker"],
        None,
        &[],
    );
    assert!(!out(&o).contains("coord-1"), "{}", out(&o));
    assert!(
        !home
            .join("state/foremain/sessions/launch")
            .join("restore-worker-1.txt")
            .exists()
    );
}

#[test]
fn a_long_run_is_recorded_through_its_phases_and_named_in_the_entry() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().canonicalize().unwrap();
    let w = home.display().to_string();
    let run = |args: &[&str]| {
        let mut v = vec!["sessions", "ledger", "run"];
        v.extend_from_slice(args);
        fm(&home, &v, None, &[])
    };
    let o = fm(
        &home,
        &[
            "sessions",
            "ledger",
            "record",
            "--session",
            "s-1",
            "--cwd",
            &w,
        ],
        None,
        &[],
    );
    assert!(o.status.success(), "{}", out(&o));
    let o = run(&[
        "start",
        "--session",
        "s-1",
        "--id",
        "bench-7",
        "--what",
        "timed bench run",
        "--resume",
        "bench resume 7",
        "--record",
        "~/bench/7.log",
    ]);
    assert!(o.status.success(), "{}", out(&o));
    let o = run(&[
        "phase",
        "--session",
        "s-1",
        "--id",
        "bench-7",
        "warm-up done",
    ]);
    assert!(
        out(&o).contains("run bench-7  running  warm-up done"),
        "{}",
        out(&o)
    );
    let o = run(&["phase", "--session", "s-1", "--id", "nope", "x"]);
    assert!(!o.status.success());
    assert!(
        out(&o).contains("record it with run start first"),
        "{}",
        out(&o)
    );
    let rows = list_json(&home);
    let r = &rows[0]["runs"][0];
    assert_eq!(r["id"], "bench-7");
    assert_eq!(r["phase"], "warm-up done");
    assert_eq!(r["resume"], "bench resume 7");
    assert_eq!(r["state"], "running");
    let o = run(&["end", "--session", "s-1", "--id", "bench-7", "--failed"]);
    assert!(out(&o).contains("failed"), "{}", out(&o));
    assert_eq!(list_json(&home)[0]["runs"][0]["state"], "failed");
}

/// Four running sessions behind a `tmux` that answers `-S <socket>
/// display-message -p -t <pane> <format>` from a table: two in `work`,
/// one in a person's own window, and one whose pane id is also one of
/// `work`'s but on another server. Returns the home, the `PATH` that
/// finds the fake `tmux`, and the processes.
#[cfg(target_os = "linux")]
fn seed_fixture() -> (
    tempfile::TempDir,
    std::path::PathBuf,
    String,
    Vec<std::process::Child>,
) {
    use std::os::unix::fs::PermissionsExt;

    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().canonicalize().unwrap();
    let w = home.display().to_string();
    // A `tmux` that answers `-S <socket> display-message -p -t <pane>
    // <format>` from a table of `socket pane pid session:window`.
    let bin = home.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let panes = home.join("panes");
    let tmux = bin.join("tmux");
    fs::write(
        &tmux,
        format!(
            "#!/bin/sh\nwhile read s p pid place; do\n  if [ \"$s\" = \"$2\" ] && [ \"$p\" = \"$6\" ]; then\n    case \"$7\" in '#{{pane_pid}}') echo \"$pid\";; *) echo \"$place\";; esac\n    exit 0\n  fi\ndone < {}\nexit 1\n",
            panes.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&tmux, fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());

    let resumed = "Read /h/handoffs/6563d88d-d79d-40d7-a145-b56e6454316f-2026-12-18.md first";
    let registry = home.join(".claude/sessions");
    fs::create_dir_all(&registry).unwrap();
    let mut running = Vec::new();
    let mut table = String::new();
    for (sid, socket, pane, place, prompt) in [
        (
            "lane-a-1",
            "/s/a",
            "%1",
            "work:lane-a",
            "Read ~/inbox/lanes/lane-a.md, then begin",
        ),
        ("lane-b-2", "/s/a", "%2", "work:lane-b", resumed),
        (
            "notes-3",
            "/s/a",
            "%3",
            "mine:notes",
            "Read ~/notes/mine.md",
        ),
        ("other-4", "/s/b", "%1", "other:x", "Read ~/notes/other.md"),
    ] {
        let c = Command::new("sh")
            .args(["-c", "read _; :", "claude", prompt])
            .env("TMUX", format!("{socket},1,0"))
            .env("TMUX_PANE", pane)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        // The child has its own command line once it has run `sh`.
        let cmdline = format!("/proc/{}/cmdline", c.id());
        while !fs::read_to_string(&cmdline).unwrap().contains(prompt) {
            std::thread::yield_now();
        }
        fs::write(
            registry.join(format!("{}.json", c.id())),
            serde_json::json!({"sessionId": sid, "pid": c.id(), "cwd": w}).to_string(),
        )
        .unwrap();
        table.push_str(&format!("{socket} {pane} {} {place}\n", c.id()));
        running.push(c);
    }
    fs::write(&panes, table).unwrap();
    (tmp, home, path, running)
}

/// `seed` reads each running session's window and launch prompt from its
/// process, so this runs where `/proc` is.
#[cfg(target_os = "linux")]
#[test]
fn seed_adopts_the_sessions_of_one_tmux_session_with_their_owner_and_brief() {
    let (_tmp, home, path, running) = seed_fixture();

    let seed = |args: &[&str]| {
        let mut all = vec!["sessions", "ledger", "seed"];
        all.extend_from_slice(args);
        fm(&home, &all, None, &[("PATH", path.as_str())])
    };
    let seeded = |args: &[&str]| {
        let o = seed(args);
        assert!(o.status.success(), "{}", out(&o));
        out(&o)
    };
    let of = |rows: &[serde_json::Value], sid: &str| {
        rows.iter()
            .find(|r| r["session_id"] == sid)
            .unwrap_or_else(|| panic!("no {sid} in {rows:?}"))
            .clone()
    };

    // An owner needs sessions to adopt.
    let o = seed(&["--owner", "track:lead"]);
    assert!(!o.status.success(), "{}", out(&o));
    let o = seed(&["--tmux", "work", "--all"]);
    assert!(!o.status.success(), "{}", out(&o));

    // Plain `seed`, run twice, records every session and adopts none.
    for _ in 0..2 {
        let said = seeded(&[]);
        assert!(said.contains("of 4 running session(s)"), "{said}");
    }
    let rows = list_json(&home);
    assert_eq!(rows.len(), 4, "{rows:?}");
    for r in &rows {
        assert!(r["brief"].is_null() && r["owner"].is_null(), "{r}");
    }
    assert_eq!(of(&rows, "other-4")["terminal"], "tmux:other:x");

    let said = seeded(&["--tmux", "work", "--owner", "track:lead"]);
    assert!(
        said.contains("seeded 2 of 2 running session(s)"),
        "the person's own session and the other server's are left out: {said}"
    );
    let rows = list_json(&home);
    assert_eq!(of(&rows, "lane-a-1")["owner"], "track:lead");
    assert_eq!(of(&rows, "lane-a-1")["brief"], "~/inbox/lanes/lane-a.md");
    assert_eq!(of(&rows, "lane-a-1")["terminal"], "tmux:work:lane-a");
    assert_eq!(of(&rows, "lane-b-2")["owner"], "track:lead");
    assert!(
        of(&rows, "lane-b-2")["brief"].is_null(),
        "a resume note is no brief"
    );
    for sid in ["notes-3", "other-4"] {
        assert!(of(&rows, sid)["owner"].is_null(), "{sid} adopted");
    }

    // An owner the launcher gave stays.
    let o = fm(
        &home,
        &[
            "sessions",
            "ledger",
            "record",
            "--session",
            "lane-a-1",
            "--owner",
            "track:other",
        ],
        None,
        &[],
    );
    assert!(o.status.success(), "{}", out(&o));
    seeded(&["--tmux", "work", "--owner", "track:lead"]);
    assert_eq!(of(&list_json(&home), "lane-a-1")["owner"], "track:other");

    // `--all` adopts every one.
    seeded(&["--all", "--owner", "track:lead"]);
    let rows = list_json(&home);
    assert_eq!(of(&rows, "lane-a-1")["owner"], "track:other");
    assert_eq!(of(&rows, "notes-3")["owner"], "track:lead");
    assert_eq!(of(&rows, "notes-3")["brief"], "~/notes/mine.md");
    assert_eq!(of(&rows, "other-4")["brief"], "~/notes/other.md");

    for mut c in running {
        c.kill().unwrap();
        c.wait().unwrap();
    }
}
