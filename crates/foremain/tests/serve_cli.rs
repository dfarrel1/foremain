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
        .env("PATH", std::env::var("PATH").unwrap_or_default())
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

/// Start `foremain serve` (with `extra` arguments) in `home`, pair a phone
/// and return what `/api/state` gives it.
fn state_from_server(home: &Path, extra: &[&str]) -> serde_json::Value {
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
    let mut child = cmd(home)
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

    let body = format!("{{\"code\":\"{code}\"}}");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let req = format!(
        "POST /api/pair HTTP/1.1\r\nHost: x\r\nOrigin: {origin}\r\nContent-Type: application/json\r\nX-Foremain-Nonce: nonce-0123456789ab\r\nX-Foremain-Time: {now}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let (status, body) = http(port, &req);
    assert!(status.contains("200"), "{status} {body}");
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    let key = v["key"].as_str().unwrap();
    let (status, body) = http(
        port,
        &format!(
            "GET /api/state HTTP/1.1\r\nHost: x\r\nX-Foremain-Device: {key}\r\nConnection: close\r\n\r\n"
        ),
    );
    let _ = child.kill();
    let _ = child.wait();
    assert!(status.contains("200"), "{status} {body}");
    serde_json::from_str(&body).unwrap()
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
