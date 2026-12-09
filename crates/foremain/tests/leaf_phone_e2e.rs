//! foreleaf stage L1 end to end (docs/foreleaf.md sections 1, 2.4, 2.7 and
//! 14): an agent makes a page, a person answers it on a phone, the agent
//! reads the typed event. Everything runs through the built `foremain`
//! binary; the person is a Playwright phone browser (`tests/leaf_phone/
//! phone.mjs`, a Pixel 7 viewport with touch) that opens the address
//! `foremain leaf open --phone` prints.
//!
//! It needs a browser, so `cargo test` skips it; the CI job `leaf-phone`
//! runs it. Run it with `FOREMAIN_PLAYWRIGHT=<dir with
//! node_modules/playwright> cargo test -p foremain --test leaf_phone_e2e --
//! --ignored`.

use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::Value;
use sha2::{Digest, Sha256};

const ORIGIN: &str = "https://phone.test";
const NOTE: &str = "hold the migration until Monday";

/// The caller's PATH without any directory that holds a `foremain`, so an
/// installed copy is not the one that runs.
fn system_path() -> String {
    std::env::var("PATH")
        .unwrap_or_default()
        .split(':')
        .filter(|d| !d.is_empty() && !Path::new(d).join("foremain").exists())
        .collect::<Vec<_>>()
        .join(":")
}

struct Home {
    _dir: tempfile::TempDir,
    root: PathBuf,
}

impl Home {
    fn new() -> Home {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let cfg = root.join("config/foremain/config.yaml");
        fs::create_dir_all(cfg.parent().unwrap()).unwrap();
        // The phone address comes from the origin declared for `foremain
        // serve`: `serve.origin` in the built code, `serve.proxy` in the
        // design's words. Both name the same origin here.
        fs::write(
            &cfg,
            format!("serve:\n  origin: {ORIGIN}\n  proxy: {ORIGIN}\n"),
        )
        .unwrap();
        Home { _dir: dir, root }
    }

    fn cmd(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_foremain"));
        c.args(args)
            .current_dir(&self.root)
            .env_clear()
            .env("HOME", &self.root)
            .env("XDG_CONFIG_HOME", self.root.join("config"))
            .env("XDG_STATE_HOME", self.root.join("state"))
            .env("PATH", system_path());
        c
    }

    fn run(&self, args: &[&str]) -> Output {
        self.cmd(args).output().unwrap()
    }

    fn ok(&self, args: &[&str]) -> String {
        let o = self.run(args);
        assert!(
            o.status.success(),
            "foremain {} exited {:?}\nstdout: {}\nstderr: {}",
            args.join(" "),
            o.status.code(),
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8_lossy(&o.stdout).into_owned()
    }
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis()
}

/// Waits for `child` to exit, killing it after `limit`.
fn wait_exit(child: &mut Child, limit: Duration) -> Option<(i32, u128)> {
    let start = Instant::now();
    loop {
        if let Some(s) = child.try_wait().unwrap() {
            return Some((s.code().unwrap_or(-1), now_ms()));
        }
        if start.elapsed() > limit {
            let _ = child.kill();
            return None;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
#[ignore = "needs a browser: FOREMAIN_PLAYWRIGHT names a directory whose node_modules holds playwright"]
#[allow(clippy::too_many_lines)] // one person, one page, start to finish
fn a_phone_answer_reaches_the_agent_as_a_typed_event() {
    let playwright = std::env::var("FOREMAIN_PLAYWRIGHT")
        .expect("FOREMAIN_PLAYWRIGHT names a directory whose node_modules holds playwright");
    let h = Home::new();
    let plan = h.root.join("plan.json");
    fs::write(
        &plan,
        r#"{"version": "0.4", "steps": [{"name": "migrate the event store", "risk": "medium"}]}"#,
    )
    .unwrap();

    // The agent makes the page and checks it.
    h.ok(&[
        "leaf",
        "build",
        "--data",
        "plan.json",
        "--template",
        "approve",
        "-o",
        "plan.html",
    ]);
    let bytes = fs::read(h.root.join("plan.html")).unwrap();
    let digest = format!("sha256:{}", hex::encode(Sha256::digest(&bytes)));
    h.ok(&["leaf", "check", "plan.html"]);
    let got = h.ok(&["leaf", "get", "plan.html", "--digest"]);
    let named = got
        .split_whitespace()
        .find(|w| w.starts_with("sha256:"))
        .unwrap_or_default();
    assert!(
        named.len() >= 19 && digest.starts_with(named),
        "leaf get --digest said {got:?}; the bytes hash to {digest}"
    );
    // The same input gives the same bytes (2.5).
    h.ok(&[
        "leaf",
        "build",
        "--data",
        "plan.json",
        "--template",
        "approve",
        "-o",
        "again.html",
    ]);
    assert_eq!(fs::read(h.root.join("again.html")).unwrap(), bytes);

    // The agent opens it for a phone and waits.
    let port = free_port();
    let mut open = h
        .cmd(&[
            "leaf",
            "open",
            "plan.html",
            "--phone",
            "--timeout",
            "2m",
            "--port",
            &port.to_string(),
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // Each line `open` prints, with the moment it was printed.
    let stdout = open.stdout.take().unwrap();
    let (out_tx, out_rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            let _ = out_tx.send((now_ms(), line));
        }
    });
    let stderr = open.stderr.take().unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            if let Some(i) = line.find("://") {
                let start = line[..i]
                    .rfind(|c: char| c.is_whitespace())
                    .map_or(0, |s| s + 1);
                let url: String = line[start..]
                    .chars()
                    .take_while(|c| !c.is_whitespace())
                    .collect();
                let _ = tx.send(url);
            }
        }
    });
    let url = rx
        .recv_timeout(Duration::from_secs(10))
        .expect("leaf open --phone printed no address within 10 s");
    // HTTPS under the declared origin, at /leaf/ and 128 random bits (2.4).
    let token = url
        .strip_prefix(&format!("{ORIGIN}/leaf/"))
        .unwrap_or_else(|| panic!("phone address {url} is not under {ORIGIN}/leaf/"));
    assert!(
        token.len() >= 22
            && token
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'),
        "token {token:?} is not 128 bits of base64url"
    );

    // The person answers on the phone.
    let out = h.root.join("phone");
    fs::create_dir_all(&out).unwrap();
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/leaf_phone/phone.mjs");
    let phone = Command::new("node")
        .arg(&script)
        .args([url.as_str(), &port.to_string()])
        .arg(&out)
        .env("FOREMAIN_PLAYWRIGHT", &playwright)
        .output()
        .unwrap();
    assert!(
        phone.status.success(),
        "the phone browser failed\n{}{}",
        String::from_utf8_lossy(&phone.stdout),
        String::from_utf8_lossy(&phone.stderr)
    );
    let p: Value = serde_json::from_slice(
        phone
            .stdout
            .split(|b| *b == b'\n')
            .find(|l| l.starts_with(b"{"))
            .unwrap(),
    )
    .unwrap();
    let sandbox = p["sandbox"].as_str().unwrap();
    assert!(
        sandbox.split_whitespace().any(|t| t == "allow-scripts")
            && !sandbox.contains("allow-same-origin"),
        "the viewer frames the page with sandbox {sandbox:?}"
    );
    assert_eq!(p["shown"], "migrate the event store");
    assert_eq!(
        p["fits"], true,
        "the page scrolls sideways at {}",
        p["viewport"]
    );

    // The agent has the typed answer within 2 s of the tap (2.7): timed
    // when `open` printed it, not when this test looked.
    let (code, _) = wait_exit(&mut open, Duration::from_secs(30))
        .expect("leaf open did not exit within 30 s of the send");
    let got: Vec<(u128, String)> = out_rx.iter().collect();
    let printed: String = got
        .iter()
        .map(|(_, l)| l.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(code, 0, "leaf open exited {code}; stdout: {printed}");
    let printed_ms = got
        .iter()
        .find(|(_, l)| !l.trim().is_empty())
        .map(|(t, _)| *t)
        .expect("leaf open printed nothing");
    let tapped = u128::from(p["tapped_at_ms"].as_u64().unwrap());
    let took = printed_ms.saturating_sub(tapped);
    assert!(
        took <= 2_000,
        "the answer took {took} ms from the tap to the agent"
    );

    let lines: Vec<&str> = printed.lines().filter(|l| !l.trim().is_empty()).collect();
    assert_eq!(lines.len(), 1, "leaf open printed {printed:?}");
    let e: Value = serde_json::from_str(lines[0]).unwrap();
    assert_eq!(e["schema"], "leaf.event.v1");
    assert_eq!(
        e["page"],
        digest.as_str(),
        "the event names the page's digest"
    );
    assert_eq!(e["control"], "send");
    assert_eq!(e["kind"], "submit");
    assert_eq!(e["value"]["approve"], "change");
    assert_eq!(e["value"]["notes"], NOTE);
    assert!(e["viewer"].as_str().unwrap().starts_with("v:"));
    assert_eq!(e["id"].as_str().unwrap().len(), 36);
    assert!(e["seq"].is_u64());

    // The inbox holds the same event, and the page still reads as data.
    let events = h.ok(&["leaf", "events", "plan.html", "--json"]);
    assert!(
        events
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .any(|x| x["id"] == e["id"] && x["kind"] == "submit"),
        "leaf events lacks the submit: {events}"
    );
    let data: Value = serde_json::from_str(&h.ok(&["leaf", "get", "plan.html", "--data"])).unwrap();
    assert_eq!(data["steps"][0]["name"], "migrate the event store");
}
