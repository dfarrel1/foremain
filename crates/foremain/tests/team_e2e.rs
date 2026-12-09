#![allow(clippy::too_many_lines, clippy::many_single_char_names)] // one scenario per test, read top to bottom; a, b and c are the three people
//! The hermetic tier of the end-to-end team tests (`docs/team-e2e.md`):
//! three people, each with their own party (their own certificate
//! authority), HOME, accounts and state, their own `abusd` and their own
//! sessions, joined only by the team directory and mutual TLS on
//! 127.0.0.1. Each person's sessions are tagged with a different harness and
//! model provider:
//!
//! | Party | Person | Harness | Model provider tag |
//! |---|---|---|---|
//! | party-a | admin-a | codex | openai |
//! | party-b | teammate-b | claude-code | anthropic |
//! | party-c | teammate-c | pi | ollama |
//!
//! Scenario 7 puts a person with no AI at all in party C's place:
//! teammate-d of party-d works by hand, with the provider `human` and the
//! session `human-teammate-d` that `fm` sets (design 32.1).
//!
//! The sessions are the CLI and hook calls those harnesses make (`bus post`,
//! `bus deliver`, `asks`, `track`), not the harnesses themselves: the live
//! tier (`cargo xtask team-e2e live`) runs the real ones.

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

const BUS: &str = "b";
const NS: &str = "shared/team-acme";
const WAIT: Duration = Duration::from_secs(90);

// ---------- binaries ----------

fn foremain_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_foremain"))
}

/// `abusd`, built beside `foremain` from this same tree. `cargo test -p
/// foremain` does not build another package's binary, and one left from an
/// older tree would test the wrong daemon, so it is built once per run
/// (a no-op when it is current).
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
            let p = foremain_bin().with_file_name("abusd");
            assert!(p.exists(), "no abusd at {}", p.display());
            p
        })
        .clone()
}

/// A port for a daemon to listen on, from 20000 to 29999, outside the
/// kernel's ephemeral range: a port the kernel handed out for `bind(0)` can
/// be handed out again, or taken as the source port of an outgoing
/// connection, before the daemon binds it. Each call in this process takes
/// the next number, so two scenarios running at once never get the same
/// one; the bind proves nothing else holds it now.
fn free_port() -> u16 {
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let start = std::process::id().wrapping_mul(7919).wrapping_add(nanos);
    for _ in 0..10_000 {
        let n = start.wrapping_add(NEXT.fetch_add(1, Ordering::Relaxed)) % 10_000;
        let port = u16::try_from(20_000 + n).unwrap();
        if TcpListener::bind(("127.0.0.1", port)).is_ok() {
            return port;
        }
    }
    panic!("no free port from 20000 to 29999");
}

fn wait_until(mut ok: impl FnMut() -> bool, what: &str, diag: impl Fn() -> String) {
    let start = Instant::now();
    while start.elapsed() < WAIT {
        if ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("timed out waiting for {what}\n{}", diag());
}

fn write_private(p: &Path, text: &str) {
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    let tmp = p.with_extension("tmp");
    fs::write(&tmp, text).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600)).unwrap();
    }
    fs::rename(tmp, p).unwrap();
}

// ---------- a fake OTLP collector ----------

#[derive(Clone)]
struct Collector {
    endpoint: String,
    bodies: Arc<Mutex<Vec<Value>>>,
}

fn collector() -> Collector {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", l.local_addr().unwrap());
    let bodies = Arc::new(Mutex::new(Vec::new()));
    let keep = bodies.clone();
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
            if r.read_exact(&mut body).is_err() {
                continue;
            }
            if gzip {
                let mut out = Vec::new();
                if flate2::read::GzDecoder::new(&body[..])
                    .read_to_end(&mut out)
                    .is_err()
                {
                    continue;
                }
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
    Collector { endpoint, bodies }
}

impl Collector {
    /// Every span received, with its resource's `foremain.party`.
    fn spans(&self) -> Vec<Value> {
        let mut out = vec![];
        for b in self.bodies.lock().unwrap().iter() {
            for rs in b["resourceSpans"].as_array().into_iter().flatten() {
                for ss in rs["scopeSpans"].as_array().into_iter().flatten() {
                    out.extend(ss["spans"].as_array().into_iter().flatten().cloned());
                }
            }
        }
        out
    }
}

fn attr<'a>(span: &'a Value, key: &str) -> Option<&'a str> {
    span["attributes"]
        .as_array()?
        .iter()
        .find(|a| a["key"] == key)?["value"]["stringValue"]
        .as_str()
}

// ---------- one person ----------

struct Person {
    _dir: tempfile::TempDir,
    root: PathBuf,
    repo: PathBuf,
    handle: &'static str,
    party: &'static str,
    harness: &'static str,
    model: &'static str,
    team_port: u16,
    endpoint: String,
    daemon: Option<Child>,
}

impl Person {
    fn new(
        handle: &'static str,
        party: &'static str,
        harness: &'static str,
        model: &'static str,
        otel: &str,
    ) -> Person {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let cfg = root.join("config/agent-bus");
        fs::create_dir_all(&cfg).unwrap();
        fs::write(
            cfg.join("config.yaml"),
            format!("party: {party}\nmachine: {handle}-host\n"),
        )
        .unwrap();
        let repo = root.join("repo");
        fs::create_dir_all(&repo).unwrap();
        let p = Person {
            _dir: dir,
            root,
            repo,
            handle,
            party,
            harness,
            model,
            team_port: free_port(),
            endpoint: otel.to_owned(),
            daemon: None,
        };
        p.git(&["init", "-q"]);
        p.git(&[
            "commit",
            "-q",
            "--allow-empty",
            "--no-gpg-sign",
            "-m",
            "init",
        ]);
        fs::write(p.repo.join(".agent-bus.yaml"), format!("bus: {BUS}\n")).unwrap();
        // Their own authority and machine certificate.
        p.abusd_ok(&["keygen"]);
        p.abusd_ok(&["tls", "ca"]);
        p.abusd_ok(&["tls", "request"]);
        let crt = p.root.join("machine-signed.crt");
        p.abusd_ok(&[
            "tls",
            "sign",
            p.tls("machine.csr").to_str().unwrap(),
            "--out",
            crt.to_str().unwrap(),
        ]);
        p.abusd_ok(&["tls", "install", crt.to_str().unwrap()]);
        // trust.json holds only this person's own machine: teammates come
        // from the directory.
        let entry = p.abusd_ok(&["keygen"]);
        write_private(
            &cfg.join("trust.json"),
            &json!({"keys": serde_json::from_str::<Value>(&entry).unwrap()}).to_string(),
        );
        write_private(
            &cfg.join("abusd.json"),
            &json!({
                "buses": [BUS], "listen": ["tls/127.0.0.1:0"], "tls": {}, "poll_ms": 50, "repair_seconds": 5,
                "team": {
                    "name": "acme",
                    "directory": p.directory_path().display().to_string(),
                    "buses": [BUS],
                    "listen": [format!("tls/127.0.0.1:{}", p.team_port)],
                    "reload_ms": 100
                }
            })
            .to_string(),
        );
        p
    }

    fn git(&self, args: &[&str]) {
        let o = Command::new("git")
            .arg("-C")
            .arg(&self.repo)
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .output()
            .unwrap();
        assert!(o.status.success(), "git {args:?}");
    }

    fn tls(&self, f: &str) -> PathBuf {
        self.root.join("config/agent-bus/tls").join(f)
    }

    /// Where convergence applies the directory; abusd's `team.directory`
    /// names the same file.
    fn directory_path(&self) -> PathBuf {
        self.root
            .join("config/foremain/converged/team/directory.json")
    }

    fn env(&self, c: &mut Command) {
        let r = |p: &str| self.root.join(p).to_string_lossy().into_owned();
        c.env_clear()
            .env("HOME", &self.root)
            .env("XDG_STATE_HOME", r("state"))
            .env("XDG_CONFIG_HOME", r("config"))
            .env("FOREMAIN_OWNER", self.handle)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("OTEL_EXPORTER_OTLP_ENDPOINT", &self.endpoint)
            .env("PATH", std::env::var("PATH").unwrap_or_default());
    }

    fn abusd_ok(&self, args: &[&str]) -> String {
        let mut c = Command::new(abusd_bin());
        self.env(&mut c);
        let o = c.args(args).current_dir(&self.root).output().unwrap();
        assert!(
            o.status.success(),
            "abusd {args:?}: {}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8_lossy(&o.stdout).into_owned()
    }

    /// The directory entry of this person and their machine.
    fn member(&self) -> (Value, Value) {
        let entry: Value = serde_json::from_str(&self.abusd_ok(&["keygen"])).unwrap();
        let (kid, e) = entry.as_object().unwrap().iter().next().unwrap();
        let pem = fs::read_to_string(self.tls("ca.crt")).unwrap();
        let fp = foremain_core::team::pem_fingerprint(&pem).unwrap();
        (
            json!({"handle": self.handle, "party": self.party, "authority_fingerprint": fp,
                   "authority_certificate": pem}),
            json!({"party": self.party, "key_id": kid,
                   "certificate_name": format!("{}.{}-host", self.party, self.handle),
                   "endpoints": [format!("tls/127.0.0.1:{}", self.team_port)],
                   "public": e["public"]}),
        )
    }

    fn set_directory(&self, d: &Value) {
        write_private(
            &self.directory_path(),
            &serde_json::to_string_pretty(d).unwrap(),
        );
    }

    fn log(&self) -> String {
        fs::read_to_string(self.root.join("abusd.log")).unwrap_or_default()
    }

    fn start(&mut self) {
        let log = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.root.join("abusd.log"))
            .unwrap();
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
            &format!("{}'s daemon", self.party),
            || self.log(),
        );
    }

    /// Run `foremain` as one of this person's sessions (`session` empty: by
    /// hand, no harness).
    fn run(
        &self,
        session: &str,
        extra: &[(&str, &str)],
        args: &[&str],
        stdin: Option<&str>,
    ) -> Output {
        let mut c = Command::new(foremain_bin());
        self.env(&mut c);
        if !session.is_empty() {
            c.env("FOREMAIN_SESSION_ID", session)
                .env("FOREMAIN_HARNESS", self.harness)
                .env("FOREMAIN_AGENT_NAME", self.model);
        }
        for (k, v) in extra {
            c.env(k, v);
        }
        let mut child = c
            .args(args)
            .current_dir(&self.repo)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        if let Some(t) = stdin {
            child.stdin.take().unwrap().write_all(t.as_bytes()).unwrap();
        }
        drop(child.stdin.take());
        child.wait_with_output().unwrap()
    }

    fn ok(&self, session: &str, extra: &[(&str, &str)], args: &[&str]) -> String {
        let o = self.run(session, extra, args, None);
        assert!(
            o.status.success(),
            "{} {args:?}: {}{}",
            self.handle,
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8_lossy(&o.stdout).into_owned()
    }

    /// The prompt hook of `session` (the harness's own delivery call).
    fn deliver(&self, session: &str, event: &str) -> String {
        let input = json!({"session_id": session, "hook_event_name": event,
                           "cwd": self.repo.display().to_string()})
        .to_string();
        let o = self.run(
            session,
            &[],
            &["bus", "deliver", "--harness", "claude-code"],
            Some(&input),
        );
        String::from_utf8_lossy(&o.stdout).into_owned()
    }

    fn team_file(&self) -> String {
        fs::read_to_string(
            self.root
                .join("state/agent-bus/buses")
                .join(BUS)
                .join("shared/team-acme.jsonl"),
        )
        .unwrap_or_default()
    }

    fn holds(&self, needle: &str) -> bool {
        self.team_file().contains(needle)
    }
}

impl Drop for Person {
    fn drop(&mut self) {
        if let Some(mut c) = self.daemon.take() {
            let _ = Command::new("kill")
                .args(["-CONT", &c.id().to_string()])
                .status();
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

const SHARED: (&str, &str) = ("FOREMAIN_BUS_SHARED", "1");

// ---------- links the test can cut ----------

/// A TCP relay in front of one person's team link, used by one other
/// person: the directory each person's daemon reads names the relays, so
/// every link between two people runs through one the test can cut (close
/// every connection and refuse new ones) and restore. A cut is a partition:
/// both sides keep running and accepting their own sessions' posts.
struct Relay {
    port: u16,
    cut: Arc<std::sync::atomic::AtomicBool>,
    conns: Arc<Mutex<Vec<std::net::TcpStream>>>,
}

fn relay(target: u16) -> Relay {
    use std::sync::atomic::Ordering;
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let cut = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let conns: Arc<Mutex<Vec<std::net::TcpStream>>> = Arc::new(Mutex::new(Vec::new()));
    let (c2, k2) = (cut.clone(), conns.clone());
    std::thread::spawn(move || {
        for inbound in l.incoming().flatten() {
            if c2.load(Ordering::SeqCst) {
                let _ = inbound.shutdown(std::net::Shutdown::Both);
                continue;
            }
            let Ok(outbound) = std::net::TcpStream::connect(("127.0.0.1", target)) else {
                continue;
            };
            let pipe = |mut from: std::net::TcpStream, mut to: std::net::TcpStream| {
                std::thread::spawn(move || {
                    let _ = std::io::copy(&mut from, &mut to);
                    let _ = to.shutdown(std::net::Shutdown::Both);
                });
            };
            {
                let mut k = k2.lock().unwrap();
                k.push(inbound.try_clone().unwrap());
                k.push(outbound.try_clone().unwrap());
            }
            pipe(inbound.try_clone().unwrap(), outbound.try_clone().unwrap());
            pipe(outbound, inbound);
        }
    });
    Relay { port, cut, conns }
}

impl Relay {
    fn cut(&self) {
        self.cut.store(true, std::sync::atomic::Ordering::SeqCst);
        for s in self.conns.lock().unwrap().drain(..) {
            let _ = s.shutdown(std::net::Shutdown::Both);
        }
    }

    fn restore(&self) {
        self.cut.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

// ---------- the team ----------

/// Three people, their daemons running, every directory listing them all.
struct Team {
    a: Person,
    b: Person,
    c: Person,
    members: Vec<(Value, Value)>,
    /// `relays[v][t]`: the relay person `v`'s daemon reaches person `t`
    /// through (`None` on the diagonal).
    relays: Vec<Vec<Option<Relay>>>,
    otel: Collector,
}

fn directory(members: &[&(Value, Value)], roles: &[(&str, &str)]) -> Value {
    let mut people: Vec<Value> = members.iter().map(|m| m.0.clone()).collect();
    for p in &mut people {
        let r: Vec<&str> = roles
            .iter()
            .filter(|(h, _)| p["handle"] == *h)
            .map(|(_, r)| *r)
            .collect();
        p["roles"] = json!(r);
    }
    json!({
        "schema_version": 1, "team": "acme", "admins": ["admin-a"],
        "people": people,
        "machines": members.iter().map(|m| m.1.clone()).collect::<Vec<_>>(),
        "spaces": []
    })
}

fn team() -> Team {
    team_with(|otel| Person::new("teammate-c", "party-c", "pi", "ollama-qwen", otel))
}

/// A, B and a third person `third` makes from the collector's endpoint.
fn team_with(third: impl FnOnce(&str) -> Person) -> Team {
    let otel = collector();
    let a = Person::new("admin-a", "party-a", "codex", "openai-gpt", &otel.endpoint);
    let b = Person::new(
        "teammate-b",
        "party-b",
        "claude-code",
        "anthropic-claude",
        &otel.endpoint,
    );
    let c = third(&otel.endpoint);
    let members = vec![a.member(), b.member(), c.member()];
    let ports = [a.team_port, b.team_port, c.team_port];
    let relays = (0..3)
        .map(|v| (0..3).map(|t| (v != t).then(|| relay(ports[t]))).collect())
        .collect();
    let mut t = Team {
        a,
        b,
        c,
        members,
        relays,
        otel,
    };
    t.set_directories(&[0, 1, 2], &[0, 1, 2]);
    t.a.start();
    t.b.start();
    t.c.start();
    t
}

impl Team {
    fn all(&self) -> [&Person; 3] {
        [&self.a, &self.b, &self.c]
    }

    /// Write, for each of `viewers`, the directory of `members`, with every
    /// other person's endpoint replaced by the viewer's relay to them: the
    /// same people, machines and keys, reached through links the test owns.
    fn set_directories(&self, viewers: &[usize], members: &[usize]) {
        for &v in viewers {
            let mut list: Vec<(Value, Value)> =
                members.iter().map(|&i| self.members[i].clone()).collect();
            for (m, &i) in list.iter_mut().zip(members) {
                if let Some(r) = &self.relays[v][i] {
                    m.1["endpoints"] = json!([format!("tls/127.0.0.1:{}", r.port)]);
                }
            }
            let d = directory(
                &list.iter().collect::<Vec<_>>(),
                &[("teammate-c", "reviewer")],
            );
            self.all()[v].set_directory(&d);
        }
    }

    /// The relays of every link to and from person `i`.
    fn links_of(&self, i: usize) -> impl Iterator<Item = &Relay> {
        self.relays.iter().enumerate().flat_map(move |(v, row)| {
            row.iter()
                .enumerate()
                .filter(move |(t, _)| v == i || *t == i)
                .filter_map(|(_, r)| r.as_ref())
        })
    }

    /// Cut every link to and from person `i`.
    fn partition(&self, i: usize) {
        self.links_of(i).for_each(Relay::cut);
    }

    fn heal(&self, i: usize) {
        self.links_of(i).for_each(Relay::restore);
    }

    fn logs(&self) -> String {
        self.all()
            .iter()
            .map(|p| format!("--- {}\n{}", p.party, p.log()))
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn wait_all(&self, needle: &str, who: &[&Person]) {
        for p in who {
            wait_until(
                || p.holds(needle),
                &format!("{needle:?} on {}", p.party),
                || self.logs(),
            );
        }
    }

    /// Every hop span the collector has received.
    fn hops(&self) -> Vec<(String, String, String, String, bool, String)> {
        self.otel
            .spans()
            .iter()
            .filter_map(|s| {
                Some((
                    attr(s, "foremain.hop")?.to_owned(),
                    attr(s, "foremain.party").unwrap_or("").to_owned(),
                    attr(s, "foremain.owner").unwrap_or("").to_owned(),
                    attr(s, "messaging.message.id").unwrap_or("").to_owned(),
                    attr(s, "foremain.hop.outcome") == Some("refused"),
                    s["traceId"].as_str().unwrap_or("").to_owned(),
                ))
            })
            .collect()
    }
}

fn post(p: &Person, session: &str, msg: &str, to: &str) -> String {
    let mut args = vec!["bus", "post", "info", msg, "--ns", NS];
    if !to.is_empty() {
        args.extend(["--to", to]);
    }
    p.ok(session, &[SHARED], &args).trim().to_owned()
}

/// The ids of the team-space events in a file, in file order.
fn ids(file: &str) -> Vec<String> {
    file.lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter_map(|v| v["id"].as_str().map(String::from))
        .collect()
}

/// Scenario 1: a message from party A's Codex session on machine 1 reaches
/// party B's Claude Code session on machine 2 (its prompt hook puts it in
/// the session's context) and is acknowledged; the acknowledgement comes
/// back to A.
#[test]
fn scenario_1_a_message_from_party_a_codex_on_machine_1_reaches_party_b_claude_on_machine_2_and_is_acked()
 {
    let t = team();
    let (a, b, c) = (&t.a, &t.b, &t.c);
    b.deliver("b-claude", "SessionStart");
    let id = post(a, "a-codex", "hello from party-a codex", "party:party-b");
    t.wait_all(&id, &[b, c]);
    let shown = b.deliver("b-claude", "UserPromptSubmit");
    assert!(
        shown.contains("hello from party-a codex"),
        "delivered: {shown:?}"
    );
    b.ok(
        "b-claude",
        &[SHARED],
        &["bus", "ack", &id, "--ns", NS, "--note", "seen"],
    );
    wait_until(
        || {
            a.team_file()
                .lines()
                .any(|l| l.contains("\"topic\":\"ack\"") && l.contains(&id))
        },
        "the ack on A",
        || t.logs(),
    );
    let ack: Value = a
        .team_file()
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .find(|v| v["topic"] == "ack")
        .unwrap();
    assert_eq!(ack["ref_id"], id.as_str());
    assert_eq!(ack["party"], "party-b");
    assert_eq!(ack["owner"], "teammate-b");
    assert_eq!(ack["provider"], "claude-code");
    assert_eq!(ack["agent"], "anthropic-claude");
}

/// Scenario 2: an ask routed to the owning human of the target arrives on
/// that person's surface (their `asks list`), not the sender's and not a
/// third teammate's; the third teammate may not answer
/// it; the person's answer comes back to the asking session's next prompt.
#[test]
fn scenario_2_an_ask_routed_to_the_owning_human_of_the_target_arrives_on_that_persons_surface_not_the_senders()
 {
    let t = team();
    let (a, b, c) = (&t.a, &t.b, &t.c);
    let out = a.ok(
        "a-codex",
        &[SHARED],
        &[
            "asks",
            "raise",
            "Ship the link change?",
            "--route",
            "person:teammate-b",
            "-o",
            "*yes",
            "-o",
            "no",
            "--json",
        ],
    );
    let id = serde_json::from_str::<Value>(&out).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    t.wait_all(&id, &[b, c]);
    assert!(
        b.ok("", &[], &["asks", "list"])
            .contains("Ship the link change?")
    );
    assert!(
        !a.ok("", &[], &["asks", "list"])
            .contains("Ship the link change?")
    );
    assert!(
        !c.ok("", &[], &["asks", "list"])
            .contains("Ship the link change?")
    );
    let o = c.run("c-pi", &[SHARED], &["asks", "answer", &id, "no"], None);
    assert_eq!(o.status.code(), Some(1));

    b.ok("", &[SHARED], &["asks", "answer", &id, "1"]);
    // The answer reaches A's machine and is delivered on the asking
    // session's next prompt, exactly once.
    wait_until(|| a.holds("ask-resolved"), "the answer on A", || t.logs());
    let hook = |session: &str| {
        let input = json!({"session_id": session, "hook_event_name": "UserPromptSubmit",
                           "cwd": a.repo.display().to_string(), "prompt": "next"})
        .to_string();
        let o = a.run(
            session,
            &[],
            &["hook", "--harness", "codex", "prompt.submit"],
            Some(&input),
        );
        String::from_utf8_lossy(&o.stdout).into_owned()
    };
    let first = hook("a-codex");
    assert!(
        first.contains("answered") && first.contains("yes") && first.contains("via teammate-b"),
        "{first}"
    );
    assert!(!hook("a-codex").contains("answered"), "delivered twice");
}

/// Scenario 3: claims and conflict warnings across parties: a track claimed by A is
/// refused to B by name, and a claim overlapping A's paths warns on C.
#[test]
fn scenario_3_claims_and_conflict_warnings_across_parties() {
    let t = team();
    let (a, b, c) = (&t.a, &t.b, &t.c);
    let o = a.run(
        "a-codex",
        &[SHARED],
        &["track", "pickup", "link-rework", "--scope", "crates/abusd"],
        None,
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    t.wait_all("track:link-rework", &[b, c]);
    let o = b.run(
        "b-claude",
        &[SHARED],
        &["track", "pickup", "link-rework"],
        None,
    );
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        !o.status.success() && err.contains("claimed by admin-a@party-a"),
        "{err}"
    );
    let o = c.run(
        "c-pi",
        &[SHARED],
        &[
            "track",
            "pickup",
            "tls-tests",
            "--scope",
            "crates/abusd/tests",
        ],
        None,
    );
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(o.status.success(), "{err}");
    assert!(
        err.contains("warning: track:link-rework held by admin-a@party-a"),
        "{err}"
    );
}

/// Scenario 4: a removed teammate's events are refused on every daemon,
/// without a restart; the remaining two keep working.
#[test]
fn scenario_4_a_removed_teammates_events_are_refused_on_every_daemon_without_a_restart() {
    let t = team();
    let (a, b, c) = (&t.a, &t.b, &t.c);
    let before = post(c, "c-pi", "c before removal", "");
    t.wait_all(&before, &[a, b]);

    t.set_directories(&[0, 1], &[0, 1]);
    for p in [a, b] {
        wait_until(
            || p.log().contains("removed party-c"),
            "the removal",
            || t.logs(),
        );
    }
    let late = post(c, "c-pi", "c after removal", "");
    let after = post(b, "b-claude", "b after removal", "");
    t.wait_all(&after, &[a]);
    std::thread::sleep(Duration::from_secs(3));
    for p in [a, b] {
        assert!(
            !p.holds(&late),
            "{} accepted a removed party's event",
            p.party
        );
        assert_eq!(
            p.log().matches("abusd: ready").count(),
            1,
            "{} restarted",
            p.party
        );
    }
    assert!(a.holds(&before), "what arrived before the removal stays");
}

/// Scenario 5: delivery holds across a partition and catches up after it.
/// Every link to and from B is cut (B's daemon keeps running); both sides
/// keep accepting their own sessions' posts during the cut; once the links
/// are back every machine holds every event exactly once, in each sender's
/// order.
#[test]
fn scenario_5_delivery_holds_across_a_partition_and_catches_up_after_it() {
    let t = team();
    let (a, b, c) = (&t.a, &t.b, &t.c);
    let warm = post(a, "a-codex", "before the partition", "");
    t.wait_all(&warm, &[b, c]);

    t.partition(1);
    let from_a: Vec<String> = (0..3)
        .map(|i| post(a, "a-codex", &format!("a during the partition {i}"), ""))
        .collect();
    let from_b: Vec<String> = (0..3)
        .map(|i| post(b, "b-claude", &format!("b during the partition {i}"), ""))
        .collect();
    let from_c = post(c, "c-pi", "c during the partition", "");
    // A and C still talk; B's posts stay on B.
    t.wait_all(&from_a[2], &[c]);
    t.wait_all(&from_c, &[a]);
    std::thread::sleep(Duration::from_secs(2));
    assert!(
        !b.holds(&from_a[0]) && !a.holds(&from_b[0]) && !c.holds(&from_b[0]),
        "the cut leaked"
    );

    t.heal(1);
    let everything: Vec<&String> = from_a
        .iter()
        .chain(&from_b)
        .chain([&from_c, &warm])
        .collect();
    for id in &everything {
        t.wait_all(id, &[a, b, c]);
    }
    std::thread::sleep(Duration::from_secs(1));
    for p in t.all() {
        let held = ids(&p.team_file());
        for id in &everything {
            assert_eq!(
                held.iter().filter(|h| h == id).count(),
                1,
                "{} holds {id} not once",
                p.party
            );
        }
        for sender in [&from_a, &from_b] {
            let pos: Vec<usize> = sender
                .iter()
                .map(|id| held.iter().position(|h| h == id).unwrap())
                .collect();
            assert!(
                pos.windows(2).all(|w| w[0] < w[1]),
                "{} has a sender's events out of order: {pos:?}",
                p.party
            );
        }
    }
    let shown = b.deliver("b-claude", "SessionStart");
    assert!(shown.contains("a during the partition 2"), "{shown}");
}

/// Scenario 6: observability shows every hop with its party and owner: a
/// message's post, each daemon's relay, the delivery into the session and
/// the acknowledgement are spans in one trace, each with `foremain.party`
/// and `foremain.owner`, on all three parties' machines; an event from a
/// party one daemon has removed shows as that daemon's refused relay; no
/// message text is exported.
#[test]
fn scenario_6_observability_shows_every_hop_with_its_party_and_owner() {
    let t = team();
    let (a, b, c) = (&t.a, &t.b, &t.c);
    b.deliver("b-claude", "SessionStart");
    // Each person's first flush sets its cursors.
    for p in t.all() {
        p.ok("", &[], &["otel", "flush"]);
    }
    let id = post(a, "a-codex", "hello from party-a codex", "party:party-b");
    t.wait_all(&id, &[b, c]);
    b.deliver("b-claude", "UserPromptSubmit");
    b.ok("b-claude", &[SHARED], &["bus", "ack", &id, "--ns", NS]);
    wait_until(|| a.holds("\"topic\":\"ack\""), "the ack on A", || t.logs());

    // A removal A has applied and B has not yet: C's next event reaches B,
    // which still trusts C, and B relays it to A, which refuses it.
    t.set_directories(&[0], &[0, 1]);
    wait_until(
        || a.log().contains("removed party-c"),
        "the removal on A",
        || t.logs(),
    );
    let late = post(c, "c-pi", "after the removal", "");
    t.wait_all(&late, &[b]);
    wait_until(
        || {
            fs::read_to_string(a.root.join("state/foremain/otel/bus-hops.jsonl"))
                .unwrap_or_default()
                .lines()
                .any(|l| l.contains(&late) && l.contains("\"outcome\":\"refused\""))
        },
        "A to record the refusal",
        || t.logs(),
    );
    std::thread::sleep(Duration::from_millis(500));
    for p in t.all() {
        p.ok("", &[], &["otel", "flush"]);
    }
    let hops = t.hops();
    // The message's trace: its post's, which every other hop of it (the
    // ack and the ack's relays included) joins.
    let trace = hops
        .iter()
        .find(|h| h.3 == id && h.0 == "post")
        .map(|h| h.5.clone())
        .expect("no post span");
    let of_msg: Vec<_> = hops.iter().filter(|h| h.5 == trace).collect();
    for want in [
        ("post", "party-a", "admin-a"),
        ("relay", "party-b", "teammate-b"),
        ("relay", "party-c", "teammate-c"),
        ("deliver", "party-b", "teammate-b"),
        ("ack", "party-b", "teammate-b"),
        ("relay", "party-a", "admin-a"),
    ] {
        assert!(
            of_msg
                .iter()
                .any(|h| (h.0.as_str(), h.1.as_str(), h.2.as_str()) == want && !h.4),
            "no {want:?} hop in {of_msg:?}"
        );
    }
    let late_hop = |party: &str, owner: &str, refused: bool| {
        hops.iter().any(|h| {
            h.3 == late && h.0 == "relay" && h.4 == refused && h.1 == party && h.2 == owner
        })
    };
    assert!(
        late_hop("party-a", "admin-a", true),
        "no refused relay by party-a: {hops:?}"
    );
    assert!(
        late_hop("party-b", "teammate-b", false),
        "no accepted relay by party-b: {hops:?}"
    );
    let all = serde_json::to_string(&*t.otel.bodies.lock().unwrap()).unwrap();
    assert!(
        !all.contains("hello from party-a codex") && !all.contains("after the removal"),
        "message text exported"
    );
}

/// What `fm` sets for a person working by hand, with no harness (design
/// 32.1): provider `human` and the stable session `human-<owner>`.
const BY_HAND_D: [(&str, &str); 3] = [
    ("FOREMAIN_HARNESS", "human"),
    ("FOREMAIN_SESSION_ID", "human-teammate-d"),
    SHARED,
];

/// The team-space event with `id` in `p`'s file.
fn event(p: &Person, id: &str) -> Value {
    p.team_file()
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .find(|v| v["id"] == id)
        .unwrap_or_else(|| panic!("{id} not on {}", p.party))
}

/// Scenario 7: a person with no AI at all (party D, by hand, no harness)
/// posts a message an agent session of another party is given, takes an
/// issue an agent of a third party is then refused by name, and answers an
/// ask an agent routed to them, which comes back to the asking session.
#[test]
fn scenario_7_a_person_with_no_ai_posts_takes_an_issue_and_answers_an_ask_read_by_agent_parties() {
    let t = team_with(|otel| Person::new("teammate-d", "party-d", "", "", otel));
    let (a, b, d) = (&t.a, &t.b, &t.c);

    // The team's repository: one remote every person's clone pushes to, so
    // issue claims (the `foremain/claims` branch) are shared; issue claim
    // events go on the team space.
    let origin = tempfile::tempdir().unwrap();
    let o = Command::new("git")
        .args(["init", "-q", "--bare"])
        .arg(origin.path())
        .output()
        .unwrap();
    assert!(o.status.success());
    for p in t.all() {
        p.git(&["remote", "add", "origin", origin.path().to_str().unwrap()]);
        p.git(&["config", "user.name", p.handle]);
        p.git(&["config", "user.email", &format!("{}@example.com", p.handle)]);
        fs::write(
            p.repo.join(".foremain.yaml"),
            format!("schema_version: 2\nbus: {BUS}\npolicies:\n  issue_bus_ns: {NS}\n"),
        )
        .unwrap();
    }
    a.git(&["push", "-q", "origin", "HEAD:main"]);

    // 1. A message posted by hand reaches B's Claude Code session, with
    // the person, not an agent, as its writer.
    b.deliver("b-claude", "SessionStart");
    let id = d
        .ok(
            "",
            &BY_HAND_D,
            &[
                "bus",
                "post",
                "info",
                "release notes are up, by hand",
                "--ns",
                NS,
                "--to",
                "party:party-b",
            ],
        )
        .trim()
        .to_owned();
    t.wait_all(&id, &[a, b]);
    let shown = b.deliver("b-claude", "UserPromptSubmit");
    assert!(
        shown.contains("release notes are up, by hand"),
        "delivered: {shown:?}"
    );
    let ev = event(b, &id);
    assert_eq!(ev["provider"], "human");
    assert_eq!(ev["session_id"], "human-teammate-d");
    assert_eq!(ev["owner"], "teammate-d");
    assert_eq!(ev["party"], "party-d");

    // 2. The person takes an issue; A's Codex session is refused it by name.
    d.ok("", &BY_HAND_D, &["issue", "take", "7", "--no-track"]);
    t.wait_all("issue:7", &[a, b]);
    let claim: Value = a
        .team_file()
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .find(|v| v["topic"] == "claim" && v["msg"].as_str().is_some_and(|m| m.contains("issue:7")))
        .unwrap();
    assert_eq!(claim["provider"], "human");
    assert_eq!(claim["owner"], "teammate-d");
    let o = a.run(
        "a-codex",
        &[SHARED],
        &["issue", "take", "7", "--no-track"],
        None,
    );
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(!o.status.success(), "A took D's issue: {err}");
    assert!(err.contains("teammate-d"), "{err}");

    // 3. A's session routes an ask to the person; it is on their queue, the
    // answer they give by hand comes back to A's next prompt, once.
    let out = a.ok(
        "a-codex",
        &[SHARED],
        &[
            "asks",
            "raise",
            "Publish the release notes?",
            "--route",
            "person:teammate-d",
            "-o",
            "*yes",
            "-o",
            "no",
            "--json",
        ],
    );
    let ask = serde_json::from_str::<Value>(&out).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    t.wait_all(&ask, &[b, d]);
    assert!(
        d.ok("", &BY_HAND_D, &["asks", "list"])
            .contains("Publish the release notes?")
    );
    d.ok("", &BY_HAND_D, &["asks", "answer", &ask, "1"]);
    wait_until(|| a.holds("ask-resolved"), "the answer on A", || t.logs());
    let input = json!({"session_id": "a-codex", "hook_event_name": "UserPromptSubmit",
                       "cwd": a.repo.display().to_string(), "prompt": "next"})
    .to_string();
    let o = a.run(
        "a-codex",
        &[],
        &["hook", "--harness", "codex", "prompt.submit"],
        Some(&input),
    );
    let first = String::from_utf8_lossy(&o.stdout);
    assert!(
        first.contains("answered") && first.contains("yes") && first.contains("via teammate-d"),
        "{first}"
    );
}
