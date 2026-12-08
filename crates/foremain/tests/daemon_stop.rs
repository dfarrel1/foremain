//! How each long-running process ends on SIGTERM, the signal systemd and
//! launchd send to stop a unit: `abusd run`, `foremain serve run` and the
//! keeper loop (`foremain sessions keeper run`). Each runs from its own
//! binary in a temporary home, is sent SIGTERM once it is up, and must end
//! within five seconds without leaving a half-written file in its state.
//!
//! This records today's behavior so that a change to it is a decision, not
//! an accident: `abusd` handles SIGTERM and exits 0; `serve` and the keeper
//! have no handler and end by the signal itself. When a handler lands for
//! either, change its expectation in the same pull request.

use std::fs;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

fn foremain_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_foremain"))
}

fn abusd_bin() -> PathBuf {
    static BUILT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    BUILT
        .get_or_init(|| {
            let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
            let st = Command::new(cargo)
                .args(["build", "-q", "-p", "abusd"])
                .status()
                .unwrap();
            assert!(st.success(), "cargo build -p abusd failed");
            foremain_bin().with_file_name("abusd")
        })
        .clone()
}

/// A free loopback port, different for each call in this process.
fn free_port() -> u16 {
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let start = std::process::id().wrapping_mul(7919);
    for _ in 0..10_000 {
        let n = start.wrapping_add(NEXT.fetch_add(1, Ordering::Relaxed)) % 10_000;
        let port = u16::try_from(40_000 + n).unwrap();
        if std::net::TcpListener::bind(("127.0.0.1", port)).is_ok() {
            return port;
        }
    }
    panic!("no free port");
}

fn private(p: &Path, text: &str) {
    use std::os::unix::fs::PermissionsExt;
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
    fs::set_permissions(p, fs::Permissions::from_mode(0o600)).unwrap();
}

/// A temporary home with a bus identity, nothing else.
struct Home {
    _dir: tempfile::TempDir,
    root: PathBuf,
}

impl Home {
    fn new() -> Home {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        private(
            &root.join("config/agent-bus/config.yaml"),
            "party: p1\nmachine: m1\n",
        );
        fs::create_dir_all(root.join("tmux")).unwrap();
        let h = Home { _dir: dir, root };
        let o = h.cmd(&abusd_bin()).arg("keygen").output().unwrap();
        assert!(o.status.success(), "abusd keygen: {o:?}");
        h
    }

    fn cmd(&self, bin: &Path) -> Command {
        let r = |p: &str| self.root.join(p);
        let mut c = Command::new(bin);
        c.env_clear()
            .env("HOME", &self.root)
            .env("XDG_STATE_HOME", r("state"))
            .env("XDG_CONFIG_HOME", r("config"))
            // The keeper renames tmux windows: a server of its own.
            .env("TMUX_TMPDIR", r("tmux"))
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .current_dir(&self.root)
            .stdin(Stdio::null())
            .stdout(Stdio::null());
        c
    }

    fn spawn(&self, bin: &Path, args: &[&str], log: &str) -> Child {
        let f = fs::File::create(self.root.join(log)).unwrap();
        self.cmd(bin).args(args).stderr(f).spawn().unwrap()
    }

    fn log(&self, name: &str) -> String {
        fs::read_to_string(self.root.join(name)).unwrap_or_default()
    }

    /// Files under state and config that a writer left behind: atomic
    /// writes go through `.<name>.tmp-<pid>-<n>` beside the target, and
    /// every JSON file must parse whole.
    fn half_written(&self) -> Vec<String> {
        let mut bad = Vec::new();
        let mut stack = vec![self.root.join("state"), self.root.join("config")];
        while let Some(d) = stack.pop() {
            for e in fs::read_dir(&d).into_iter().flatten().flatten() {
                let p = e.path();
                let name = e.file_name().to_string_lossy().into_owned();
                if p.is_dir() {
                    stack.push(p);
                } else if name.contains(".tmp") {
                    bad.push(format!("{} (temporary file left)", p.display()));
                } else if p.extension().is_some_and(|x| x == "jsonl") {
                    let t = fs::read_to_string(&p).unwrap_or_default();
                    if !t.is_empty() && !t.ends_with('\n') {
                        bad.push(format!("{} (last line cut off)", p.display()));
                    }
                    for l in t.lines().filter(|l| !l.trim().is_empty()) {
                        if serde_json::from_str::<serde_json::Value>(l).is_err() {
                            bad.push(format!("{} (line does not parse: {l})", p.display()));
                        }
                    }
                } else if p.extension().is_some_and(|x| x == "json") {
                    let t = fs::read_to_string(&p).unwrap_or_default();
                    if serde_json::from_str::<serde_json::Value>(&t).is_err() {
                        bad.push(format!("{} (does not parse)", p.display()));
                    }
                }
            }
        }
        bad
    }
}

fn wait_until(mut ok: impl FnMut() -> bool, what: &str, diag: impl Fn() -> String) {
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(60) {
        if ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("timed out waiting for {what}\n{}", diag());
}

/// Send SIGTERM and wait up to five seconds for the process to end.
fn terminate(child: &mut Child, what: &str) -> ExitStatus {
    assert!(
        child.try_wait().unwrap().is_none(),
        "{what} ended before it was sent SIGTERM"
    );
    let st = Command::new("kill")
        .args(["-TERM", &child.id().to_string()])
        .status()
        .unwrap();
    assert!(st.success(), "kill -TERM {what}");
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(5) {
        if let Some(s) = child.try_wait().unwrap() {
            return s;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = child.kill();
    let _ = child.wait();
    panic!("{what} was still running 5 s after SIGTERM");
}

#[test]
fn abusd_exits_zero_on_sigterm() {
    let h = Home::new();
    private(
        &h.root.join("config/agent-bus/abusd.json"),
        r#"{"buses": ["b"], "poll_ms": 50, "tls": false}"#,
    );
    let mut d = h.spawn(&abusd_bin(), &["run"], "abusd.log");
    wait_until(
        || h.log("abusd.log").contains("abusd: ready"),
        "abusd ready",
        || h.log("abusd.log"),
    );
    let s = terminate(&mut d, "abusd run");
    assert!(
        s.success(),
        "abusd run should exit 0 on SIGTERM, got {s:?}\n{}",
        h.log("abusd.log")
    );
    assert_eq!(h.half_written(), Vec::<String>::new());
}

#[test]
fn serve_ends_by_the_signal_on_sigterm() {
    let h = Home::new();
    let port = free_port();
    let listen = format!("127.0.0.1:{port}");
    let mut d = h.spawn(
        &foremain_bin(),
        &[
            "serve",
            "run",
            "--origin",
            "https://host.example.com",
            "--listen",
            &listen,
        ],
        "serve.log",
    );
    wait_until(
        || std::net::TcpStream::connect(("127.0.0.1", port)).is_ok(),
        "serve listening",
        || h.log("serve.log"),
    );
    let s = terminate(&mut d, "foremain serve run");
    // Today: no SIGTERM handler (refactor plan 1.6, C8). A handler that
    // exits 0 changes this line.
    assert_eq!(
        s.signal(),
        Some(15),
        "serve: expected to end by SIGTERM itself, got {s:?}\n{}",
        h.log("serve.log")
    );
    assert_eq!(h.half_written(), Vec::<String>::new());
}

#[test]
fn the_keeper_loop_ends_by_the_signal_on_sigterm() {
    let h = Home::new();
    private(
        &h.root.join("config/foremain/config.yaml"),
        "sessions:\n  bus: b\n",
    );
    let mut d = h.spawn(
        &foremain_bin(),
        &[
            "sessions",
            "keeper",
            "run",
            "--every",
            "1",
            "--terminal",
            "tmux",
        ],
        "keeper.log",
    );
    // Up and past its first pass: the resources gauge is sampled there.
    wait_until(
        || h.root.join("state/foremain/peripheral").exists(),
        "the keeper's first pass",
        || h.log("keeper.log"),
    );
    std::thread::sleep(Duration::from_millis(1500));
    let s = terminate(&mut d, "foremain sessions keeper run");
    // Today: no SIGTERM handler (refactor plan 1.6, C8).
    assert_eq!(
        s.signal(),
        Some(15),
        "keeper: expected to end by SIGTERM itself, got {s:?}\n{}",
        h.log("keeper.log")
    );
    assert_eq!(h.half_written(), Vec::<String>::new());
}
