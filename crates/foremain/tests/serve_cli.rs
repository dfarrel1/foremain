//! `foremain serve`: pairing, revocation, status and the listener policy,
//! through the binary.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_foremain");

fn cmd(home: &Path) -> Command {
    let mut c = Command::new(BIN);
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

fn run(home: &Path, args: &[&str]) -> Output {
    cmd(home).args(args).output().unwrap()
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

#[test]
fn pair_status_revoke() {
    let t = tempfile::tempdir().unwrap();
    let home = t.path();
    let o = run(home, &["serve", "pair", "--name", "phone a"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(text(&o).contains("no origin"), "{}", text(&o));

    std::fs::create_dir_all(home.join("config/foremain")).unwrap();
    std::fs::write(
        home.join("config/foremain/config.yaml"),
        "serve:\n  origin: https://host-a.example.com\n",
    )
    .unwrap();
    let o = run(home, &["serve", "pair", "--name", "phone a"]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    let out = String::from_utf8_lossy(&o.stdout);
    let link = out
        .lines()
        .find(|l| l.starts_with("https://host-a.example.com/#pair="))
        .unwrap_or_else(|| panic!("{out}"));
    assert_eq!(link.len(), "https://host-a.example.com/#pair=".len() + 32);

    let o = run(home, &["serve", "status", "--json"]);
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["origin"], "https://host-a.example.com");
    assert_eq!(v["devices"], serde_json::json!([]));

    let o = run(home, &["serve", "revoke", "phone a"]);
    assert_eq!(o.status.code(), Some(1), "nothing paired yet");
}

#[test]
fn listener_policy_refuses_before_binding() {
    let t = tempfile::tempdir().unwrap();
    let home = t.path();
    for (addr, word) in [
        ("0.0.0.0:8737", "wildcard"),
        ("8.8.8.8:80", "public"),
        ("192.168.1.9:8737", "without TLS"),
    ] {
        let o = run(
            home,
            &[
                "serve",
                "--listen",
                addr,
                "--origin",
                "https://host-a.example.com",
            ],
        );
        assert_eq!(o.status.code(), Some(1), "{addr}");
        assert!(text(&o).contains(word), "{addr}: {}", text(&o));
    }
    let o = run(home, &["serve", "--origin", "http://host-a.example.com"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(text(&o).contains("not HTTPS"));
}

/// One HTTP/1.1 request; the status line and body.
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

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

/// A running `foremain serve` with one paired phone; stopped on drop.
struct Server {
    child: std::process::Child,
    port: u16,
    origin: String,
    key: String,
    n: std::cell::Cell<u32>,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Server {
    /// Start `foremain serve` (with `extra` arguments) in `home` and pair a
    /// phone.
    fn start(home: &Path, extra: &[&str]) -> Server {
        let port = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        let origin = format!("http://127.0.0.1:{port}");
        let o = run(home, &["serve", "pair", "--name", "p", "--origin", &origin]);
        let out = String::from_utf8_lossy(&o.stdout).into_owned();
        let code = out
            .lines()
            .find_map(|l| l.split_once("#pair=").map(|(_, c)| c.to_owned()))
            .unwrap();
        let child = cmd(home)
            .args([
                "serve",
                "--listen",
                &format!("127.0.0.1:{port}"),
                "--origin",
                &origin,
            ])
            .args(extra)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut s = Server {
            child,
            port,
            origin,
            key: String::new(),
            n: std::cell::Cell::new(0),
        };
        let start = Instant::now();
        while TcpStream::connect(("127.0.0.1", port)).is_err() {
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "server never listened"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        let (status, _) = http(
            port,
            "GET /api/state HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
        );
        assert!(status.contains("401"), "{status}");
        let (status, v) = s.post("/api/pair", &serde_json::json!({ "code": code }));
        assert!(status.contains("200"), "{status} {v}");
        v["key"].as_str().unwrap().clone_into(&mut s.key);
        s
    }

    /// What `/api/state` gives the paired phone.
    fn state(&self) -> serde_json::Value {
        let (status, body) = http(
            self.port,
            &format!(
                "GET /api/state HTTP/1.1\r\nHost: x\r\nX-Foremain-Device: {}\r\nConnection: close\r\n\r\n",
                self.key
            ),
        );
        assert!(status.contains("200"), "{status} {body}");
        serde_json::from_str(&body).unwrap()
    }

    /// One write from the paired phone: the status line and JSON body.
    fn post(&self, path: &str, body: &serde_json::Value) -> (String, serde_json::Value) {
        self.n.set(self.n.get() + 1);
        let body = body.to_string();
        let req = format!(
            "POST {path} HTTP/1.1\r\nHost: x\r\nOrigin: {}\r\nContent-Type: application/json\r\nX-Foremain-Device: {}\r\nX-Foremain-Nonce: nonce-0123456789ab-{}\r\nX-Foremain-Time: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            self.origin,
            self.key,
            self.n.get(),
            unix_now(),
            body.len()
        );
        let (status, body) = http(self.port, &req);
        (status, serde_json::from_str(&body).unwrap_or_default())
    }
}

/// Start `foremain serve` (with `extra` arguments) in `home`, pair a phone
/// and return what `/api/state` gives it.
fn state_from_server(home: &Path, extra: &[&str]) -> serde_json::Value {
    Server::start(home, extra).state()
}

#[test]
fn a_paired_phone_reads_state_from_the_running_server() {
    let t = tempfile::tempdir().unwrap();
    let v = state_from_server(t.path(), &[]);
    assert_eq!(v["device"]["name"], "p");
    assert!(v["sessions"].is_array() && v["asks"].is_array(), "{v}");
    assert_eq!(v["loops"]["built"], false);
}

/// Design 11.1: one page shows every computer's sessions. host-b's
/// summary arrives on the bus, as `foremain sessions publish` posts it.
#[test]
fn sessions_published_by_another_computer_are_on_the_page() {
    let t = tempfile::tempdir().unwrap();
    let home = t.path();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let at = foremain_core::time::Timestamp::from_unix(i64::try_from(now).unwrap()).to_string();
    let summary = serde_json::json!({
        "schema_version": 1, "harness": "codex", "session_id": "b-sess-1",
        "name": "billing on host-b", "state": "ask", "machine": "host-b",
        "last_activity": at, "spoke_at": at,
    })
    .to_string();
    let o = cmd(home)
        .args([
            "bus", "post", "--bus", "team", "info", &summary, "--topic", "session", "--force",
        ])
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", text(&o));
    let v = state_from_server(home, &["--bus", "team"]);
    let rows = v["sessions"].as_array().unwrap();
    let b = rows
        .iter()
        .find(|r| r["machine"] == "host-b")
        .unwrap_or_else(|| panic!("host-b's session is missing: {v}"));
    assert_eq!(b["session_id"], "b-sess-1");
    assert_eq!(b["state"], "ask");
    assert!(
        v["status"]["computers"]
            .as_str()
            .unwrap()
            .contains("host-b (via bus team)"),
        "{v}"
    );
}

#[test]
fn a_new_ask_is_pushed_once_to_ntfy() {
    use std::net::TcpListener;
    let t = tempfile::tempdir().unwrap();
    let home = t.path();
    // A stand-in ntfy server that records each request body.
    let ntfy = TcpListener::bind("127.0.0.1:0").unwrap();
    let nport = ntfy.local_addr().unwrap().port();
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    std::thread::spawn(move || {
        for s in ntfy.incoming().flatten() {
            let mut s = s;
            s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            // Read the head, then the body its content-length names.
            let mut req: Vec<u8> = Vec::new();
            let mut chunk = [0u8; 4096];
            loop {
                let n = s.read(&mut chunk).unwrap_or(0);
                if n == 0 {
                    break;
                }
                req.extend_from_slice(&chunk[..n]);
                let text = String::from_utf8_lossy(&req).to_lowercase();
                if let Some(h) = text.find("\r\n\r\n") {
                    let len: usize = text
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length:"))
                        .and_then(|v| v.trim().parse().ok())
                        .unwrap_or(0);
                    if req.len() >= h + 4 + len {
                        break;
                    }
                }
            }
            let _ =
                s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}");
            let _ = tx.send(String::from_utf8_lossy(&req).into_owned());
        }
    });
    let port = {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    std::fs::create_dir_all(home.join("config/foremain")).unwrap();
    std::fs::write(
        home.join("config/foremain/config.yaml"),
        format!(
            "serve:\n  listen: 127.0.0.1:{port}\n  origin: http://127.0.0.1:{port}\n  push:\n    ntfy:\n      url: http://127.0.0.1:{nport}/abc123\n"
        ),
    )
    .unwrap();
    std::fs::create_dir_all(home.join("state/foremain/asks")).unwrap();
    std::fs::write(
        home.join("state/foremain/asks/ask1-sess0001.json"),
        r#"{"schema_version":1,"id":"ask1-sess0001","session_id":"sess0001","session":"api","raised_at":"2026-12-01T10:00:00Z","status":"open","title":"Ship it?"}"#,
    )
    .unwrap();
    let mut child = cmd(home)
        .args(["serve"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let got = rx.recv_timeout(Duration::from_secs(20));
    let _ = child.kill();
    let _ = child.wait();
    let body = got.expect("no notification reached the stand-in ntfy server");
    assert!(body.contains("\"topic\":\"abc123\""), "{body}");
    assert!(body.contains("new ask from api"), "{body}");
    assert!(
        !body.contains("Ship it?"),
        "ask text only with include_text: {body}"
    );
    assert!(body.contains("#ask=ask1-sess0001"), "{body}");
}

/// Post host-b's ask `mabc123-bsess001` on bus `team`, as host-b's
/// `foremain` does when the ask is raised.
fn post_host_b_ask(home: &Path) {
    use foremain_core::ask_bus;
    let summary: ask_bus::AskSummary = serde_json::from_value(serde_json::json!({
        "schema": ask_bus::ASK_SCHEMA, "id": "mabc123-bsess001", "harness": "codex",
        "session_id": "bsess001", "session": "billing", "machine": "host-b",
        "raised_at": "2026-12-04T10:00:00Z", "title": "Deploy the fix?",
        "options": [{"name": "deploy now", "recommended": true}, {"name": "wait"}],
        "route": "self",
    }))
    .unwrap();
    let msg = ask_bus::ask_event(&summary.to_ask());
    let o = cmd(home)
        .args([
            "bus", "post", "--bus", "team", "info", &msg, "--topic", "ask", "--force",
        ])
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", text(&o));
}

/// Design 11.1 and the phase 10 gate: an ask raised on host-b reaches the
/// page on host-a through the bus, and the phone's answer goes back as an
/// `ask-resolved` event that host-b applies (`ask_bus::apply`).
#[test]
fn an_ask_from_another_computer_is_shown_and_answered_through_the_bus() {
    let t = tempfile::tempdir().unwrap();
    let home = t.path();
    post_host_b_ask(home);

    let srv = Server::start(home, &["--bus", "team"]);
    let v = srv.state();
    let shown = v["asks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["id"] == "mabc123-bsess001")
        .unwrap_or_else(|| panic!("host-b's ask is missing: {v}"));
    assert_eq!(shown["machine"], "host-b");
    assert_eq!(shown["remote"]["bus"], "team");

    // Option 1 by number, as the page sends it; posted as its name.
    let (status, body) = srv.post(
        "/api/asks/mabc123-bsess001/answer",
        &serde_json::json!({"text": "1"}),
    );
    assert!(status.contains("200"), "{status} {body}");
    let (status, body) = srv.post(
        "/api/asks/mabc123-bsess001/answer",
        &serde_json::json!({"text": "2"}),
    );
    assert!(
        status.contains("409"),
        "a second answer is refused: {status} {body}"
    );
    let v = srv.state();
    assert!(
        v["asks"]
            .as_array()
            .unwrap()
            .iter()
            .all(|a| a["id"] != "mabc123-bsess001"),
        "an answered ask leaves the queue: {v}"
    );
    drop(srv);

    let o = run(
        home,
        &[
            "bus",
            "read",
            "--bus",
            "team",
            "--topic",
            "ask-resolved",
            "--include-own",
            "--json",
        ],
    );
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(
        out.contains("deploy now") && out.contains("phone:"),
        "{}",
        text(&o)
    );
}

/// A team directory file that is present but does not parse is an error on
/// the asks screen. The bus's asks are not folded without it, because then
/// anyone could resolve them; a resolution is refused until it is fixed.
#[test]
fn a_directory_that_does_not_parse_is_shown_and_nothing_is_folded_without_it() {
    let t = tempfile::tempdir().unwrap();
    let home = t.path();
    post_host_b_ask(home);
    let dir = home.join("config/foremain/converged/team");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("directory.json"), "{ not json").unwrap();

    let srv = Server::start(home, &["--bus", "team"]);
    let v = srv.state();
    assert!(
        v["asks"]
            .as_array()
            .unwrap()
            .iter()
            .all(|a| a["id"] != "mabc123-bsess001"),
        "no unchecked fold: {v}"
    );
    let skipped = v["asks_skipped"].to_string();
    assert!(
        skipped.contains("directory.json"),
        "the error names the file: {v}"
    );
    let (status, body) = srv.post(
        "/api/asks/mabc123-bsess001/answer",
        &serde_json::json!({"text": "1"}),
    );
    assert!(!status.contains("200"), "{status} {body}");
    assert!(
        body.to_string().contains("directory.json"),
        "{status} {body}"
    );
}

/// Design 39.4: the redaction corpus through the real surfaces. Every
/// sample is posted with `foremain bus post`; the bus file at rest holds no
/// credential, and what the paired phone is shown (`/api/state`, which push
/// notifications are made from) holds no credential and no personal data.
/// The page shows the newest bus lines only, so the samples go through in
/// batches of that size, each read before the next is posted.
#[test]
fn the_redaction_corpus_reaches_neither_the_bus_file_nor_the_phone() {
    use foremain_core::redact::corpus;
    let t = tempfile::tempdir().unwrap();
    let home = t.path();
    let samples = corpus::samples();
    // Make the bus exist before the server reads it.
    let o = run(
        home,
        &["bus", "post", "--bus", "team", "info", "start", "--force"],
    );
    assert!(o.status.success(), "{}", text(&o));
    let server = Server::start(home, &["--bus", "team"]);
    let (mut phone_misses, mut shown) = (Vec::new(), 0usize);
    for batch in samples.chunks(20) {
        for s in batch {
            let o = run(
                home,
                &[
                    "bus", "post", "--bus", "team", "--force", "--", "info", &s.text,
                ],
            );
            assert!(o.status.success(), "{}", text(&o));
        }
        let page = server.state().to_string();
        shown += server.state()["bus"]["lines"]
            .as_array()
            .map_or(0, Vec::len);
        for s in batch {
            if page.contains(&s.needle) {
                phone_misses.push((s.category, s.carrier));
            }
        }
    }
    assert!(
        shown >= samples.len(),
        "the page showed {shown} lines for {} samples",
        samples.len()
    );
    assert!(phone_misses.is_empty(), "on the phone: {phone_misses:?}");
    let file =
        std::fs::read_to_string(home.join("state/agent-bus/buses/team/internal.jsonl")).unwrap();
    let at_rest: Vec<_> = samples
        .iter()
        .filter(|s| s.class == corpus::Class::Credential && file.contains(&s.needle))
        .map(|s| (s.category, s.carrier))
        .collect();
    assert!(at_rest.is_empty(), "in the bus file: {at_rest:?}");
    println!(
        "redaction surfaces: {} samples posted, phone misses 0, bus-file credential misses 0",
        samples.len()
    );
}

/// A holder for the phone drive scenarios (design 42.5): a repository
/// `widgets`, a saved brief `fix-tests`, an account `work`, a stand-in
/// `claude` running `claude_sh`, and a running server with one paired
/// phone. `grant` gives that phone a drive grant.
struct PhoneHolder {
    _dir: tempfile::TempDir,
    home: std::path::PathBuf,
    repo: std::path::PathBuf,
    acct: std::path::PathBuf,
    server: Server,
    device: String,
}

impl PhoneHolder {
    fn new(claude_sh: &str) -> PhoneHolder {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let home = std::fs::canonicalize(dir.path()).unwrap();
        let repo = home.join("widgets");
        std::fs::create_dir_all(&repo).unwrap();
        for args in [
            vec!["init", "-q", "-b", "main"],
            vec![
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
                .env("GIT_AUTHOR_NAME", "t")
                .env("GIT_AUTHOR_EMAIL", "t@example.com")
                .env("GIT_COMMITTER_NAME", "t")
                .env("GIT_COMMITTER_EMAIL", "t@example.com")
                .arg("-C")
                .arg(&repo)
                .args(&args)
                .output()
                .unwrap();
            assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        }
        let cfg = home.join("config/agent-bus");
        std::fs::create_dir_all(&cfg).unwrap();
        std::fs::write(cfg.join("config.yaml"), "party: p1\nmachine: holder\n").unwrap();
        let brief_dir = home.join("config/foremain/briefs");
        std::fs::create_dir_all(&brief_dir).unwrap();
        std::fs::write(
            brief_dir.join("fix-tests.md"),
            "Fix the flaky widget test.\n",
        )
        .unwrap();
        let acct = home.join(".claude-acct-work");
        std::fs::create_dir_all(&acct).unwrap();
        std::fs::write(
            acct.join(".credentials.json"),
            "{\"token\":\"CANARY-phone-account\"}",
        )
        .unwrap();
        let bin = home.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("claude"), claude_sh).unwrap();
        std::fs::set_permissions(bin.join("claude"), std::fs::Permissions::from_mode(0o755))
            .unwrap();
        let server = Server::start(&home, &[]);
        let device = server.state()["device"]["id"].as_str().unwrap().to_owned();
        PhoneHolder {
            _dir: dir,
            home,
            repo,
            acct,
            server,
            device,
        }
    }

    fn grant(&self) {
        let expires = foremain_core::time::utc_seconds(i64::try_from(unix_now()).unwrap() + 3600);
        let o = run(
            &self.home,
            &[
                "drive",
                "grant",
                &format!("phone:{}", self.device),
                "--repo",
                &format!("widgets={}", self.repo.display()),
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
        assert!(o.status.success(), "{}", text(&o));
    }
}

fn phone_start_body() -> serde_json::Value {
    serde_json::json!({"brief": "fix-tests", "repo": "widgets", "harness": "claude-code", "account": "work"})
}

/// Design 42.5, through the running server: a paired phone starts a session
/// from a brief saved on this computer, within its grant, under the
/// account's own config directory; outside its grant nothing starts.
#[test]
fn a_phone_starts_a_session_from_a_saved_brief_within_its_grant() {
    let h = PhoneHolder::new(
        "#!/bin/sh\n{ echo \"config=$CLAUDE_CONFIG_DIR\"; echo \"by=$FOREMAIN_DRIVEN_BY\"; echo \"args=$*\"; } >> \"$HOME/fake-claude.log\"\n",
    );
    let (home, acct, server, device) = (&h.home, &h.acct, &h.server, &h.device);
    let start = phone_start_body();

    // No grant: nothing starts.
    let (status, v) = server.post("/api/drive/start", &start);
    assert!(status.contains("403"), "{status} {v}");

    h.grant();
    let s = server.state();
    assert_eq!(
        s["drive"]["briefs"],
        serde_json::json!(["fix-tests"]),
        "{s}"
    );
    assert_eq!(
        s["drive"]["phones"][format!("phone:{device}")]["repos"],
        serde_json::json!(["widgets"])
    );

    let (status, v) = server.post("/api/drive/start", &start);
    assert!(status.contains("200"), "{status} {v}");
    let log = || std::fs::read_to_string(home.join("fake-claude.log")).unwrap_or_default();
    let t0 = Instant::now();
    while !log().contains("args=") {
        assert!(
            t0.elapsed() < Duration::from_secs(20),
            "the stand-in never ran"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    let l = log();
    assert!(l.contains(&format!("config={}", acct.display())), "{l}");
    assert!(l.contains(&format!("by=phone:{device}")), "{l}");
    assert!(
        l.contains("--permission-mode default --max-turns 3 --max-budget-usd 0.5"),
        "{l}"
    );
    assert!(l.contains("Fix the flaky widget test."), "{l}");

    // Outside the grant: refused, nothing more starts.
    let mut other = start.clone();
    other["account"] = serde_json::json!("personal");
    let (status, v) = server.post("/api/drive/start", &other);
    assert!(
        status.contains("403") && v.to_string().contains("AccountNotGranted"),
        "{status} {v}"
    );
    assert_eq!(log().matches("config=").count(), 1);
    let audit = std::fs::read_to_string(home.join("state/foremain/audit.jsonl")).unwrap();
    assert!(
        audit.contains(&format!("\"principal\":\"phone:{device}\"")),
        "{audit}"
    );
    assert!(!audit.contains("CANARY-phone-account"), "{audit}");
}

/// Design 42.5, through the running server: the phone sees the session it
/// started, sends it a message, and stops it; the process ends, the grant
/// stays, and a send to the stopped session is refused with its reason.
#[test]
fn a_phone_sends_to_and_stops_a_session_it_started() {
    let h = PhoneHolder::new("#!/bin/sh\necho $$ > \"$HOME/claude.pid\"\nexec sleep 300\n");
    h.grant();
    let (status, v) = h.server.post("/api/drive/start", &phone_start_body());
    assert!(status.contains("200"), "{status} {v}");
    let pid_file = h.home.join("claude.pid");
    let t0 = Instant::now();
    let pid = loop {
        if let Some(p) = std::fs::read_to_string(&pid_file)
            .ok()
            .and_then(|p| p.trim().parse::<i32>().ok())
        {
            break p;
        }
        assert!(
            t0.elapsed() < Duration::from_secs(20),
            "the stand-in never ran"
        );
        std::thread::sleep(Duration::from_millis(100));
    };
    // The server does not reap the stand-in, so a stopped one is a zombie.
    let alive = || {
        std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|st| {
            st.rsplit(')')
                .next()
                .is_some_and(|r| !r.trim_start().starts_with('Z'))
        })
    };

    let s = h.server.state();
    assert!(s["drive"].get("sessions").is_none(), "{s}");
    let cards = s["cards"]["driven"].as_array().cloned().unwrap_or_default();
    assert_eq!(cards.len(), 1, "{s}");
    assert_eq!(cards[0]["meta"], "widgets · claude-code");
    let session = cards[0]["session"].as_str().unwrap().to_owned();

    let (status, v) = h.server.post(
        "/api/drive/send",
        &serde_json::json!({"session": session, "text": "also run the linter"}),
    );
    assert!(status.contains("200"), "{status} {v}");
    assert_eq!(
        h.server.state()["cards"]["driven"][0]["meta"],
        "widgets · claude-code · 1 queued"
    );

    let (status, v) = h
        .server
        .post("/api/drive/stop", &serde_json::json!({"session": session}));
    assert!(status.contains("200"), "{status} {v}");
    let t0 = Instant::now();
    while alive() {
        assert!(
            t0.elapsed() < Duration::from_secs(10),
            "pid {pid} still runs after stop"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(h.server.state()["cards"]["driven"], serde_json::json!([]));
    let o = run(&h.home, &["drive", "list"]);
    assert!(
        o.status.success() && text(&o).contains(&format!("grant phone:{}", h.device)),
        "{}",
        text(&o)
    );

    let (status, v) = h.server.post(
        "/api/drive/send",
        &serde_json::json!({"session": session, "text": "are you there"}),
    );
    assert!(
        status.contains("403") && v.to_string().contains("SessionEnded"),
        "{status} {v}"
    );
    let audit = std::fs::read_to_string(h.home.join("state/foremain/audit.jsonl")).unwrap();
    assert!(
        audit.contains("\"verb\":\"stop\"") && !audit.contains("also run the linter"),
        "{audit}"
    );
}
