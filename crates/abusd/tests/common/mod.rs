//! Helpers shared by the daemon integration tests: abusd processes on one
//! computer, each with its own HOME and state directories.
#![allow(dead_code)]

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

pub const BUS: &str = "b";
/// How long a test waits for something to happen. Every wait returns as
/// soon as its condition holds, so this is only the deadline for a failure;
/// it is generous because the CI pool's machines run several jobs at once.
pub const WAIT: Duration = Duration::from_secs(90);

/// A port for a test daemon to listen on. Not from the kernel's ephemeral
/// range (asking for port 0 gives one): on a busy CI host other processes'
/// outgoing connections take ephemeral ports all the time, so a port free
/// when probed was often taken by the time the daemon bound it ("Address
/// already in use"). Ports come from 20000-29999 instead, walked from a
/// per-process start so parallel test processes differ, and each is checked
/// free before use.
pub fn free_port() -> u16 {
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
    panic!("no free port in 20000-29999");
}

pub fn tmpdir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "abusd-test-{}-{tag}-{}",
        std::process::id(),
        free_port()
    ));
    fs::create_dir_all(&d).unwrap();
    d
}

pub struct Node {
    pub home: PathBuf,
    /// Version 1 file layout: the internal file is ~/.claude/state/session-bus-<bus>.jsonl.
    pub legacy: bool,
    child: Option<Child>,
    log: PathBuf,
    /// Extra environment for the daemon, such as `FOREMAIN_SSH`.
    pub env: Vec<(String, String)>,
    /// The abusd binary this node runs.
    bin: PathBuf,
}

impl Node {
    /// A node with the default layout (version 1 layout off).
    pub fn new(tag: &str, party: &str, machine: &str) -> Node {
        Node::make(
            tag,
            party,
            machine,
            false,
            env!("CARGO_BIN_EXE_abusd").into(),
        )
    }

    /// A node with `legacy: true` in config.yaml.
    pub fn new_legacy(tag: &str, party: &str, machine: &str) -> Node {
        Node::make(
            tag,
            party,
            machine,
            true,
            env!("CARGO_BIN_EXE_abusd").into(),
        )
    }

    /// A node running another abusd binary (the agent-bus daemon), in the
    /// version 1 file layout that binary uses.
    pub fn with_binary(tag: &str, party: &str, machine: &str, bin: PathBuf) -> Node {
        Node::make(tag, party, machine, true, bin)
    }

    fn make(tag: &str, party: &str, machine: &str, legacy: bool, bin: PathBuf) -> Node {
        let home = tmpdir(tag);
        let cfg = home.join("config").join("agent-bus");
        fs::create_dir_all(&cfg).unwrap();
        let mut text = format!("party: {party}\nmachine: {machine}\n");
        if legacy {
            text.push_str("legacy: true\n");
        }
        fs::write(cfg.join("config.yaml"), text).unwrap();
        let n = Node {
            log: home.join("abusd.log"),
            home,
            legacy,
            child: None,
            env: vec![],
            bin,
        };
        let out = n.cmd().arg("keygen").output().unwrap();
        assert!(
            out.status.success(),
            "keygen: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        n
    }

    pub fn cmd(&self) -> Command {
        let mut c = Command::new(&self.bin);
        c.env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("HOME", &self.home)
            .env("XDG_STATE_HOME", self.home.join("state"))
            .env("XDG_CONFIG_HOME", self.home.join("config"))
            .envs(self.env.iter().map(|(k, v)| (k, v)));
        c
    }

    /// The daemon's signed envelopes of a namespace, one JSON object per line.
    pub fn envelopes(&self, ns: &str) -> Vec<serde_json::Value> {
        let p = self
            .home
            .join("state/agent-bus/sync")
            .join(BUS)
            .join(format!("{ns}.env.jsonl"));
        fs::read_to_string(p)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect()
    }

    /// The health file of an internal bus, parsed.
    pub fn health(&self, bus: &str) -> Option<serde_json::Value> {
        let p = self
            .home
            .join("state/agent-bus/health")
            .join(format!("{bus}.json"));
        serde_json::from_slice(&fs::read(p).ok()?).ok()
    }

    pub fn trust_entry(&self) -> serde_json::Value {
        let out = self.cmd().arg("keygen").output().unwrap();
        serde_json::from_slice(&out.stdout).unwrap()
    }

    pub fn set_trust(&self, nodes: &[&Node]) {
        let mut keys = serde_json::Map::new();
        for n in nodes {
            for (k, v) in n.trust_entry().as_object().unwrap() {
                keys.insert(k.clone(), v.clone());
            }
        }
        let p = self
            .home
            .join("config")
            .join("agent-bus")
            .join("trust.json");
        write_private(
            &p,
            &serde_json::to_string(&serde_json::json!({ "keys": keys })).unwrap(),
        );
    }

    pub fn set_config(&self, cfg: &serde_json::Value) {
        let p = self
            .home
            .join("config")
            .join("agent-bus")
            .join("abusd.json");
        write_private(&p, &serde_json::to_string_pretty(cfg).unwrap());
    }

    pub fn start(&mut self) {
        let start = Instant::now();
        let mut attempts = 0;
        // A restarted daemon appends to the same log: wait for one more
        // ready line than it holds now.
        let readies = occurrences(&self.log_text(), "abusd: ready");
        loop {
            attempts += 1;
            let log = OpenOptions::new()
                .create(true)
                .append(true)
                .open(&self.log)
                .unwrap();
            let child = self
                .cmd()
                .arg("run")
                .stdout(Stdio::null())
                .stderr(log)
                .spawn()
                .unwrap();
            self.child = Some(child);
            // Ready, or exited: a port the previous daemon (or another job on
            // a busy host) still holds is retried for a while; any other exit
            // fails at once instead of waiting out the deadline.
            loop {
                if occurrences(&self.log_text(), "abusd: ready") > readies {
                    return;
                }
                if let Some(status) = self.exited() {
                    let text = self.log_text();
                    if text.contains("Address already in use") && start.elapsed() < WAIT {
                        std::thread::sleep(Duration::from_millis(500));
                        break;
                    }
                    panic!("abusd exited before ready ({status}, attempt {attempts}):\n{text}");
                }
                assert!(
                    start.elapsed() < WAIT,
                    "timed out waiting for daemon ready\n{}{}",
                    self.log_text(),
                    port_holders(&self.log_text())
                );
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }

    /// Whether the daemon process has exited, and with what status.
    pub fn exited(&mut self) -> Option<std::process::ExitStatus> {
        self.child
            .as_mut()
            .and_then(|c| c.try_wait().ok().flatten())
    }

    pub fn stop(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }

    /// Sends SIGTERM, what launchd and systemd send to stop a service, and
    /// waits up to `within` for the daemon to exit. Its exit status, or
    /// `None` when it was still running at the deadline (it is then killed).
    pub fn terminate(&mut self, within: Duration) -> Option<std::process::ExitStatus> {
        let mut c = self.child.take()?;
        let sent = Command::new("kill")
            .args(["-TERM", &c.id().to_string()])
            .status()
            .is_ok_and(|s| s.success());
        assert!(sent, "kill -TERM {} failed", c.id());
        let start = Instant::now();
        while start.elapsed() < within {
            if let Ok(Some(status)) = c.try_wait() {
                return Some(status);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = c.kill();
        let _ = c.wait();
        None
    }

    pub fn log_text(&self) -> String {
        fs::read_to_string(&self.log).unwrap_or_default()
    }

    pub fn file(&self, ns: &str) -> PathBuf {
        match ns.strip_prefix("shared/") {
            None if !self.legacy => self
                .home
                .join("state")
                .join("agent-bus")
                .join("buses")
                .join(BUS)
                .join("internal.jsonl"),
            None => self
                .home
                .join(".claude")
                .join("state")
                .join(format!("session-bus-{BUS}.jsonl")),
            Some(space) => self
                .home
                .join("state")
                .join("agent-bus")
                .join("buses")
                .join(BUS)
                .join("shared")
                .join(format!("{space}.jsonl")),
        }
    }

    pub fn append(&self, ns: &str, line: &str) {
        let p = self.file(ns);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        let mut f = OpenOptions::new()
            .create(true)
            .append(true)
            .open(p)
            .unwrap();
        f.write_all(format!("{line}\n").as_bytes()).unwrap();
    }

    pub fn content(&self, ns: &str) -> String {
        fs::read_to_string(self.file(ns)).unwrap_or_default()
    }

    pub fn wait_for(&self, ns: &str, line: &str, other: &Node) {
        wait_until(
            || self.content(ns).lines().any(|l| l == line),
            &format!("line on {}", self.home.display()),
            || {
                format!(
                    "--- this log\n{}\n--- other log\n{}",
                    self.log_text(),
                    other.log_text()
                )
            },
        );
    }
}

impl Drop for Node {
    fn drop(&mut self) {
        self.stop();
        let _ = fs::remove_dir_all(&self.home);
    }
}

pub fn wait_until(mut ok: impl FnMut() -> bool, what: &str, diag: impl Fn() -> String) {
    let start = Instant::now();
    while start.elapsed() < WAIT {
        if ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("timed out waiting for {what}\n{}", diag());
}

pub fn v2(id: &str, ts: &str, ns: &str, party: &str, topic: &str, msg: &str) -> String {
    format!(
        r#"{{"v":2,"id":"{id}","ts":"{ts}","level":"info","topic":"{topic}","msg":"{msg}","ns":"{ns}","bus":"{BUS}","owner":"o","party":"{party}","session_id":"s"}}"#
    )
}

pub fn count(text: &str, line: &str) -> usize {
    text.lines().filter(|l| *l == line).count()
}

/// RFC 3339 UTC, whole seconds, for seconds since the epoch.
pub fn ts_at(secs: i64) -> String {
    foremain_core::bus::time::format_ts(secs)
}

// ---------- TLS ----------

impl Node {
    /// Runs an abusd subcommand in this node's HOME and asserts success.
    pub fn run_ok(&self, args: &[&str]) -> String {
        let out = self
            .cmd()
            .args(args)
            .current_dir(&self.home)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "abusd {args:?} failed: {}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    pub fn tls(&self, f: &str) -> PathBuf {
        self.home
            .join("config")
            .join("agent-bus")
            .join("tls")
            .join(f)
    }

    /// Makes this node hold its party's certificate authority.
    pub fn make_ca(&self) {
        self.run_ok(&["tls", "ca"]);
    }

    /// Issues `node` a certificate from this node's authority, the way an
    /// operator does: request on the node, sign here, install on the node.
    pub fn issue(&self, node: &Node) {
        node.run_ok(&["tls", "request"]);
        let csr = node.tls("machine.csr");
        let out = self.home.join(format!("signed-{}.crt", free_port()));
        self.run_ok(&[
            "tls",
            "sign",
            csr.to_str().unwrap(),
            "--out",
            out.to_str().unwrap(),
        ]);
        if node.home == self.home {
            node.run_ok(&["tls", "install", out.to_str().unwrap()]);
        } else {
            node.run_ok(&[
                "tls",
                "install",
                out.to_str().unwrap(),
                "--ca",
                self.tls("ca.crt").to_str().unwrap(),
            ]);
        }
    }

    /// Generated Zenoh keys per session, from `abusd check --zenoh`.
    pub fn zenoh_plan(&self) -> serde_json::Value {
        serde_json::from_str(&self.run_ok(&["check", "--zenoh"])).unwrap()
    }
}

/// A plain Zenoh peer (not a daemon) for probing what a session lets through.
pub struct RawPeer {
    pub session: zenoh::Session,
}

pub fn peer_config(
    connect: &[String],
    listen: &[String],
    tls: Option<(&Node, &std::path::Path)>,
) -> zenoh::Config {
    let mut c = zenoh::Config::default();
    let set = |c: &mut zenoh::Config, k: &str, v: serde_json::Value| {
        c.insert_json5(k, &v.to_string()).unwrap();
    };
    set(&mut c, "mode", "peer".into());
    set(&mut c, "scouting/multicast/enabled", false.into());
    set(&mut c, "scouting/gossip/enabled", false.into());
    set(&mut c, "connect/endpoints", serde_json::json!(connect));
    set(&mut c, "listen/endpoints", serde_json::json!(listen));
    set(&mut c, "connect/timeout_ms", (-1).into());
    set(&mut c, "connect/exit_on_failure", false.into());
    if let Some((id, root)) = tls {
        let key = id.tls("machine.key").display().to_string();
        let cert = id.tls("machine.crt").display().to_string();
        set(
            &mut c,
            "transport/link/tls/root_ca_certificate",
            root.display().to_string().into(),
        );
        set(
            &mut c,
            "transport/link/tls/connect_private_key",
            key.clone().into(),
        );
        set(
            &mut c,
            "transport/link/tls/connect_certificate",
            cert.clone().into(),
        );
        set(&mut c, "transport/link/tls/listen_private_key", key.into());
        set(&mut c, "transport/link/tls/listen_certificate", cert.into());
        set(&mut c, "transport/link/tls/enable_mtls", true.into());
        set(
            &mut c,
            "transport/link/tls/verify_name_on_connect",
            false.into(),
        );
    }
    c
}

pub type Samples = std::sync::Arc<std::sync::Mutex<Vec<(String, Vec<u8>)>>>;

/// What a raw peer's subscribers collected: (key, payload) per sample.
#[derive(Default, Clone)]
pub struct Seen {
    pub samples: Samples,
}

impl Seen {
    pub fn keys_under(&self, prefix: &str) -> usize {
        self.samples
            .lock()
            .unwrap()
            .iter()
            .filter(|(k, _)| k.starts_with(prefix))
            .count()
    }
}

impl RawPeer {
    pub fn open(rt: &tokio::runtime::Runtime, c: zenoh::Config) -> RawPeer {
        RawPeer {
            session: rt.block_on(async { zenoh::open(c).await.unwrap() }),
        }
    }

    pub fn put(&self, rt: &tokio::runtime::Runtime, key: &str, payload: &[u8]) {
        rt.block_on(async { self.session.put(key, payload.to_vec()).await.unwrap() });
    }

    /// Subscribes and records every sample into `seen`. Keep the returned
    /// subscriber alive.
    pub fn subscribe(
        &self,
        rt: &tokio::runtime::Runtime,
        keyexpr: &str,
        seen: &Seen,
    ) -> zenoh::pubsub::Subscriber<()> {
        let s = seen.samples.clone();
        rt.block_on(async {
            self.session
                .declare_subscriber(keyexpr.to_string())
                // Only samples from other Zenoh instances; this peer's own
                // puts would otherwise reach its own subscriber.
                .allowed_origin(zenoh::sample::Locality::Remote)
                .callback(move |sample| {
                    s.lock().unwrap().push((
                        sample.key_expr().as_str().to_string(),
                        sample.payload().to_bytes().to_vec(),
                    ));
                })
                .await
                .unwrap()
        })
    }

    /// Number of successful replies to a get.
    pub fn query(&self, rt: &tokio::runtime::Runtime, selector: &str) -> usize {
        rt.block_on(async {
            let r = self
                .session
                .get(selector.to_string())
                .target(zenoh::query::QueryTarget::All)
                .consolidation(zenoh::query::ConsolidationMode::None)
                .allowed_destination(zenoh::sample::Locality::Remote)
                .timeout(Duration::from_secs(2))
                .await
                .unwrap();
            let mut n = 0;
            while let Ok(rep) = r.recv_async().await {
                if rep.result().is_ok() {
                    n += 1;
                }
            }
            n
        })
    }

    /// Whether this peer has a transport to another Zenoh instance.
    pub fn connected(&self, rt: &tokio::runtime::Runtime) -> bool {
        rt.block_on(async { self.session.info().peers_zid().await.count() > 0 })
    }
}

/// For a daemon that could not bind its port: which sockets hold that port
/// and the kernel's ephemeral port range, so a failure says whether another
/// test's daemon or some process's outgoing connection took it. Linux only;
/// empty elsewhere or when the log names no port.
pub fn port_holders(log: &str) -> String {
    let Some(port) = log
        .split("Address already in use")
        .next()
        .and_then(|head| head.rsplit(':').nth(1))
        .and_then(|p| {
            p.trim_end_matches(|c: char| !c.is_ascii_digit())
                .parse::<u16>()
                .ok()
        })
    else {
        return String::new();
    };
    let range = fs::read_to_string("/proc/sys/net/ipv4/ip_local_port_range").unwrap_or_default();
    let ss = Command::new("ss")
        .args(["-tanp", &format!("( sport = :{port} or dport = :{port} )")])
        .output()
        .map_or_default(|o| String::from_utf8_lossy(&o.stdout).into_owned());
    format!("\n--- port {port}: ephemeral range {range}--- sockets on it\n{ss}")
}

/// Counts occurrences of a substring in a daemon log.
pub fn occurrences(text: &str, needle: &str) -> usize {
    text.matches(needle).count()
}

/// Write a file abusd refuses unless only its owner can write it: 0600,
/// whatever the umask of the computer running the tests.
pub fn write_private(p: &std::path::Path, text: &str) {
    fs::write(p, text).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(p, fs::Permissions::from_mode(0o600)).unwrap();
    }
}
