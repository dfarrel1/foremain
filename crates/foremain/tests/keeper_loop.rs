//! The keeper loop itself (`foremain sessions keeper run`, the command its
//! unit runs), over several passes: other tests run one pass (`--once`) or
//! call a pass directly. One computer grants its own bus key `foremain
//! drive`, and the loop runs with a one-second interval. Each request is
//! sent only after the loop acted on the one before, so each is decided on
//! a later pass than the last: a start, a stop and a second start. The
//! harness is a stand-in `claude` that records how it was started.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

const WAIT: Duration = Duration::from_secs(90);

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

fn write(p: &Path, text: &str, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
    fs::set_permissions(p, fs::Permissions::from_mode(mode)).unwrap();
}

fn wait_until(mut ok: impl FnMut() -> bool, what: &str, diag: impl Fn() -> String) {
    let t = Instant::now();
    while t.elapsed() < WAIT {
        if ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("timed out waiting for {what}\n{}", diag());
}

struct Computer {
    _dir: tempfile::TempDir,
    root: PathBuf,
    repo: PathBuf,
    keeper: Option<Child>,
}

impl Computer {
    fn new() -> Computer {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let repo = root.join("widgets");
        write(
            &root.join("config/agent-bus/config.yaml"),
            "party: p1\nmachine: m1\n",
            0o600,
        );
        write(
            &root.join("config/foremain/config.yaml"),
            "sessions:\n  bus: b\n",
            0o600,
        );
        write(&root.join(".claude-acct-work/settings.json"), "{}\n", 0o600);
        // The stand-in harness: one START line per session, then it waits to
        // be stopped. `--version` answers as Claude Code does.
        write(
            &root.join("bin/claude"),
            "#!/bin/sh\nif [ \"$1\" = --version ]; then echo '2.1.339 (Claude Code)'; exit 0; fi\nsid=\nwhile [ $# -gt 0 ]; do [ \"$1\" = --session-id ] && sid=$2; shift; done\necho \"START pid=$$ session=$sid config=$CLAUDE_CONFIG_DIR cwd=$PWD\" >> \"$FAKE_LOG\"\nexec sleep 300\n",
            0o755,
        );
        fs::create_dir_all(root.join("tmux")).unwrap();
        fs::create_dir_all(&repo).unwrap();
        let c = Computer {
            _dir: dir,
            root,
            repo,
            keeper: None,
        };
        c.git(&["init", "-q", "-b", "main"]);
        fs::write(c.repo.join(".agent-bus.yaml"), "bus: b\n").unwrap();
        fs::write(c.repo.join("README.md"), "widgets\n").unwrap();
        c.git(&["add", "."]);
        c.git(&["commit", "-q", "--no-gpg-sign", "-m", "init"]);
        c
    }

    fn env(&self, c: &mut Command) {
        let r = |p: &str| self.root.join(p).to_string_lossy().into_owned();
        c.env_clear()
            .env("HOME", &self.root)
            .env("XDG_STATE_HOME", r("state"))
            .env("XDG_CONFIG_HOME", r("config"))
            .env("TMUX_TMPDIR", r("tmux"))
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .env("FAKE_LOG", r("fake-claude.log"))
            .env(
                "PATH",
                format!("{}:{}", r("bin"), std::env::var("PATH").unwrap_or_default()),
            );
    }

    fn git(&self, args: &[&str]) {
        let mut c = Command::new("git");
        self.env(&mut c);
        let o = c.arg("-C").arg(&self.repo).args(args).output().unwrap();
        assert!(o.status.success(), "git {args:?}: {o:?}");
    }

    fn run(&self, bin: &Path, args: &[&str]) -> Output {
        let mut c = Command::new(bin);
        self.env(&mut c);
        c.args(args)
            .current_dir(&self.repo)
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }

    fn ok(&self, args: &[&str]) -> String {
        let o = self.run(&foremain_bin(), args);
        assert!(
            o.status.success(),
            "foremain {args:?}: {}{}\n--- keeper\n{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr),
            self.keeper_log()
        );
        String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr)
    }

    fn keeper_log(&self) -> String {
        fs::read_to_string(self.root.join("keeper.log")).unwrap_or_default()
    }

    /// One `START` line per session the stand-in harness ran.
    fn starts(&self) -> Vec<String> {
        fs::read_to_string(self.root.join("fake-claude.log"))
            .unwrap_or_default()
            .lines()
            .filter(|l| l.starts_with("START "))
            .map(str::to_owned)
            .collect()
    }

    fn driven(&self) -> Vec<Value> {
        fs::read_to_string(self.root.join("state/foremain/drive/sessions.json"))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    fn running(&self) -> Vec<String> {
        self.driven()
            .iter()
            .filter(|d| d["state"] == "running")
            .filter_map(|d| d["id"].as_str().map(str::to_owned))
            .collect()
    }

    fn start(&self) {
        self.ok(&[
            "drive",
            "start",
            "--on",
            "m1",
            "--repo",
            "widgets",
            "--harness",
            "claude-code",
            "--account",
            "work",
            "--mode",
            "edits",
            "--max-turns",
            "5",
            "--brief",
            self.root.join("brief.md").to_str().unwrap(),
        ]);
    }

    fn diag(&self) -> String {
        format!(
            "--- keeper\n{}\n--- driven\n{:?}\n--- starts\n{:?}",
            self.keeper_log(),
            self.driven(),
            self.starts()
        )
    }
}

impl Drop for Computer {
    fn drop(&mut self) {
        if let Some(mut k) = self.keeper.take() {
            let _ = k.kill();
            let _ = k.wait();
        }
        // Stand-in sessions still waiting.
        for l in self.starts() {
            if let Some(pid) = l.split_whitespace().find_map(|w| w.strip_prefix("pid=")) {
                let _ = Command::new("kill").arg(pid).status();
            }
        }
    }
}

/// Running, as opposed to gone or exited and not yet reaped (a zombie).
fn pid_alive(pid: &str) -> bool {
    fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|s| s.rsplit_once(") ").map(|(_, r)| !r.starts_with('Z')))
        .unwrap_or(false)
}

#[test]
#[allow(clippy::too_many_lines)] // one scenario, read top to bottom
fn the_keeper_loop_acts_on_a_start_a_stop_and_a_second_start_on_later_passes() {
    let mut c = Computer::new();
    let entry: Value = serde_json::from_slice(&c.run(&abusd_bin(), &["keygen"]).stdout).unwrap();
    let key = entry.as_object().unwrap().keys().next().unwrap().clone();
    write(
        &c.root.join("config/agent-bus/trust.json"),
        &serde_json::json!({ "keys": entry }).to_string(),
        0o600,
    );
    let expires = foremain_core::time::utc_seconds(
        i64::try_from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs(),
        )
        .unwrap()
            + 86_400,
    );
    c.ok(&[
        "drive",
        "grant",
        &key,
        "--repo",
        &format!("widgets={}", c.repo.display()),
        "--harness",
        "claude-code",
        "--account",
        "work",
        "--max-mode",
        "edits",
        "--max-turns",
        "5",
        "--max-budget-usd",
        "1",
        "--expires",
        &expires,
    ]);
    fs::write(c.root.join("brief.md"), "Fix the flaky widget test.\n").unwrap();

    let log = fs::File::create(c.root.join("keeper.log")).unwrap();
    let mut k = Command::new(foremain_bin());
    c.env(&mut k);
    c.keeper = Some(
        k.args([
            "sessions",
            "keeper",
            "run",
            "--every",
            "1",
            "--terminal",
            "tmux",
        ])
        .current_dir(&c.root)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log)
        .spawn()
        .unwrap(),
    );
    // The first look starts at the end of the bus (design 42.3): send
    // nothing until the loop has looked once.
    let cursor = c.root.join("state/foremain/drive/cursor-b");
    wait_until(
        || cursor.exists(),
        "the keeper's first look at the bus",
        || c.diag(),
    );

    // Pass A: a start.
    c.start();
    wait_until(
        || c.starts().len() == 1,
        "the first driven session",
        || c.diag(),
    );
    wait_until(
        || c.running().len() == 1,
        "the first session recorded running",
        || c.diag(),
    );
    let first = c.running()[0].clone();
    let line = c.starts()[0].clone();
    assert!(
        line.contains(&format!(
            "config={}",
            c.root.join(".claude-acct-work").display()
        )),
        "the session runs under the granted account's config directory: {line}"
    );
    assert!(
        line.contains(&format!(
            "cwd={}",
            c.repo.join(".foremain/worktrees").display()
        )),
        "the session runs in its own track worktree: {line}"
    );
    let first_pid = line
        .split_whitespace()
        .find_map(|w| w.strip_prefix("pid="))
        .unwrap()
        .to_owned();

    // Pass B: a stop.
    c.ok(&["drive", "stop", "--on", "m1", &first]);
    wait_until(
        || c.running().is_empty(),
        "the first session stopped",
        || c.diag(),
    );
    wait_until(
        || !pid_alive(&first_pid),
        "the first harness process gone",
        || c.diag(),
    );

    // Pass C: a second start, a new session.
    c.start();
    wait_until(
        || c.starts().len() == 2,
        "the second driven session",
        || c.diag(),
    );
    wait_until(
        || c.running().len() == 1,
        "the second session recorded running",
        || c.diag(),
    );
    assert_ne!(c.running()[0], first, "the second start is a new session");

    let ended = c.keeper.as_mut().unwrap().try_wait().unwrap();
    assert!(
        ended.is_none(),
        "the keeper loop is still running after three decisions\n{}",
        c.diag()
    );
}
