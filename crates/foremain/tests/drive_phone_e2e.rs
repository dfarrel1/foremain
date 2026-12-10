//! Driving a session from a phone, end to end (design 42.5): the built
//! `foremain serve` on the account-holding computer, a paired Pixel 7
//! browser (`tests/drive_phone/phone.mjs`), a stand-in `claude` that logs
//! how it was started, and the holder's bus.
//!
//! Each case is the acceptance test of one issue and fails until that issue
//! is built, so each is ignored with the issue's number. When a case is
//! built, its PR drops the `#[ignore]` reason's "expected to fail" part,
//! adds the case to the CI job `leaf-phone`'s browser step and moves the
//! row in `docs/commands.md` from written to built. Run them with
//! `FOREMAIN_PLAYWRIGHT=<dir with node_modules/playwright> cargo test -p
//! foremain --test drive_phone_e2e -- --ignored`.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

/// The binary under test: this build's, or `FOREMAIN_TEST_BIN` when the test
/// runs on another computer than the one that built it.
fn bin() -> String {
    std::env::var("FOREMAIN_TEST_BIN").unwrap_or_else(|_| env!("CARGO_BIN_EXE_foremain").to_owned())
}
const ORIGIN: &str = "https://phone.test";

/// The stand-in harness: each run appends what it was started with, then
/// sleeps as long as line N of `$HOME/claude-sleeps` says (N = the run).
const STAND_IN: &str = r#"#!/bin/sh
n=$(( $(cat "$HOME/claude-runs" 2>/dev/null || echo 0) + 1 )); echo "$n" > "$HOME/claude-runs"
{ echo "run=$n pid=$$"; echo "by=$FOREMAIN_DRIVEN_BY"; echo "args=$*"; } >> "$HOME/fake-claude.log"
sleep "$(sed -n "${n}p" "$HOME/claude-sleeps" 2>/dev/null | grep . || echo 1)"
echo READY
"#;

/// The account-holding computer: a repository, a bus, a saved brief, an
/// account directory, a running `foremain serve` and one paired phone with
/// a grant. A thread runs the keeper's drive pass every second.
struct Holder {
    _dir: tempfile::TempDir,
    home: PathBuf,
    serve: Child,
    ticking: Arc<AtomicBool>,
    port: u16,
    key: String,
    device: String,
}

impl Drop for Holder {
    fn drop(&mut self) {
        self.ticking.store(false, Ordering::Relaxed);
        let _ = self.serve.kill();
        let _ = self.serve.wait();
    }
}

fn cmd(home: &Path) -> Command {
    let mut c = Command::new(bin());
    c.env_clear()
        .env(
            "PATH",
            format!(
                "{}:{}",
                home.join("bin").display(),
                std::env::var("PATH").unwrap_or_default()
            ),
        )
        .env("HOME", home)
        .env("XDG_STATE_HOME", home.join("state"))
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .current_dir(home)
        .stdin(Stdio::null());
    c
}

fn ok(home: &Path, args: &[&str]) -> String {
    let o = cmd(home).args(args).output().unwrap();
    assert!(
        o.status.success(),
        "foremain {} exited {:?}\n{}{}",
        args.join(" "),
        o.status.code(),
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn write(p: &Path, text: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

/// One HTTP/1.1 request to serve's loopback port: status line and body.
fn http(port: u16, req: &str) -> (String, String) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    s.write_all(req.as_bytes()).unwrap();
    let mut raw = String::new();
    let _ = s.read_to_string(&mut raw);
    let (head, body) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
    (
        head.lines().next().unwrap_or("").to_owned(),
        body.to_owned(),
    )
}

impl Holder {
    /// `sleeps`: how long each stand-in run lasts, in seconds.
    #[allow(clippy::too_many_lines)] // the holder's setup, read top to bottom
    fn start(sleeps: &[u32]) -> Holder {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let home = std::fs::canonicalize(dir.path()).unwrap();
        let repo = home.join("widgets");
        std::fs::create_dir_all(&repo).unwrap();
        for args in [
            &["init", "-q", "-b", "main"][..],
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.com",
                "commit",
                "-q",
                "--allow-empty",
                "--no-gpg-sign",
                "-m",
                "init",
            ],
        ] {
            let o = Command::new("git")
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .arg("-C")
                .arg(&repo)
                .args(args)
                .output()
                .unwrap();
            assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        }
        write(
            &home.join("config/agent-bus/config.yaml"),
            "party: p1\nmachine: holder\n",
        );
        write(
            &home.join("config/foremain/briefs/work.md"),
            "Fix the flaky widget test.\n",
        );
        std::fs::create_dir_all(home.join(".claude-acct-work")).unwrap();
        write(&home.join("bin/claude"), STAND_IN);
        std::fs::set_permissions(
            home.join("bin/claude"),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        write(
            &home.join("claude-sleeps"),
            &(sleeps
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join("\n")
                + "\n"),
        );
        ok(
            &home,
            &[
                "bus",
                "post",
                "--bus",
                "team",
                "info",
                "holder up",
                "--force",
            ],
        );

        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let out = ok(
            &home,
            &["serve", "pair", "--name", "pixel", "--origin", ORIGIN],
        );
        let code = out
            .lines()
            .find_map(|l| l.split_once("#pair=").map(|(_, c)| c.trim().to_owned()))
            .expect("serve pair printed no link");
        let serve = cmd(&home)
            .args([
                "serve",
                "--listen",
                &format!("127.0.0.1:{port}"),
                "--origin",
                ORIGIN,
                "--bus",
                "team",
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let t0 = Instant::now();
        while TcpStream::connect(("127.0.0.1", port)).is_err() {
            assert!(
                t0.elapsed() < Duration::from_secs(10),
                "serve never listened"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        let body = json!({ "code": code }).to_string();
        let (status, v) = http(
            port,
            &format!(
                "POST /api/pair HTTP/1.1\r\nHost: x\r\nOrigin: {ORIGIN}\r\nContent-Type: application/json\r\nX-Foremain-Nonce: nonce-pair-0123456789\r\nX-Foremain-Time: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_secs(),
                body.len()
            ),
        );
        assert!(status.contains("200"), "pairing: {status} {v}");
        let key = serde_json::from_str::<Value>(&v).unwrap()["key"]
            .as_str()
            .unwrap()
            .to_owned();
        let (status, st) = http(
            port,
            &format!(
                "GET /api/state HTTP/1.1\r\nHost: x\r\nX-Foremain-Device: {key}\r\nConnection: close\r\n\r\n"
            ),
        );
        assert!(status.contains("200"), "{status} {st}");
        let device = serde_json::from_str::<Value>(&st).unwrap()["device"]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let expires = foremain_core::time::utc_seconds(
            i64::try_from(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_secs(),
            )
            .unwrap()
                + 3600,
        );
        ok(
            &home,
            &[
                "drive",
                "grant",
                &format!("phone:{device}"),
                "--repo",
                &format!("widgets={}", repo.display()),
                "--harness",
                "claude-code",
                "--account",
                "work",
                "--max-mode",
                "ask",
                "--max-turns",
                "3",
                "--max-budget-usd",
                "0.5",
                "--expires",
                &expires,
            ],
        );
        let ticking = Arc::new(AtomicBool::new(true));
        let (t, h) = (ticking.clone(), home.clone());
        std::thread::spawn(move || {
            while t.load(Ordering::Relaxed) {
                let _ = cmd(&h).args(["drive", "tick", "--bus", "team"]).output();
                std::thread::sleep(Duration::from_secs(1));
            }
        });
        Holder {
            _dir: dir,
            home,
            serve,
            ticking,
            port,
            key,
            device,
        }
    }

    /// Starts the phone in `mode`; its findings arrive as JSON lines.
    fn phone(&self, mode: &str) -> (Child, std::sync::mpsc::Receiver<Value>) {
        let playwright = std::env::var("FOREMAIN_PLAYWRIGHT")
            .expect("FOREMAIN_PLAYWRIGHT names a directory whose node_modules holds playwright");
        let built = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/drive_phone/phone.mjs");
        // Run elsewhere than it was built (FOREMAIN_TEST_BIN), the script is
        // found from the crate directory the test runs in.
        let script = if built.exists() {
            built
        } else {
            PathBuf::from("tests/drive_phone/phone.mjs")
        };
        std::fs::create_dir_all(self.sync()).unwrap();
        let mut child = Command::new("node")
            .arg(script)
            .args([mode, ORIGIN, &self.port.to_string(), &self.key])
            .arg(self.sync())
            .env("FOREMAIN_PLAYWRIGHT", playwright)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let out = child.stdout.take().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for l in BufReader::new(out).lines().map_while(Result::ok) {
                if let Ok(v) = serde_json::from_str::<Value>(&l) {
                    let _ = tx.send(v);
                }
            }
        });
        (child, rx)
    }

    fn sync(&self) -> PathBuf {
        self.home.join("sync")
    }

    /// The `drive-result` events on the holder's bus, as `drive follow`
    /// prints them.
    fn follow(&self) -> String {
        ok(&self.home, &["drive", "follow", "--bus", "team"])
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.home.join("fake-claude.log")).unwrap_or_default()
    }

    /// The pid of stand-in run `n`, once it has started.
    fn run_pid(&self, n: u32, limit: Duration) -> u32 {
        let t0 = Instant::now();
        loop {
            if let Some(p) = self.log().lines().find_map(|l| {
                l.strip_prefix(&format!("run={n} pid="))
                    .and_then(|p| p.trim().parse().ok())
            }) {
                return p;
            }
            assert!(
                t0.elapsed() < limit,
                "stand-in run {n} never started:\n{}",
                self.log()
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

/// The next finding from the phone that has `field`; an error the phone
/// reports fails the test with it.
fn next(rx: &std::sync::mpsc::Receiver<Value>, field: &str, limit: Duration) -> Value {
    let t0 = Instant::now();
    loop {
        let left = limit.saturating_sub(t0.elapsed());
        let v = rx
            .recv_timeout(left)
            .unwrap_or_else(|_| panic!("the phone reported no {field} within {limit:?}"));
        assert!(v.get("error").is_none(), "the phone failed: {}", v["error"]);
        if v.get(field).is_some() {
            return v;
        }
    }
}

/// Whether `pid` still runs. A zombie has stopped: the server that started
/// the harness reaps it only later (#148).
fn alive(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|s| s.rsplit_once(") ").map(|(_, r)| !r.starts_with('Z')))
        .unwrap_or(false)
}

/// #249: the holder stops a session the phone started, and the stop is on
/// the bus, so `drive follow` and the phone's Bus tab both show it ended.
#[test]
#[ignore = "expected to fail until #249 is built: a stop posts nothing on the bus; needs FOREMAIN_PLAYWRIGHT"]
fn a_stop_on_the_holder_reaches_the_bus_and_the_phone() {
    let h = Holder::start(&[60]);
    let (mut phone, rx) = h.phone("stop-on-bus");
    let sid = next(&rx, "started", Duration::from_secs(60))["started"]
        .as_str()
        .expect("the phone could not start a session")
        .to_owned();
    let pid = h.run_pid(1, Duration::from_secs(20));
    ok(
        &h.home,
        &["drive", "revoke", &format!("phone:{}", h.device), "--stop"],
    );
    std::fs::write(h.sync().join("stopped"), "").unwrap();
    let t0 = Instant::now();
    while alive(pid) {
        assert!(
            t0.elapsed() < Duration::from_secs(10),
            "the stopped session still runs"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    let line = next(&rx, "stop_line", Duration::from_secs(60));
    let _ = phone.wait();
    let follow = h.follow();
    assert!(
        follow
            .lines()
            .any(|l| l.contains(&sid) && l.contains("\"state\":\"stopped\"")),
        "drive follow shows no stop for {sid}:\n{follow}"
    );
    assert!(
        line["stop_line"].is_string(),
        "the phone's Bus tab never showed {sid} stopped"
    );
}

/// #250: "to session" on the phone's Bus tab takes the bare id the phone
/// was shown (`d-…`), and the message goes to `session:<id>`.
#[test]
#[ignore = "expected to fail until #250 is built: a bare session id gets 502; needs FOREMAIN_PLAYWRIGHT"]
fn a_post_to_a_bare_session_id_reaches_that_session() {
    let h = Holder::start(&[1]);
    let (mut phone, rx) = h.phone("post-bare-id");
    let p = next(&rx, "post", Duration::from_secs(60));
    let after = next(&rx, "banner_after_refresh", Duration::from_secs(30));
    let _ = phone.wait();
    assert_eq!(
        p["post"]["status"], 200,
        "the post was refused: {}; after a refresh the page said {:?}",
        p["post"]["body"], after["banner_after_refresh"]
    );
    let bus =
        std::fs::read_to_string(h.home.join("state/agent-bus/buses/team/internal.jsonl")).unwrap();
    let line = bus
        .lines()
        .find(|l| l.contains("from the phone to a bare session id"))
        .expect("the message is not on the bus");
    assert!(
        line.contains("session:d-0123456789ab"),
        "not addressed to session:d-0123456789ab: {line}"
    );
}

/// #248: on the phone, the driven session's card sends a message (it
/// reaches the session when its current run ends, as `claude -p --resume`)
/// and stops it, without removing the phone's grant.
///
/// The test sets the page contract: the card is `[data-drive-session="<id>"]`
/// on the Sessions screen, with a field labelled "Message to the session"
/// and the buttons Send and Stop; the routes are `POST /api/drive/send`
/// (`session`, `text`) and `POST /api/drive/stop` (`session`).
#[test]
#[ignore = "expected to fail until #248 is built: the phone has no drive send or stop; needs FOREMAIN_PLAYWRIGHT"]
fn a_phone_sends_to_and_stops_its_driven_session() {
    let h = Holder::start(&[3, 60]);
    let (mut phone, rx) = h.phone("send-and-stop");
    let sid = next(&rx, "started", Duration::from_secs(60))["started"]
        .as_str()
        .expect("the phone could not start a session")
        .to_owned();
    let send = next(&rx, "send", Duration::from_secs(60));
    assert_eq!(
        send["send"]["status"], 200,
        "send: {}",
        send["send"]["body"]
    );
    let pid = h.run_pid(2, Duration::from_secs(30));
    let log = h.log();
    // The second run's whole record: the framed message spans several lines.
    let resumed = log.split("\nrun=").nth(1).unwrap_or_default();
    assert!(
        resumed.contains("--resume") && resumed.contains("also run the widget tests"),
        "the message did not resume the session:\n{log}"
    );
    assert!(log.contains(&format!("by=phone:{}", h.device)), "{log}");
    std::fs::write(h.sync().join("resumed"), "").unwrap();
    let stop = next(&rx, "stop", Duration::from_secs(60));
    assert_eq!(
        stop["stop"]["status"], 200,
        "stop: {}",
        stop["stop"]["body"]
    );
    let t0 = Instant::now();
    while alive(pid) {
        assert!(
            t0.elapsed() < Duration::from_secs(10),
            "the stopped session still runs"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    let line = next(&rx, "stop_line", Duration::from_secs(60));
    let _ = phone.wait();
    assert!(
        line["stop_line"].is_string(),
        "the phone's Bus tab never showed {sid} stopped"
    );
    let list = ok(&h.home, &["drive", "list"]);
    assert!(
        list.contains(&format!("phone:{}", h.device)),
        "a stop from the phone removed its grant:\n{list}"
    );
}
