//! `foremain hunt` end to end in a hermetic home (design 49): seeded
//! zombies are found with their evidence, the records beside them that are
//! not zombies are left out, and nothing is changed.

#![cfg(target_os = "linux")]

use std::fs;
use std::path::Path;
use std::process::{Child, Command, Stdio};

/// No process has this pid: it is above Linux's largest `pid_max`.
const DEAD_PID: u32 = 4_194_305;

fn fm(home: &Path, args: &[&str]) -> (i32, String, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_foremain"))
        .args(args)
        .env_clear()
        .env("HOME", home)
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("TMUX_TMPDIR", home)
        .env("XDG_STATE_HOME", home.join("state"))
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .current_dir(home)
        .output()
        .unwrap();
    (
        o.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

fn findings(home: &Path, args: &[&str]) -> Vec<(String, String)> {
    let mut a = vec!["hunt", "--json"];
    a.extend(args);
    let (code, out, err) = fm(home, &a);
    assert_eq!(code, 0, "{err}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["dry_run"], true);
    v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            assert!(!f["evidence"].as_array().unwrap().is_empty(), "{f}");
            (
                f["kind"].as_str().unwrap().to_owned(),
                f["subject"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

fn put(p: &Path, text: &str) {
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
}

/// A running process, ended with the test.
struct Sleeper(Child);

impl Drop for Sleeper {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn sleeper() -> Sleeper {
    Sleeper(
        Command::new("sleep")
            .arg("300")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    )
}

/// Field 22 of `/proc/<pid>/stat`: its start in clock ticks.
fn start_ticks(pid: u32) -> u64 {
    let s = fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
    let rest = s.rsplit_once(") ").unwrap().1;
    rest.split_whitespace().nth(19).unwrap().parse().unwrap()
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

#[test]
fn seeded_zombies_are_found_and_their_neighbours_are_not() {
    let t = tempfile::tempdir().unwrap();
    let home = t.path().canonicalize().unwrap();
    let state = home.join("state/foremain");
    let work = home.join("work");
    fs::create_dir_all(&work).unwrap();
    assert_eq!(findings(&home, &[]), []);

    // A ledger entry of a lane foremAIn started; its session is gone.
    let w = work.display().to_string();
    let (code, _, err) = fm(
        &home,
        &[
            "sessions",
            "ledger",
            "record",
            "--session",
            "gone-1",
            "--cwd",
            &w,
            "--brief",
            "briefs/review-3772.md",
        ],
    );
    assert_eq!(code, 0, "{err}");
    let entry = state.join("continuity/ledger/gone-1.json");
    let mut e: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&entry).unwrap()).unwrap();
    e["updated"] = "2026-01-01T00:00:00Z".into();
    put(&entry, &e.to_string());

    // A dead loop lock, one whose pid is now a later process, and a live one.
    let live = sleeper();
    let reused = sleeper();
    let loops = work.join(".foremain/loops");
    put(
        &loops.join("build.lock"),
        &format!("{DEAD_PID} {}\n", now()),
    );
    put(
        &loops.join("old.lock"),
        &format!("{} 1000\n", reused.0.id()),
    );
    put(
        &loops.join("run.lock"),
        &format!("{} {}\n", live.0.id(), now()),
    );

    // A stall notice of the gone session, and one of a session no ledger
    // here knows, which is not judged.
    let notices = state.join("sessions/keeper/stalled-notified.json");
    put(&notices, r#"{"session:gone-1": 1, "session:elsewhere": 1}"#);

    // Two recorded processes of the gone session that still run: an orphan,
    // and one whose pid was reused, which is not.
    let orphan = sleeper();
    let seen = now() - 3600;
    let rec = |pid: u32, start: u64| {
        format!(
            r#""{pid}": {{"pid": {pid}, "start": {start}, "command": "sleep 300", "session": "gone-1", "seen": {seen}, "session_seen": {seen}}}"#
        )
    };
    let procs = state.join("hunt/procs.json");
    put(
        &procs,
        &format!(
            r#"{{"schema_version": 1, "procs": {{{}, {}}}}}"#,
            rec(orphan.0.id(), start_ticks(orphan.0.id())),
            rec(live.0.id(), start_ticks(live.0.id()) + 1),
        ),
    );
    // Under a service manager the test's own processes run in a `.service`
    // unit and are exempt.
    let cgroup = fs::read_to_string("/proc/self/cgroup").unwrap_or_default();
    let in_service = cgroup.lines().any(|l| l.trim_end().ends_with(".service"));

    let files = [
        entry,
        notices,
        procs,
        loops.join("build.lock"),
        loops.join("old.lock"),
    ];
    let read = || files.clone().map(|p| fs::read_to_string(p).unwrap());
    let before = read();
    let mut want = vec![
        (
            "dead-lock".to_owned(),
            loops.join("build.lock").display().to_string(),
        ),
        (
            "dead-lock".to_owned(),
            loops.join("old.lock").display().to_string(),
        ),
        ("gone-owner-row".to_owned(), "session:gone-1".to_owned()),
    ];
    if !in_service {
        want.insert(
            0,
            ("orphan-process".into(), format!("pid {}", orphan.0.id())),
        );
    }
    assert_eq!(findings(&home, &[]), want);
    assert_eq!(
        findings(&home, &["--kind", "gone-owner-row"]),
        [("gone-owner-row".to_owned(), "session:gone-1".to_owned())]
    );

    let (code, out, _) = fm(&home, &["hunt"]);
    assert_eq!(code, 0);
    assert!(out.contains("dry run: nothing was changed"), "{out}");
    assert!(out.contains("(dead-lock · build)"), "{out}");
    assert_eq!(before, read());
}

#[test]
fn a_bad_duration_is_named() {
    let t = tempfile::tempdir().unwrap();
    let home = t.path().canonicalize().unwrap();
    put(
        &home.join("config/foremain/config.yaml"),
        "hunt:\n  empty_after: soon\n",
    );
    let (code, _, err) = fm(&home, &["hunt"]);
    assert_eq!(code, 1);
    assert!(err.contains("hunt.empty_after"), "{err}");
}
