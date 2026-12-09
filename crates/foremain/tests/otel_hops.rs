#![allow(clippy::too_many_lines)] // one scenario, read top to bottom
//! Bus hops as spans (design 26.1, coordination), on the built binary and a
//! fake OTLP collector: a post from one session, its delivery into another
//! session and that session's acknowledgement become one trace, each hop
//! with the party and person who acted, and no message text leaves (26.2).

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};

use serde_json::Value;

/// A collector that accepts every OTLP/HTTP request and keeps its JSON body.
fn collector() -> (String, Arc<Mutex<Vec<Value>>>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = format!("http://{}", l.local_addr().unwrap());
    let got = Arc::new(Mutex::new(Vec::new()));
    let keep = got.clone();
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            let mut r = BufReader::new(s.try_clone().unwrap());
            let (mut len, mut gzip) = (0usize, false);
            let mut line = String::new();
            loop {
                line.clear();
                if r.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                let l = line.to_ascii_lowercase();
                if let Some(v) = l.strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap_or(0);
                }
                if l.starts_with("content-encoding:") && l.contains("gzip") {
                    gzip = true;
                }
            }
            let mut body = vec![0u8; len];
            r.read_exact(&mut body).unwrap();
            if gzip {
                let mut out = Vec::new();
                flate2::read::GzDecoder::new(&body[..])
                    .read_to_end(&mut out)
                    .unwrap();
                body = out;
            }
            if let Ok(v) = serde_json::from_slice(&body) {
                keep.lock().unwrap().push(v);
            }
            let mut w = s;
            let _ = w.write_all(
                b"HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{}",
            );
        }
    });
    (addr, got)
}

struct Sb {
    _dir: tempfile::TempDir,
    root: PathBuf,
    repo: PathBuf,
    endpoint: String,
}

impl Sb {
    fn run(&self, extra: &[(&str, &str)], args: &[&str], stdin: Option<&str>) -> Output {
        let r = |p: &str| self.root.join(p).to_string_lossy().into_owned();
        let mut c = Command::new(env!("CARGO_BIN_EXE_foremain"));
        c.env_clear()
            .current_dir(&self.repo)
            .args(args)
            .env("HOME", &self.root)
            .env("XDG_STATE_HOME", r("state"))
            .env("XDG_CONFIG_HOME", r("config"))
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("OTEL_EXPORTER_OTLP_ENDPOINT", &self.endpoint)
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (k, v) in extra {
            c.env(k, v);
        }
        let mut child = c.spawn().unwrap();
        if let Some(text) = stdin {
            child
                .stdin
                .take()
                .unwrap()
                .write_all(text.as_bytes())
                .unwrap();
        }
        drop(child.stdin.take());
        child.wait_with_output().unwrap()
    }

    fn ok(&self, extra: &[(&str, &str)], args: &[&str], stdin: Option<&str>) -> String {
        let o = self.run(extra, args, stdin);
        assert!(
            o.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8_lossy(&o.stdout).into_owned()
    }
}

fn sandbox(endpoint: String) -> Sb {
    let dir = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    let cfg = root.join("config/agent-bus");
    fs::create_dir_all(&cfg).unwrap();
    fs::write(cfg.join("config.yaml"), "party: party-a\nmachine: host-a\n").unwrap();
    let repo = root.join("repo");
    fs::create_dir_all(&repo).unwrap();
    let git = |args: &[&str]| {
        let o = Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .output()
            .unwrap();
        assert!(o.status.success(), "git {args:?}");
    };
    git(&["init", "-q"]);
    git(&[
        "commit",
        "-q",
        "--allow-empty",
        "--no-gpg-sign",
        "-m",
        "init",
    ]);
    fs::write(repo.join(".agent-bus.yaml"), "bus: b\n").unwrap();
    Sb {
        _dir: dir,
        root,
        repo,
        endpoint,
    }
}

fn attr<'a>(span: &'a Value, key: &str) -> Option<&'a str> {
    span["attributes"]
        .as_array()?
        .iter()
        .find(|a| a["key"] == key)?["value"]["stringValue"]
        .as_str()
}

fn spans(bodies: &[Value]) -> Vec<Value> {
    let mut out = vec![];
    for b in bodies {
        for rs in b["resourceSpans"].as_array().into_iter().flatten() {
            for ss in rs["scopeSpans"].as_array().into_iter().flatten() {
                out.extend(ss["spans"].as_array().into_iter().flatten().cloned());
            }
        }
    }
    out
}

fn hop_file(root: &Path) -> PathBuf {
    root.join("state/foremain/otel/bus-hops.jsonl")
}

#[test]
fn a_message_post_delivery_and_ack_are_one_trace() {
    let (endpoint, got) = collector();
    let sb = sandbox(endpoint);
    // The first flush only sets its cursors (history is the backfill's).
    sb.ok(&[], &["otel", "flush"], None);

    let a = [
        ("FOREMAIN_SESSION_ID", "sa"),
        ("FOREMAIN_HARNESS", "codex"),
        ("FOREMAIN_OWNER", "admin-a"),
    ];
    let b = [
        ("FOREMAIN_SESSION_ID", "sb"),
        ("FOREMAIN_HARNESS", "claude-code"),
        ("FOREMAIN_OWNER", "teammate-b"),
    ];
    let id = sb
        .ok(
            &a,
            &[
                "bus",
                "post",
                "warn",
                "MARKER_MESSAGE",
                "--to",
                "session:sb",
            ],
            None,
        )
        .trim()
        .to_owned();
    let hook = |event: &str| {
        serde_json::json!({
            "session_id": "sb", "hook_event_name": event,
            "cwd": sb.repo.display().to_string()
        })
        .to_string()
    };
    sb.ok(
        &b,
        &["bus", "deliver", "--harness", "claude-code"],
        Some(&hook("SessionStart")),
    );
    let shown = sb.ok(
        &b,
        &["bus", "deliver", "--harness", "claude-code"],
        Some(&hook("UserPromptSubmit")),
    );
    let _ = shown;
    sb.ok(&b, &["bus", "ack", &id, "--note", "MARKER_NOTE"], None);

    let spool = fs::read_to_string(hop_file(&sb.root)).unwrap();
    assert!(
        !spool.contains("MARKER"),
        "message text in the hop spool:\n{spool}"
    );
    assert!(spool.contains("\"hop\":\"deliver\""), "{spool}");

    sb.ok(&[], &["otel", "flush"], None);
    let bodies = got.lock().unwrap().clone();
    let all = Value::Array(bodies.clone()).to_string();
    assert!(!all.contains("MARKER"), "message text left in the export");
    let hops: Vec<Value> = spans(&bodies)
        .into_iter()
        .filter(|s| attr(s, "foremain.hop").is_some())
        .collect();
    let kinds: Vec<&str> = hops
        .iter()
        .filter_map(|s| attr(s, "foremain.hop"))
        .collect();
    for k in ["post", "deliver", "ack"] {
        assert!(kinds.contains(&k), "no {k} hop in {kinds:?}");
    }
    let trace = hops[0]["traceId"].clone();
    assert!(
        hops.iter().all(|s| s["traceId"] == trace),
        "the hops are not one trace: {hops:#?}"
    );
    let post = hops
        .iter()
        .find(|s| attr(s, "foremain.hop") == Some("post"))
        .unwrap();
    for s in &hops {
        assert_eq!(attr(s, "foremain.party"), Some("party-a"), "{s}");
        if attr(s, "foremain.hop") != Some("post") {
            assert_eq!(s["parentSpanId"], post["spanId"], "{s}");
        }
    }
    assert_eq!(attr(post, "foremain.owner"), Some("admin-a"));
    assert_eq!(attr(post, "foremain.harness"), Some("codex"));
    assert_eq!(attr(post, "messaging.message.id"), Some(id.as_str()));
    let deliver = hops
        .iter()
        .find(|s| attr(s, "foremain.hop") == Some("deliver"))
        .unwrap();
    assert_eq!(attr(deliver, "foremain.owner"), Some("teammate-b"));
    assert_eq!(attr(deliver, "gen_ai.conversation.id"), Some("sb"));
    assert_eq!(attr(deliver, "foremain.bus.origin_owner"), Some("admin-a"));
    // Sent once: the spool is gone after the collector accepted it.
    assert!(!hop_file(&sb.root).exists());
}
