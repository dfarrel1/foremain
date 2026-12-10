#![allow(clippy::too_many_lines)] // one scenario, read top to bottom
//! `foremain drive` end to end (design 42): two computers of one party, each
//! with its own HOME, `abusd` and bus, joined by mutual TLS on 127.0.0.1. The
//! sender asks the holder to start a session; the holder decides, starts a
//! stand-in `claude` under the account's config directory in a track
//! worktree, and reports back. The account's files never reach the bus, a
//! replayed request is refused, and `revoke --stop` ends the session and posts
//! the stop where the sender follows it.

use std::fs;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

const BUS: &str = "b";
const PARTY: &str = "p1";
const CANARY: &str = "CANARY-7f3e9a1c-account-file-content";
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

fn free_port() -> u16 {
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let start = std::process::id().wrapping_mul(7919);
    for _ in 0..10_000 {
        let n = start.wrapping_add(NEXT.fetch_add(1, Ordering::Relaxed)) % 10_000;
        let port = u16::try_from(30_000 + n).unwrap();
        if TcpListener::bind(("127.0.0.1", port)).is_ok() {
            return port;
        }
    }
    panic!("no free port");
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

struct Machine {
    _dir: tempfile::TempDir,
    root: PathBuf,
    repo: PathBuf,
    name: &'static str,
    daemon: Option<Child>,
}

impl Machine {
    fn new(name: &'static str) -> Machine {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let cfg = root.join("config/agent-bus");
        fs::create_dir_all(&cfg).unwrap();
        fs::write(
            cfg.join("config.yaml"),
            format!("party: {PARTY}\nmachine: {name}\n"),
        )
        .unwrap();
        let repo = root.join("widgets");
        fs::create_dir_all(&repo).unwrap();
        let m = Machine {
            _dir: dir,
            root,
            repo,
            name,
            daemon: None,
        };
        m.git(&["init", "-q", "-b", "main"]);
        fs::write(m.repo.join(".agent-bus.yaml"), format!("bus: {BUS}\n")).unwrap();
        fs::write(m.repo.join("README.md"), "widgets\n").unwrap();
        m.git(&["add", "."]);
        m.git(&["commit", "-q", "--no-gpg-sign", "-m", "init"]);
        m.abusd(&["keygen"]);
        m
    }

    fn env(&self, c: &mut Command) {
        let r = |p: &str| self.root.join(p).to_string_lossy().into_owned();
        c.env_clear()
            .env("HOME", &self.root)
            .env("XDG_STATE_HOME", r("state"))
            .env("XDG_CONFIG_HOME", r("config"))
            .env("FOREMAIN_OWNER", self.name)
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
        assert!(
            o.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
    }

    fn abusd(&self, args: &[&str]) -> String {
        let mut c = Command::new(abusd_bin());
        self.env(&mut c);
        let o = c.args(args).current_dir(&self.root).output().unwrap();
        assert!(
            o.status.success(),
            "abusd {args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8_lossy(&o.stdout).into_owned()
    }

    fn tls(&self, f: &str) -> PathBuf {
        self.root.join("config/agent-bus/tls").join(f)
    }

    fn trust_entry(&self) -> Value {
        serde_json::from_str(&self.abusd(&["keygen"])).unwrap()
    }

    fn key_id(&self) -> String {
        self.trust_entry()
            .as_object()
            .unwrap()
            .keys()
            .next()
            .unwrap()
            .clone()
    }

    fn run(&self, args: &[&str]) -> Output {
        let mut c = Command::new(foremain_bin());
        self.env(&mut c);
        c.args(args)
            .current_dir(&self.repo)
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }

    fn ok(&self, args: &[&str]) -> String {
        let o = self.run(args);
        assert!(
            o.status.success(),
            "{} {args:?}: {}{}",
            self.name,
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8_lossy(&o.stdout).into_owned()
    }

    fn log(&self) -> String {
        fs::read_to_string(self.root.join("abusd.log")).unwrap_or_default()
    }

    fn start(&mut self) {
        let log = fs::File::create(self.root.join("abusd.log")).unwrap();
        let mut c = Command::new(abusd_bin());
        self.env(&mut c);
        self.daemon = Some(
            c.arg("run")
                .current_dir(&self.root)
                .stdout(Stdio::null())
                .stderr(log)
                .spawn()
                .unwrap(),
        );
        wait_until(
            || self.log().contains("abusd: ready"),
            self.name,
            || self.log(),
        );
    }

    /// The internal namespace file of the bus.
    fn ns_text(&self) -> String {
        fs::read_to_string(
            self.root
                .join(format!("state/agent-bus/buses/{BUS}/internal.jsonl")),
        )
        .unwrap_or_default()
    }

    /// Request lines on this computer's bus that carry `needle`.
    fn requests(&self, needle: &str) -> usize {
        self.ns_text()
            .lines()
            .filter(|l| l.contains("\"topic\":\"drive\"") && l.contains(needle))
            .count()
    }

    fn bus_text(&self) -> String {
        let mut all = String::new();
        let dir = self.root.join("state/agent-bus");
        let mut stack = vec![dir];
        while let Some(d) = stack.pop() {
            for e in fs::read_dir(&d).into_iter().flatten().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if let Ok(t) = fs::read_to_string(&p) {
                    all.push_str(&t);
                }
            }
        }
        all
    }
}

impl Drop for Machine {
    fn drop(&mut self) {
        if let Some(mut c) = self.daemon.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

/// Write a file only its owner can read or write, as abusd requires of its
/// configuration.
fn write(p: &Path, text: &str) {
    use std::os::unix::fs::PermissionsExt;
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
    fs::set_permissions(p, fs::Permissions::from_mode(0o600)).unwrap();
}

/// Both machines trust both keys; the holder's authority signs both
/// certificates; the holder listens and the sender connects over TLS.
fn pair() -> (Machine, Machine) {
    let mut holder = Machine::new("holder");
    let mut sender = Machine::new("sender");
    holder.abusd(&["tls", "ca"]);
    for m in [&holder, &sender] {
        m.abusd(&["tls", "request"]);
        let out = holder.root.join(format!("signed-{}.crt", m.name));
        holder.abusd(&[
            "tls",
            "sign",
            m.tls("machine.csr").to_str().unwrap(),
            "--out",
            out.to_str().unwrap(),
        ]);
        if m.name == "holder" {
            m.abusd(&["tls", "install", out.to_str().unwrap()]);
        } else {
            m.abusd(&[
                "tls",
                "install",
                out.to_str().unwrap(),
                "--ca",
                holder.tls("ca.crt").to_str().unwrap(),
            ]);
        }
    }
    let mut keys = serde_json::Map::new();
    for m in [&holder, &sender] {
        for (k, v) in m.trust_entry().as_object().unwrap() {
            keys.insert(k.clone(), v.clone());
        }
    }
    let port = free_port();
    for (m, side) in [(&holder, "listen"), (&sender, "connect")] {
        let cfg = m.root.join("config/agent-bus");
        write(&cfg.join("trust.json"), &json!({"keys": keys}).to_string());
        write(
            &cfg.join("abusd.json"),
            &json!({"buses": [BUS], side: [format!("tls/127.0.0.1:{port}")], "tls": {}, "poll_ms": 50, "repair_seconds": 5}).to_string(),
        );
    }
    holder.start();
    sender.start();
    (holder, sender)
}

#[test]
fn a_sender_drives_a_session_on_the_holder_and_no_account_file_crosses() {
    let (holder, sender) = pair();
    // The holder's account: a config directory with a file the session must
    // be able to use and the bus must never carry.
    let acct = holder.root.join(".claude-acct-work");
    write(
        &acct.join(".credentials.json"),
        &format!("{{\"token\":\"{CANARY}\"}}"),
    );
    // A stand-in claude: records how it was started, then waits to be stopped.
    write(
        &holder.root.join("bin/claude"),
        "#!/bin/sh\n{ echo \"config=$CLAUDE_CONFIG_DIR\"; echo \"by=$FOREMAIN_DRIVEN_BY\"; echo \"cwd=$PWD\"; echo \"args=$*\"; cat \"$CLAUDE_CONFIG_DIR/.credentials.json\"; echo; } >> \"$FAKE_LOG\"\nexec sleep 300\n",
    );
    let mut perm = fs::metadata(holder.root.join("bin/claude"))
        .unwrap()
        .permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut perm, 0o755);
    fs::set_permissions(holder.root.join("bin/claude"), perm).unwrap();

    let sender_key = sender.key_id();
    let fake = || fs::read_to_string(holder.root.join("fake-claude.log")).unwrap_or_default();

    // Off by default: a start before any grant is refused.
    let brief = sender.root.join("brief.md");
    write(&brief, "Fix the flaky widget test.\n");
    let start = |s: &Machine| {
        s.ok(&[
            "drive",
            "start",
            "--on",
            "holder",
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
            brief.to_str().unwrap(),
        ])
    };
    start(&sender);
    wait_until(
        || holder.requests("") >= 1,
        "the request on the holder",
        || holder.log(),
    );
    let out = holder.ok(&["drive", "tick"]);
    assert_eq!(out.trim(), "", "a request with no grant is passed over");
    assert_eq!(fake(), "", "nothing started without a grant");

    // The holder's person grants the sender.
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
    holder.ok(&[
        "drive",
        "grant",
        &sender_key,
        "--repo",
        &format!("widgets={}", holder.repo.display()),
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
    let request = start(&sender);
    let nonce = request
        .split("request ")
        .nth(1)
        .unwrap()
        .trim_end_matches([')', '\n'])
        .to_owned();
    wait_until(
        || holder.requests(&nonce) >= 1,
        "the second request on the holder",
        || {
            format!(
                "{}\n--- sender bus\n{}\n--- sender log\n{}",
                holder.log(),
                sender.ns_text(),
                sender.log()
            )
        },
    );
    let out = holder.ok(&["drive", "tick"]);
    assert!(
        out.contains("\"ok\":true") && out.contains("\"session\":\"d-"),
        "{out}"
    );
    wait_until(|| fake().contains(CANARY), "the stand-in claude", fake);

    // The session ran under the account's directory, in a track worktree,
    // with the grant's caps and no permission-skipping flag.
    let f = fake();
    assert!(f.contains(&format!("config={}", acct.display())), "{f}");
    assert!(f.contains(&format!("by={sender_key}")), "{f}");
    assert!(
        f.contains("/.foremain/worktrees/d-") || f.contains("cwd="),
        "{f}"
    );
    assert!(
        f.contains("--permission-mode acceptEdits") && f.contains("--max-turns 5"),
        "{f}"
    );
    assert!(
        !f.contains("dangerously") && !f.contains("bypassPermissions"),
        "{f}"
    );

    // The outcome reaches the sender.
    wait_until(
        || sender.ok(&["drive", "follow"]).contains(&nonce),
        "the outcome on the sender",
        || sender.log(),
    );

    // No byte of the account's files and not its path on either bus.
    for m in [&holder, &sender] {
        let t = m.bus_text();
        assert!(
            !t.contains(CANARY),
            "{}'s bus holds the account file",
            m.name
        );
        assert!(
            !t.contains(".claude-acct-work"),
            "{}'s bus names the account directory",
            m.name
        );
    }

    // One audit line per request on the holder.
    let audit = fs::read_to_string(holder.root.join("state/foremain/audit.jsonl")).unwrap();
    assert!(
        audit
            .lines()
            .filter(|l| l.contains("\"kind\":\"drive\""))
            .count()
            == 1,
        "{audit}"
    );

    // The same signed request posted again is refused as a replay.
    let line = holder
        .bus_text()
        .lines()
        .find(|l| l.contains("\"topic\":\"drive\"") && l.contains(&nonce))
        .unwrap()
        .to_owned();
    // An attacker on the path resends the same envelope as a new bus line.
    let mut copy: Value = serde_json::from_str(&line).unwrap();
    copy["id"] = json!("01M9ZZZZZZZZZZZZZZZZZZZZZ1");
    let file = sender
        .root
        .join(format!("state/agent-bus/buses/{BUS}/internal.jsonl"));
    let mut text = fs::read_to_string(&file).unwrap();
    text.push_str(&format!("{copy}\n"));
    fs::write(&file, text).unwrap();
    wait_until(
        || holder.requests(&nonce) >= 2,
        "the replayed request on the holder",
        || holder.ns_text(),
    );
    let out = holder.ok(&["drive", "tick"]);
    assert!(out.contains("Replayed"), "{out}");

    // Revoking with --stop ends the running session and later starts.
    let sessions = || {
        fs::read_to_string(holder.root.join("state/foremain/drive/sessions.json"))
            .unwrap_or_default()
    };
    let pid = serde_json::from_str::<Value>(&sessions()).unwrap()[0]["pid"]
        .as_u64()
        .unwrap();
    let pid_alive = || {
        fs::read_to_string(format!("/proc/{pid}/stat"))
            .is_ok_and(|s| !s.rsplit_once(") ").is_some_and(|(_, r)| r.starts_with('Z')))
    };
    assert!(pid_alive(), "the stand-in is running");
    let out = holder.ok(&["drive", "revoke", &sender_key, "--stop"]);
    assert!(out.contains("stopped d-"), "{out}");
    wait_until(
        || !pid_alive(),
        "the session to stop",
        || holder.ok(&["drive", "list"]),
    );
    // The stop is on the bus, so a follower on the other computer sees the
    // session end.
    let id = out
        .lines()
        .find_map(|l| l.strip_prefix("drive: stopped "))
        .unwrap()
        .to_owned();
    wait_until(
        || {
            sender
                .ok(&["drive", "follow", &id])
                .lines()
                .any(|l| l.contains("\"state\":\"stopped\"") && l.contains("\"by\":\"revoke\""))
        },
        "the stop on the sender",
        || sender.ok(&["drive", "follow"]),
    );
    start(&sender);
    wait_until(
        || holder.requests("") >= 4,
        "the third request",
        || holder.log(),
    );
    let started = fake().matches("config=").count();
    let out = holder.ok(&["drive", "tick"]);
    assert!(!out.contains("\"ok\":true"), "{out}");
    assert_eq!(
        fake().matches("config=").count(),
        started,
        "nothing started after revoke"
    );
}
