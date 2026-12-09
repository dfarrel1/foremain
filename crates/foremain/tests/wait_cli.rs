//! `foremain wait` on the built binary: a file, a job folder and a bus
//! message end the wait with one line and the documented exit code.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::Duration;

struct Sb {
    _dir: tempfile::TempDir,
    root: PathBuf,
}

fn sandbox() -> Sb {
    let dir = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    Sb { _dir: dir, root }
}

impl Sb {
    fn cmd(&self, dir: &Path, extra: &[(&str, &str)], args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_foremain"));
        c.env_clear().current_dir(dir).args(args);
        let r = |p: &str| self.root.join(p).to_string_lossy().into_owned();
        c.env("HOME", &self.root)
            .env("XDG_STATE_HOME", r("state"))
            .env("XDG_CONFIG_HOME", r("config"))
            .env("FOREMAIN_OWNER", "o")
            .env("FOREMAIN_BUS", "w")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("PATH", std::env::var("PATH").unwrap_or_default());
        for (k, v) in extra {
            c.env(k, v);
        }
        c
    }

    fn run(&self, dir: &Path, extra: &[(&str, &str)], args: &[&str]) -> Output {
        self.cmd(dir, extra, args).output().unwrap()
    }

    /// A folder to run bus commands from (the bus is `FOREMAIN_BUS=w`).
    fn bus_dir(&self) -> PathBuf {
        let d = self.root.join("repo");
        fs::create_dir_all(&d).unwrap();
        d
    }
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

#[test]
fn a_file_line_ends_the_wait_and_its_absence_times_out_with_exit_3() {
    let sb = sandbox();
    let log = sb.root.join("build.log");
    let path = log.to_string_lossy().into_owned();
    let child = sb
        .cmd(
            &sb.root,
            &[],
            &[
                "wait",
                "file",
                &path,
                "--match",
                "^test result",
                "--timeout",
                "30s",
            ],
        )
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_millis(300));
    fs::write(&log, "compiling\n").unwrap();
    std::thread::sleep(Duration::from_millis(300));
    fs::write(&log, "compiling\ntest result: ok. 9 passed\n").unwrap();
    let o = child.wait_with_output().unwrap();
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    assert_eq!(
        out(&o).trim(),
        format!("file {path}: test result: ok. 9 passed")
    );

    let never = sb.root.join("never").to_string_lossy().into_owned();
    let o = sb.run(&sb.root, &[], &["wait", "file", &never, "--timeout", "1s"]);
    assert_eq!(o.status.code(), Some(3));
    assert_eq!(
        out(&o).trim(),
        format!("timed out after 1s: file {never}: absent")
    );

    let o = sb.run(
        &sb.root,
        &[],
        &["wait", "file", &never, "--timeout", "soon"],
    );
    assert_eq!(o.status.code(), Some(2));
}

#[test]
fn a_failed_job_exits_1_with_its_step() {
    let sb = sandbox();
    let jobs = sb.root.join("jobs");
    fs::create_dir_all(jobs.join("test-all-3")).unwrap();
    fs::write(
        jobs.join("test-all-3/result.json"),
        r#"{"steps":[{"step":"test","ok":false,"why":"exit 101"}]}"#,
    )
    .unwrap();
    let dir = jobs.to_string_lossy().into_owned();
    let o = sb.run(&sb.root, &[], &["wait", "job", "test-all-3", "--dir", &dir]);
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(
        out(&o).trim(),
        "job test-all-3: fail at step test: exit 101"
    );

    let o = sb.run(
        &sb.root,
        &[("FOREMAIN_JOBS_DIR", &dir)],
        &["wait", "job", "missing", "--timeout", "1s"],
    );
    assert_eq!(o.status.code(), Some(3), "{}", out(&o));
}

#[test]
fn a_bus_wait_ends_on_the_named_sender_only() {
    let sb = sandbox();
    let repo = sb.bus_dir();
    let me = [("FOREMAIN_SESSION_ID", "waiter-1")];
    let child = sb
        .cmd(
            &repo,
            &me,
            &["wait", "bus", "--from", "coordinator", "--timeout", "60s"],
        )
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_millis(500));
    let post = |who: &str, sid: &str, msg: &str| {
        let o = sb.run(
            &repo,
            &[("FOREMAIN_AGENT_NAME", who), ("FOREMAIN_SESSION_ID", sid)],
            &["bus", "post", "info", msg],
        );
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    };
    post("lane-2", "lane-2-sid", "not this one");
    std::thread::sleep(Duration::from_millis(2500));
    post("coordinator", "97d849b2-sid", "merged: #12");
    let o = child.wait_with_output().unwrap();
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    let text = out(&o);
    assert!(text.contains("coordinator [update] merged: #12"), "{text}");
    assert!(!text.contains("not this one"), "{text}");

    // A message already on the bus counts only with --since; a session id
    // prefix names its sender too.
    let o = sb.run(
        &repo,
        &me,
        &["wait", "bus", "--from", "97d849b2", "--timeout", "1s"],
    );
    assert_eq!(o.status.code(), Some(3), "{}", out(&o));
    let o = sb.run(
        &repo,
        &me,
        &[
            "wait",
            "bus",
            "--from",
            "97d849b2",
            "--since",
            "10m",
            "--timeout",
            "5s",
        ],
    );
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    assert!(out(&o).contains("merged: #12"));
}
