//! `foremain loop` (design 15.3): a change that beats the best score is
//! committed, every other change is restored, a change outside `editable`
//! restores the whole iteration, and the loop stops at its cap.

use crate::hook_fixture;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use hook_fixture::{BIN, git, init_repo};

struct Loop {
    _tmp: tempfile::TempDir,
    main: PathBuf,
    wt: PathBuf,
}

const PROGRAM: &str = "---\neditable: [n.txt]\nmetric: cat n.txt\ndirection: higher\nguard: test -s n.txt\ntimebox: 1m\nmax_iterations: 4\nrunner: interactive\n---\nMake n bigger.\n";

fn setup(program: &str) -> Loop {
    let tmp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(tmp.path()).unwrap();
    let main = root.join("main");
    init_repo(&main);
    std::fs::write(main.join("n.txt"), "5\n").unwrap();
    std::fs::write(main.join("other.txt"), "x\n").unwrap();
    git(&main, &["add", "-A"]);
    commit(&main, "start");
    let wt = root.join("wt");
    git(
        &main,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "track/demo",
            wt.to_str().unwrap(),
        ],
    );
    std::fs::create_dir_all(wt.join(".foremain/loops")).unwrap();
    std::fs::write(wt.join(".foremain/loops/demo.md"), program).unwrap();
    Loop {
        _tmp: tmp,
        main,
        wt,
    }
}

fn commit(dir: &Path, msg: &str) {
    git(
        dir,
        &[
            "-c",
            "user.email=t@example.com",
            "-c",
            "user.name=t",
            "commit",
            "-q",
            "-m",
            msg,
        ],
    );
}

fn run_in(dir: &Path, args: &[&str]) -> Output {
    Command::new(BIN)
        .arg("loop")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .output()
        .unwrap()
}

impl Loop {
    fn run(&self, args: &[&str]) -> Output {
        run_in(&self.wt, args)
    }

    fn write(&self, file: &str, text: &str) {
        std::fs::write(self.wt.join(file), text).unwrap();
    }

    fn read(&self, file: &str) -> String {
        std::fs::read_to_string(self.wt.join(file)).unwrap()
    }

    fn results(&self) -> Vec<Vec<String>> {
        self.read(".foremain/loops/demo.results.tsv")
            .lines()
            .skip(1)
            .map(|l| l.split('\t').map(str::to_owned).collect())
            .collect()
    }

    fn log(&self) -> String {
        let o = Command::new("git")
            .args(["log", "--format=%s"])
            .current_dir(&self.wt)
            .output()
            .unwrap();
        String::from_utf8_lossy(&o.stdout).into_owned()
    }
}

fn ok(o: &Output) -> String {
    assert!(
        o.status.success(),
        "exit {:?}\n{}\n{}",
        o.status.code(),
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn err(o: &Output) -> String {
    assert_eq!(o.status.code(), Some(1), "{o:?}");
    let e = String::from_utf8_lossy(&o.stderr).into_owned();
    assert!(e.contains("why:") && e.contains("fix:"), "{e}");
    e
}

#[test]
fn new_writes_a_program_that_parses_and_never_overwrites() {
    let l = setup(PROGRAM);
    ok(&l.run(&["new", "fresh"]));
    let text = l.read(".foremain/loops/fresh.md");
    assert!(text.starts_with("---\neditable:"), "{text}");
    assert!(err(&l.run(&["new", "fresh"])).contains("already exists"));
    assert!(err(&l.run(&["new", "../x"])).contains("name"));
}

#[test]
fn the_loop_runs_only_in_its_own_worktree() {
    let l = setup(PROGRAM);
    std::fs::create_dir_all(l.main.join(".foremain/loops")).unwrap();
    std::fs::write(l.main.join(".foremain/loops/demo.md"), PROGRAM).unwrap();
    let e = err(&run_in(&l.main, &["run", "demo"]));
    assert!(e.contains("own worktree"), "{e}");
}

#[test]
fn keeps_what_beats_the_best_and_restores_the_rest() {
    let l = setup(PROGRAM);

    let out = ok(&l.run(&["run", "demo"]));
    assert!(out.contains("baseline 5"), "{out}");

    l.write("n.txt", "7\n");
    let out = ok(&l.run(&["run", "demo", "--idea", "seven"]));
    assert!(out.contains("kept"), "{out}");
    assert!(
        l.log().starts_with("loop demo: 7 (best was 5): seven"),
        "{}",
        l.log()
    );

    l.write("n.txt", "3\n");
    assert!(ok(&l.run(&["run", "demo"])).contains("reverted"));
    assert_eq!(l.read("n.txt"), "7\n", "the kept score's file is back");

    l.write("n.txt", "9\n");
    l.write("other.txt", "changed\n");
    l.write("stray.txt", "new\n");
    let out = ok(&l.run(&["run", "demo"]));
    assert!(
        out.contains("violation") && out.contains("other.txt"),
        "{out}"
    );
    assert_eq!(l.read("n.txt"), "7\n");
    assert_eq!(l.read("other.txt"), "x\n");
    assert!(!l.wt.join("stray.txt").exists());

    l.write("n.txt", "");
    let out = ok(&l.run(&["run", "demo"]));
    assert!(
        out.contains("reverted") && out.contains("guard failed"),
        "{out}"
    );
    assert_eq!(l.read("n.txt"), "7\n");

    let rows = l.results();
    let outcomes: Vec<&str> = rows.iter().map(|r| r[3].as_str()).collect();
    assert_eq!(
        outcomes,
        ["baseline", "kept", "reverted", "violation", "reverted"]
    );
    assert_eq!(rows[1][2], "7");
    assert_eq!(rows[1][5], "seven");

    l.write("n.txt", "11\n");
    let e = err(&l.run(&["run", "demo"]));
    assert!(e.contains("max_iterations"), "{e}");

    let out = ok(&l.run(&["finish", "demo"]));
    assert!(out.contains("loop demo: 7 (best was 5): seven"), "{out}");
    assert!(out.contains("track/demo"), "{out}");
    let out = ok(&l.run(&["status", "demo"]));
    assert!(out.contains("best 7") && out.contains("4 of 4"), "{out}");
}

#[test]
fn a_changed_program_file_is_a_violation() {
    let l = setup(PROGRAM);
    ok(&l.run(&["run", "demo"]));
    l.write("n.txt", "8\n");
    let p = PROGRAM.replace("max_iterations: 4", "max_iterations: 400");
    l.write(".foremain/loops/demo.md", &p);
    let out = ok(&l.run(&["run", "demo"]));
    assert!(
        out.contains("violation") && out.contains("demo.md"),
        "{out}"
    );
    assert_eq!(l.read(".foremain/loops/demo.md"), PROGRAM);
    assert_eq!(l.read("n.txt"), "5\n");
}

#[test]
fn the_baseline_needs_a_clean_tree_and_a_passing_guard() {
    let l = setup(PROGRAM);
    l.write("n.txt", "6\n");
    assert!(err(&l.run(&["run", "demo"])).contains("baseline"));
    l.write("n.txt", "");
    commit_all(&l.wt);
    assert!(err(&l.run(&["run", "demo"])).contains("guard"));
}

fn commit_all(dir: &Path) {
    git(dir, &["add", "-A", "--", "n.txt"]);
    commit(dir, "empty n");
}

fn fake_runner(l: &Loop, body: &str) -> String {
    let p = l.wt.parent().unwrap().join("fake-runner");
    std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    p.display().to_string()
}

const HEADLESS: &str = "---\neditable: [n.txt]\nmetric: cat n.txt\ndirection: higher\nguard: test -s n.txt\ntimebox: 1m\nmax_iterations: 3\nrunner: codex\nmax_budget_usd: 0.1\nmax_turns: 5\n---\nMake n bigger.\n";

#[test]
fn a_headless_runner_iterates_to_the_cap() {
    let l = setup(HEADLESS);
    // Each turn adds 1 to n.txt.
    let runner = fake_runner(
        &l,
        "n=$(cat n.txt); echo $((n + 1)) > n.txt; echo 'done'; echo 'idea: add one'",
    );
    let dry = ok(&l.run(&["run", "demo", "--program", &runner, "--dry-run"]));
    assert!(dry.contains("\"--sandbox\",\"workspace-write\""), "{dry}");
    assert!(!dry.contains("danger"), "{dry}");

    let out = ok(&l.run(&["run", "demo", "--program", &runner]));
    assert!(out.contains("max_iterations"), "{out}");
    let rows = l.results();
    let scores: Vec<&str> = rows.iter().map(|r| r[2].as_str()).collect();
    assert_eq!(scores, ["5", "6", "7", "8"]);
    assert!(
        rows[1..]
            .iter()
            .all(|r| r[3] == "kept" && r[5] == "add one")
    );
    assert_eq!(l.read("n.txt"), "8\n");
}

#[test]
fn stop_ends_a_headless_loop_after_the_current_iteration() {
    let l = setup(HEADLESS);
    let runner = fake_runner(
        &l,
        &format!("echo 9 > n.txt; {BIN} loop stop demo >/dev/null; echo 'idea: nine'"),
    );
    let out = ok(&l.run(&["run", "demo", "--program", &runner]));
    assert!(out.contains("stopped"), "{out}");
    assert_eq!(l.results().len(), 2, "baseline and one iteration");
}

#[test]
fn a_failing_runner_stops_the_loop_and_restores() {
    let l = setup(HEADLESS);
    let runner = fake_runner(&l, "echo 1 > n.txt; echo 'not signed in' >&2; exit 4");
    let o = l.run(&["run", "demo", "--program", &runner]);
    let e = err(&o);
    assert!(e.contains("not signed in"), "{e}");
    assert_eq!(l.read("n.txt"), "5\n");
}

#[test]
fn a_running_loop_holds_its_lock_and_shows_as_running() {
    let l = setup(HEADLESS);
    let seen = l.wt.parent().unwrap().join("status.json");
    let runner = fake_runner(
        &l,
        &format!(
            "{BIN} loop status demo --json > {}; echo 9 > n.txt; {BIN} loop stop demo >/dev/null; echo 'idea: nine'",
            seen.display()
        ),
    );
    ok(&l.run(&["run", "demo", "--program", &runner]));
    let during: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&seen).unwrap()).unwrap();
    assert_eq!(during["schema_version"], 1);
    assert_eq!(during["state"], "running");
    assert!(during["pid"].as_u64().is_some_and(|p| p > 0), "{during}");
    assert_eq!(during["rows"][0]["outcome"], "baseline");

    let after: serde_json::Value =
        serde_json::from_str(&ok(&l.run(&["status", "demo", "--json"]))).unwrap();
    assert_eq!(after["state"], "idle");
    assert!(ok(&l.run(&["status", "demo"])).contains("not running"));
    assert_eq!(after["best"], 9.0);
    assert!(!l.wt.join(".foremain/loops/demo.lock").exists());

    // A lock held by a live process refuses a second run.
    std::fs::write(
        l.wt.join(".foremain/loops/demo.lock"),
        format!("{} 1\n", std::process::id()),
    )
    .unwrap();
    let e = err(&l.run(&["run", "demo", "--program", &runner]));
    assert!(e.contains("already running") && e.contains("since"), "{e}");
    let shown = ok(&l.run(&["status", "demo"]));
    assert!(
        shown.contains(&format!("running (pid {}, since", std::process::id())),
        "{shown}"
    );
}

#[test]
fn a_stale_lock_from_a_dead_pid_is_replaced() {
    let l = setup(HEADLESS);
    // No process has this pid: above Linux's pid_max.
    std::fs::write(
        l.wt.join(".foremain/loops/demo.lock"),
        "2147483000 1700000000\n",
    )
    .unwrap();
    assert!(ok(&l.run(&["status", "demo"])).contains("not running"));
    let runner = fake_runner(&l, "echo 6 > n.txt; echo 'idea: six'");
    let out = ok(&l.run(&["run", "demo", "--program", &runner]));
    assert!(out.contains("max_iterations"), "{out}");
    assert!(!l.wt.join(".foremain/loops/demo.lock").exists());
}

#[test]
fn a_loop_file_committed_with_track_commit_leaves_a_tree_the_loop_accepts() {
    let l = setup(PROGRAM);
    let record = ".foremain/tracks/tracks/demo.yaml";
    std::fs::create_dir_all(l.wt.join(".foremain/tracks/tracks")).unwrap();
    l.write(
        record,
        "name: demo\nowner: t\npicked_up_at: 2026-05-21T13:00:00Z\nlast_activity_at: 2026-05-21T14:00:00Z\nstatus: active\n",
    );
    git(&l.wt, &["add", record]);
    commit(&l.wt, "start demo");
    let o = Command::new(BIN)
        .args([
            "track",
            "commit",
            "demo",
            "-m",
            "loop: demo program",
            "--paths",
            ".foremain/loops/demo.md",
        ])
        .current_dir(&l.wt)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .output()
        .unwrap();
    ok(&o);
    let out = ok(&l.run(&["run", "demo"]));
    assert!(out.contains("baseline 5"), "{out}");
}
