//! `cargo xtask team-e2e containers`: the end-to-end team scenarios with
//! each person's machine in its own container on one docker network, so the
//! links cross real network interfaces and a partition is a real
//! disconnect (`docker network disconnect`). The same scenarios run in
//! process in `crates/foremain/tests/team_e2e.rs`; see `docs/team-e2e.md`.
//!
//! Every command runs inside a container through `docker exec`, with that
//! person's HOME, XDG directories and identity; nothing touches the host's
//! own bus, daemons or configuration.

use std::fmt::Write as _;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

const BUS: &str = "b";
const NS: &str = "shared/team-acme";
const TEAM_PORT: u16 = 7448;
const WAIT: Duration = Duration::from_secs(120);

/// Where a person's machine is, as seen from the machine running the task.
#[derive(Clone, Debug)]
pub enum Place {
    /// A container on this machine's docker.
    Docker(String),
    /// This machine.
    Local,
    /// A machine reached with `ssh <host>`.
    Ssh(String),
    /// A container on a machine reached with `ssh <host>`.
    SshDocker(String, String),
}

/// One person's machine: where it is, the test root on it (their HOME for
/// a container, else the directory that holds their XDG directories), the
/// directory with `foremain` and `abusd`, and their identity, harness and
/// model provider.
pub struct Person {
    pub place: Place,
    /// The machine's name (certificate `<party>.<machine>`).
    pub machine: String,
    pub root: String,
    pub bin: String,
    /// Extra `PATH` entries after `bin` (where the harnesses are).
    pub path: String,
    /// Where the team link listens, and how teammates reach it.
    pub listen: String,
    pub endpoint: String,
    pub party: &'static str,
    pub handle: &'static str,
    pub harness: &'static str,
    pub model: &'static str,
    /// More environment for every command (an OTLP endpoint).
    pub extra: Vec<(String, String)>,
}

/// `s` quoted for a POSIX shell.
fn shq(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

impl Person {
    fn home(&self) -> String {
        self.root.clone()
    }

    fn repo(&self) -> String {
        format!("{}/repo", self.root)
    }

    fn name(&self) -> String {
        format!("{} on {}", self.handle, self.machine)
    }

    fn env(&self, session: &str) -> Vec<(String, String)> {
        let h = self.home();
        let mut v = vec![
            ("XDG_STATE_HOME".to_owned(), format!("{h}/state")),
            ("XDG_CONFIG_HOME".into(), format!("{h}/config")),
            ("FOREMAIN_OWNER".into(), self.handle.into()),
            ("FOREMAIN_OWNER".into(), self.handle.into()),
            ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
            ("PATH".into(), format!("{}:{}", self.bin, self.path)),
            ("FOREMAIN_BUS_SHARED".into(), "1".into()),
        ];
        // In a container the root is the whole HOME; on a person's own
        // machine HOME stays theirs, so the harnesses keep their logins.
        if matches!(self.place, Place::Docker(_) | Place::SshDocker(..)) {
            v.push(("HOME".into(), h.clone()));
            v.push(("GIT_CONFIG_GLOBAL".into(), "/dev/null".into()));
        }
        if !session.is_empty() {
            v.push(("FOREMAIN_SESSION_ID".into(), session.into()));
            v.push(("FOREMAIN_HARNESS".into(), self.harness.into()));
            v.push(("FOREMAIN_AGENT_NAME".into(), self.model.into()));
        }
        v.extend(self.extra.iter().cloned());
        v
    }

    /// The command that runs `argv` in `cwd` on this person's machine.
    fn command(&self, session: &str, cwd: &str, argv: &[&str], detach: bool) -> Command {
        let env = self.env(session);
        let docker_args = |container: &str| -> Vec<String> {
            let mut v: Vec<String> = vec![
                "exec".into(),
                if detach { "-d" } else { "-i" }.into(),
                "-w".into(),
                cwd.into(),
            ];
            for (k, val) in &env {
                v.push("-e".into());
                v.push(format!("{k}={val}"));
            }
            v.push(container.into());
            v.extend(argv.iter().map(|a| (*a).to_owned()));
            v
        };
        let shell_line = || {
            let mut line = format!("cd {} && env", shq(cwd));
            for (k, val) in &env {
                let _ = write!(line, " {k}={}", shq(val));
            }
            for a in argv {
                let _ = write!(line, " {}", shq(a));
            }
            line
        };
        match &self.place {
            Place::Docker(c) => {
                let mut cmd = Command::new("docker");
                cmd.args(docker_args(c));
                cmd
            }
            Place::Local => {
                let mut cmd = Command::new("sh");
                cmd.args(["-c", &shell_line()]);
                cmd
            }
            Place::Ssh(host) => {
                let mut cmd = Command::new("ssh");
                cmd.args([host.as_str(), "--", &shell_line()]);
                cmd
            }
            Place::SshDocker(host, c) => {
                let line = std::iter::once("docker".to_owned())
                    .chain(docker_args(c))
                    .map(|a| shq(&a))
                    .collect::<Vec<_>>()
                    .join(" ");
                let mut cmd = Command::new("ssh");
                cmd.args([host.as_str(), "--", &line]);
                cmd
            }
        }
    }

    fn exec(
        &self,
        session: &str,
        cwd: &str,
        argv: &[&str],
        stdin: Option<&str>,
    ) -> Result<Output, String> {
        let mut c = self.command(session, cwd, argv, false);
        c.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = c.spawn().map_err(|e| format!("{}: {e}", self.name()))?;
        if let Some(t) = stdin {
            use std::io::Write as _;
            child
                .stdin
                .take()
                .ok_or("no stdin")?
                .write_all(t.as_bytes())
                .map_err(|e| e.to_string())?;
        }
        drop(child.stdin.take());
        child.wait_with_output().map_err(|e| e.to_string())
    }

    /// Run in the repository and require success; returns standard output.
    fn ok(&self, session: &str, argv: &[&str]) -> Result<String, String> {
        self.ok_in(&self.repo(), session, argv, None)
    }

    fn ok_in(
        &self,
        cwd: &str,
        session: &str,
        argv: &[&str],
        stdin: Option<&str>,
    ) -> Result<String, String> {
        let o = self.exec(session, cwd, argv, stdin)?;
        if !o.status.success() {
            return Err(format!(
                "{}: {argv:?} failed: {}{}",
                self.name(),
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            ));
        }
        Ok(String::from_utf8_lossy(&o.stdout).into_owned())
    }

    fn write(&self, path: &str, text: &str) -> Result<(), String> {
        self.ok_in(
            "/",
            "",
            &["sh", "-c", &format!("mkdir -p \"$(dirname {path})\" && cat > {path}.tmp && chmod 600 {path}.tmp && mv {path}.tmp {path}")],
            Some(text),
        )
        .map(|_| ())
    }

    fn read(&self, path: &str) -> String {
        self.exec("", "/", &["cat", path], None)
            .map_or_default(|o| String::from_utf8_lossy(&o.stdout).into_owned())
    }

    fn log(&self) -> String {
        self.read(&format!("{}/abusd.log", self.home()))
    }

    fn team_file(&self) -> String {
        self.read(&format!(
            "{}/state/agent-bus/buses/{BUS}/shared/team-acme.jsonl",
            self.home()
        ))
    }

    fn directory_path(&self) -> String {
        format!(
            "{}/config/foremain/converged/team/directory.json",
            self.home()
        )
    }

    /// The person's machine, from nothing: repository, party, keys, their
    /// own authority and certificate, and `abusd.json` with the team.
    fn setup(&self) -> Result<(), String> {
        let h = self.home();
        self.ok_in("/", "", &["mkdir", "-p", &self.repo()], None)?;
        let git = |args: &[&str]| -> Result<(), String> {
            let mut v = vec!["git", "-c", "user.name=t", "-c", "user.email=t@example.com"];
            v.extend(args);
            self.ok("", &v).map(|_| ())
        };
        git(&["init", "-q"])?;
        git(&["commit", "-q", "--allow-empty", "-m", "init"])?;
        self.write(
            &format!("{}/.agent-bus.yaml", self.repo()),
            &format!("bus: {BUS}\n"),
        )?;
        self.write(
            &format!("{h}/config/agent-bus/config.yaml"),
            &format!("party: {}\nmachine: {}\n", self.party, self.machine),
        )?;
        self.ok_in(&h, "", &["abusd", "keygen"], None)?;
        self.ok_in(&h, "", &["abusd", "tls", "ca"], None)?;
        self.ok_in(&h, "", &["abusd", "tls", "request"], None)?;
        let tls = format!("{h}/config/agent-bus/tls");
        self.ok_in(
            &h,
            "",
            &[
                "abusd",
                "tls",
                "sign",
                &format!("{tls}/machine.csr"),
                "--out",
                &format!("{h}/signed.crt"),
            ],
            None,
        )?;
        self.ok_in(
            &h,
            "",
            &["abusd", "tls", "install", &format!("{h}/signed.crt")],
            None,
        )?;
        let entry: Value = serde_json::from_str(&self.ok_in(&h, "", &["abusd", "keygen"], None)?)
            .map_err(|e| e.to_string())?;
        self.write(
            &format!("{h}/config/agent-bus/trust.json"),
            &json!({ "keys": entry }).to_string(),
        )?;
        self.write(
            &format!("{h}/config/agent-bus/abusd.json"),
            &json!({
                "buses": [BUS], "listen": ["tls/127.0.0.1:0"], "tls": {}, "poll_ms": 50, "repair_seconds": 10,
                "team": {"name": "acme", "directory": self.directory_path(), "buses": [BUS],
                         "listen": [self.listen], "reload_ms": 200}
            })
            .to_string(),
        )
    }

    /// This person and machine as directory entries.
    fn member(&self) -> Result<(Value, Value), String> {
        let h = self.home();
        let entry: Value = serde_json::from_str(&self.ok_in(&h, "", &["abusd", "keygen"], None)?)
            .map_err(|e| e.to_string())?;
        let (kid, e) = entry
            .as_object()
            .and_then(|o| o.iter().next())
            .ok_or("keygen printed no entry")?;
        let pem = self.read(&format!("{h}/config/agent-bus/tls/ca.crt"));
        let fp = foremain_core::team::pem_fingerprint(&pem).ok_or("no authority certificate")?;
        Ok((
            json!({"handle": self.handle, "party": self.party, "authority_fingerprint": fp,
                   "authority_certificate": pem}),
            json!({"party": self.party, "key_id": kid,
                   "certificate_name": format!("{}.{}", self.party, self.machine),
                   "endpoints": [self.endpoint], "public": e["public"]}),
        ))
    }

    fn start(&self) -> Result<(), String> {
        let h = self.home();
        // The pid file lets `stop` end exactly this daemon.
        let line = format!("echo $$ > {h}/abusd.pid; exec abusd run >>{h}/abusd.log 2>&1");
        let st = match &self.place {
            Place::Docker(_) | Place::SshDocker(..) => {
                self.command("", &h, &["sh", "-c", &line], true).status()
            }
            Place::Local | Place::Ssh(_) => self
                .command(
                    "",
                    &h,
                    &[
                        "sh",
                        "-c",
                        &format!("nohup sh -c {} >/dev/null 2>&1 &", shq(&line)),
                    ],
                    false,
                )
                .status(),
        }
        .map_err(|e| e.to_string())?;
        if !st.success() {
            return Err(format!("start abusd for {}", self.name()));
        }
        wait(
            &format!("{}'s daemon", self.party),
            || self.log().contains("abusd: ready"),
            || self.log(),
        )
    }

    /// Stop this person's daemon.
    fn stop(&self) {
        let pid = format!("{}/abusd.pid", self.home());
        let _ = self
            .command(
                "",
                "/",
                &[
                    "sh",
                    "-c",
                    &format!("kill $(cat {}) 2>/dev/null; true", shq(&pid)),
                ],
                false,
            )
            .status();
    }

    fn post(&self, session: &str, msg: &str, to: &str) -> Result<String, String> {
        let mut v = vec!["foremain", "bus", "post", "info", msg, "--ns", NS];
        if !to.is_empty() {
            v.extend(["--to", to]);
        }
        Ok(self.ok(session, &v)?.trim().to_owned())
    }
}

fn wait(what: &str, mut ok: impl FnMut() -> bool, diag: impl Fn() -> String) -> Result<(), String> {
    let start = Instant::now();
    while start.elapsed() < WAIT {
        if ok() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    Err(format!("timed out waiting for {what}\n{}", diag()))
}

fn directory(members: &[&(Value, Value)]) -> Value {
    json!({
        "schema_version": 1, "team": "acme", "admins": ["admin-a"],
        "people": members.iter().map(|m| m.0.clone()).collect::<Vec<_>>(),
        "machines": members.iter().map(|m| m.1.clone()).collect::<Vec<_>>(),
        "spaces": []
    })
}

fn docker(args: &[&str]) -> Result<String, String> {
    let o = Command::new("docker")
        .args(args)
        .output()
        .map_err(|e| format!("docker {args:?}: {e}"))?;
    if !o.status.success() {
        return Err(format!(
            "docker {args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        ));
    }
    Ok(String::from_utf8_lossy(&o.stdout).trim().to_owned())
}

/// Removes the containers and the network however the run ends.
struct Cleanup {
    containers: Vec<String>,
    network: String,
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        for c in &self.containers {
            let _ = docker(&["rm", "-f", c]);
        }
        let _ = docker(&["network", "rm", &self.network]);
    }
}

/// `cargo xtask team-e2e containers --bin-dir <dir> --image <image>`.
#[allow(clippy::too_many_lines)] // the scenarios in order, read top to bottom
pub fn containers(bin_dir: &str, image: &str) -> Result<String, String> {
    let bin = std::fs::canonicalize(bin_dir).map_err(|e| format!("{bin_dir}: {e}"))?;
    for b in ["foremain", "abusd"] {
        if !bin.join(b).exists() {
            return Err(format!(
                "{} has no {b}\n  fix: cargo build -p foremain -p abusd, then pass its directory with --bin-dir",
                bin.display()
            ));
        }
    }
    let run = std::process::id();
    let network = format!("fm-e2e-{run}");
    let mk = |p: &'static str, h: &'static str, harness: &'static str, model: &'static str| {
        let container = format!("fm-e2e-{run}-{p}");
        Person {
            place: Place::Docker(container.clone()),
            endpoint: format!("tls/{container}:{TEAM_PORT}"),
            machine: container,
            root: format!("/home/{h}"),
            bin: "/opt/fm".into(),
            path: "/usr/local/bin:/usr/bin:/bin".into(),
            listen: format!("tls/0.0.0.0:{TEAM_PORT}"),
            party: p,
            handle: h,
            harness,
            model,
            extra: vec![],
        }
    };
    let people = [
        mk("party-a", "admin-a", "codex", "openai-gpt"),
        mk("party-b", "teammate-b", "claude-code", "anthropic-claude"),
        mk("party-c", "teammate-c", "pi", "ollama-qwen"),
    ];
    let _cleanup = Cleanup {
        containers: people.iter().map(|p| p.machine.clone()).collect(),
        network: network.clone(),
    };
    docker(&["network", "create", &network])?;
    for p in &people {
        docker(&[
            "run",
            "-d",
            "--name",
            &p.machine,
            "--hostname",
            &p.machine,
            "--network",
            &network,
            "-v",
            &format!("{}:/opt/fm:ro", bin.display()),
            image,
            "sleep",
            "infinity",
        ])?;
        p.setup()?;
    }
    let members: Vec<(Value, Value)> = people
        .iter()
        .map(Person::member)
        .collect::<Result<_, _>>()?;
    let all = directory(&members.iter().collect::<Vec<_>>());
    for p in &people {
        p.write(
            &p.directory_path(),
            &serde_json::to_string_pretty(&all).map_err(|e| e.to_string())?,
        )?;
        p.start()?;
    }
    let [a, b, c] = &people;
    let logs = || {
        people
            .iter()
            .map(|p| format!("--- {}\n{}", p.party, p.log()))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let mut report = String::from("| Scenario | Result |\n|---|---|\n");
    let mut failed = false;
    let mut record = |name: &str, r: Result<(), String>| {
        let _ = writeln!(
            report,
            "| {name} | {} |",
            if r.is_ok() { "pass" } else { "FAIL" }
        );
        if let Err(e) = r {
            failed = true;
            eprintln!("{name}: {e}");
        }
    };

    // 1. A message from A's Codex session reaches B's claude-code session
    //    across containers and its acknowledgement comes back.
    record(
        "1. a message from party A's Codex session on machine 1 reaches party B's Claude session on machine 2 and is acked",
        (|| {
            b.ok_in(&b.repo(), "b-claude", &["foremain", "bus", "deliver", "--harness", "claude-code"],
            Some(&json!({"session_id": "b-claude", "hook_event_name": "SessionStart", "cwd": b.repo()}).to_string()))?;
            let id = a.post("a-codex", "hello across containers", "party:party-b")?;
            wait("the message on B", || b.team_file().contains(&id), logs)?;
            let shown = b.ok_in(&b.repo(), "b-claude", &["foremain", "bus", "deliver", "--harness", "claude-code"],
            Some(&json!({"session_id": "b-claude", "hook_event_name": "UserPromptSubmit", "cwd": b.repo()}).to_string()))?;
            if !shown.contains("hello across containers") {
                return Err(format!("not delivered to B's session: {shown:?}"));
            }
            b.ok("b-claude", &["foremain", "bus", "ack", &id, "--ns", NS])?;
            wait(
                "the ack on A",
                || {
                    a.team_file()
                        .lines()
                        .any(|l| l.contains("\"topic\":\"ack\"") && l.contains(&id))
                },
                logs,
            )
        })(),
    );

    // 5. A partition: B's container leaves the network; both sides keep
    //    accepting their own sessions' posts; when B is back every machine
    //    holds every event exactly once.
    record(
        "5. delivery holds across a partition and catches up after it",
        (|| {
            docker(&["network", "disconnect", &network, &b.machine])?;
            let from_a = a.post("a-codex", "a during the partition", "")?;
            let from_b = b.post("b-claude", "b during the partition", "")?;
            wait("A's message on C", || c.team_file().contains(&from_a), logs)?;
            std::thread::sleep(Duration::from_secs(3));
            if b.team_file().contains(&from_a) || a.team_file().contains(&from_b) {
                return Err("an event crossed the partition".into());
            }
            docker(&["network", "connect", &network, &b.machine])?;
            for p in [a, b, c] {
                wait(
                    "every machine to catch up",
                    || p.team_file().contains(&from_a) && p.team_file().contains(&from_b),
                    logs,
                )?;
            }
            std::thread::sleep(Duration::from_secs(1));
            for p in [a, b, c] {
                let f = p.team_file();
                for id in [&from_a, &from_b] {
                    if f.matches(id.as_str()).count() != 1 {
                        return Err(format!("{} holds {id} other than once", p.party));
                    }
                }
            }
            Ok(())
        })(),
    );

    // 4. Removal: party C leaves the directory on A and B; its events are
    //    refused on both daemons, which keep running.
    record(
        "4. a removed teammate's events are refused on every daemon without a restart",
        (|| {
            let without_c = directory(&[&members[0], &members[1]]);
            let text = serde_json::to_string_pretty(&without_c).map_err(|e| e.to_string())?;
            for p in [a, b] {
                p.write(&p.directory_path(), &text)?;
            }
            for p in [a, b] {
                wait("the removal", || p.log().contains("removed party-c"), logs)?;
            }
            let late = c.post("c-pi", "after the removal", "")?;
            let after = b.post("b-claude", "b after the removal", "")?;
            wait("B's event on A", || a.team_file().contains(&after), logs)?;
            std::thread::sleep(Duration::from_secs(4));
            for p in [a, b] {
                if p.team_file().contains(&late) {
                    return Err(format!("{} accepted a removed party's event", p.party));
                }
                if p.log().matches("abusd: ready").count() != 1 {
                    return Err(format!("{}'s daemon restarted", p.party));
                }
            }
            Ok(())
        })(),
    );

    if failed {
        eprintln!("{}", logs());
        return Err(format!("team-e2e containers: a scenario failed\n{report}"));
    }
    Ok(format!("team-e2e containers ({image})\n{report}"))
}

// ---------- the live tier ----------

/// One real harness session of a person in the live tier: the harness, its
/// model provider tag, and the argv that runs one non-interactive turn, with
/// `{prompt}` and `{settings}` (a Claude Code settings file wiring
/// foremain's delivery hooks) filled in.
#[derive(Clone, Debug, serde::Deserialize)]
pub struct LiveSession {
    pub harness: String,
    pub model: String,
    pub argv: Vec<String>,
}

#[derive(Clone, Debug, serde::Deserialize)]
pub struct LivePerson {
    pub party: String,
    pub handle: String,
    /// `local`, `ssh:<host>`, `docker:<container>` or
    /// `ssh-docker:<host>:<container>` (the runner creates the container from
    /// `image`, publishing `publish`, and removes it at the end).
    pub place: String,
    pub machine: String,
    pub root: String,
    pub bin: String,
    #[serde(default)]
    pub path: String,
    pub listen: String,
    pub endpoint: String,
    #[serde(default)]
    pub sessions: Vec<LiveSession>,
    /// For a container: `<host port>:<container port>` to publish.
    #[serde(default)]
    pub publish: String,
    /// For a container: the directory on its host mounted at `bin`.
    #[serde(default)]
    pub mount: String,
}

/// `team-e2e live --config <file>`: who and where, written by the operator.
#[derive(Clone, Debug, serde::Deserialize)]
pub struct LiveConfig {
    /// The OTLP endpoint every machine reaches this machine's collector at.
    pub collector: String,
    /// Where this machine's collector listens.
    pub collector_listen: String,
    /// The image of the container machine.
    #[serde(default)]
    pub image: String,
    pub people: Vec<LivePerson>,
}

fn leak(s: &str) -> &'static str {
    Box::leak(s.to_owned().into_boxed_str())
}

impl LivePerson {
    fn person(&self, collector: &str) -> Result<Person, String> {
        let place = match self.place.split(':').collect::<Vec<_>>().as_slice() {
            ["local"] => Place::Local,
            ["ssh", host] => Place::Ssh((*host).to_owned()),
            ["ssh-docker", host, c] => Place::SshDocker((*host).to_owned(), (*c).to_owned()),
            ["docker", c] => Place::Docker((*c).to_owned()),
            _ => {
                return Err(format!(
                    "place {:?}: use local, ssh:<host>, docker:<container> or ssh-docker:<host>:<container>",
                    self.place
                ));
            }
        };
        let first = self.sessions.first();
        Ok(Person {
            place,
            machine: self.machine.clone(),
            root: self.root.clone(),
            bin: self.bin.clone(),
            path: if self.path.is_empty() {
                "/usr/local/bin:/usr/bin:/bin".into()
            } else {
                self.path.clone()
            },
            listen: self.listen.clone(),
            endpoint: self.endpoint.clone(),
            party: leak(&self.party),
            handle: leak(&self.handle),
            harness: leak(first.map_or("by-hand", |s| s.harness.as_str())),
            model: leak(first.map_or("none", |s| s.model.as_str())),
            extra: vec![("OTEL_EXPORTER_OTLP_ENDPOINT".into(), collector.to_owned())],
        })
    }
}

/// `docker <args>` on this machine, or on `host` over ssh.
fn docker_on(host: Option<&str>, args: &[&str]) -> Result<String, String> {
    match host {
        None => docker(args),
        Some(h) => {
            let line = std::iter::once("docker")
                .chain(args.iter().copied())
                .map(shq)
                .collect::<Vec<_>>()
                .join(" ");
            let o = Command::new("ssh")
                .args([h, "--", &line])
                .output()
                .map_err(|e| format!("ssh {h}: {e}"))?;
            if !o.status.success() {
                return Err(format!(
                    "docker {args:?} on {h}: {}",
                    String::from_utf8_lossy(&o.stderr)
                ));
            }
            Ok(String::from_utf8_lossy(&o.stdout).trim().to_owned())
        }
    }
}

/// A collector for the live tier: keeps every OTLP/HTTP JSON body.
fn live_collector(listen: &str) -> Result<std::sync::Arc<std::sync::Mutex<Vec<Value>>>, String> {
    use std::io::{BufRead, BufReader, Read, Write as _};
    let l =
        std::net::TcpListener::bind(listen).map_err(|e| format!("collector on {listen}: {e}"))?;
    let bodies = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let keep = bodies.clone();
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            let Ok(clone) = s.try_clone() else { continue };
            let mut r = BufReader::new(clone);
            let (mut len, mut gzip) = (0usize, false);
            let mut line = String::new();
            loop {
                line.clear();
                if r.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                let lower = line.to_ascii_lowercase();
                if let Some(v) = lower.strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap_or(0);
                }
                if lower.starts_with("content-encoding:") && lower.contains("gzip") {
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
            if let Ok(v) = serde_json::from_slice(&body)
                && let Ok(mut k) = keep.lock()
            {
                k.push(v);
            }
            let mut w = s;
            let _ =
                w.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{}");
        }
    });
    Ok(bodies)
}

/// Every hop span: (hop, party, owner, message id, refused, trace id).
fn hop_spans(bodies: &[Value]) -> Vec<(String, String, String, String, bool, String)> {
    let attr = |s: &Value, k: &str| -> String {
        s["attributes"]
            .as_array()
            .and_then(|a| a.iter().find(|x| x["key"] == k))
            .and_then(|x| x["value"]["stringValue"].as_str())
            .unwrap_or("")
            .to_owned()
    };
    let mut out = vec![];
    for b in bodies {
        for rs in b["resourceSpans"].as_array().into_iter().flatten() {
            for ss in rs["scopeSpans"].as_array().into_iter().flatten() {
                for s in ss["spans"].as_array().into_iter().flatten() {
                    let hop = attr(s, "foremain.hop");
                    if hop.is_empty() {
                        continue;
                    }
                    out.push((
                        hop,
                        attr(s, "foremain.party"),
                        attr(s, "foremain.owner"),
                        attr(s, "messaging.message.id"),
                        attr(s, "foremain.hop.outcome") == "refused",
                        s["traceId"].as_str().unwrap_or("").to_owned(),
                    ));
                }
            }
        }
    }
    out
}

/// Run one real harness turn of `person`'s session `i` in their repository.
/// Prompts name the binary under test by its absolute path: a harness runs
/// commands in a login shell, whose PATH finds the person's own installed
/// `foremain` first.
fn turn(p: &Person, s: &LiveSession, session_id: &str, prompt: &str) -> Result<String, String> {
    let settings = format!("{}/claude-settings.json", p.home());
    if s.harness == "claude-code" {
        let deliver = format!("{}/foremain bus deliver --harness claude-code", p.bin);
        p.write(
            &settings,
            &json!({"hooks": {
                "SessionStart": [{"hooks": [{"type": "command", "command": deliver}]}],
                "UserPromptSubmit": [{"hooks": [{"type": "command", "command": deliver}]}]
            }})
            .to_string(),
        )?;
    }
    let argv: Vec<String> = s
        .argv
        .iter()
        .map(|a| {
            a.replace("{prompt}", prompt)
                .replace("{settings}", &settings)
        })
        .collect();
    let refs: Vec<&str> = argv.iter().map(String::as_str).collect();
    let mut env_person = Person {
        harness: leak(&s.harness),
        model: leak(&s.model),
        place: p.place.clone(),
        machine: p.machine.clone(),
        root: p.root.clone(),
        bin: p.bin.clone(),
        path: p.path.clone(),
        listen: p.listen.clone(),
        endpoint: p.endpoint.clone(),
        party: p.party,
        handle: p.handle,
        extra: p.extra.clone(),
    };
    env_person
        .extra
        .push(("CLAUDE_CODE_SESSION_ID".into(), session_id.into()));
    env_person.ok_in(&p.repo(), session_id, &refs, Some(""))
}

/// `cargo xtask team-e2e live --config <file>`: the scenarios across the
/// operator's real machines with real harness sessions. Prints a report;
/// stops every daemon it started and removes the container it made.
#[allow(clippy::too_many_lines)] // the scenarios in order, read top to bottom
pub fn live(config: &str) -> Result<String, String> {
    let cfg: LiveConfig = serde_json::from_str(
        &std::fs::read_to_string(config).map_err(|e| format!("{config}: {e}"))?,
    )
    .map_err(|e| format!("{config}: {e}"))?;
    if cfg.people.len() != 3 {
        return Err("the live tier takes three people: party A, party B and party C".into());
    }
    let bodies = live_collector(&cfg.collector_listen)?;
    let people: Vec<Person> = cfg
        .people
        .iter()
        .map(|lp| lp.person(&cfg.collector))
        .collect::<Result<_, _>>()?;
    // The container machine, made fresh and removed at the end.
    let mut made: Vec<(Option<String>, String)> = vec![];
    for (lp, p) in cfg.people.iter().zip(&people) {
        let (host, c) = match &p.place {
            Place::SshDocker(host, c) => (Some(host.clone()), c.clone()),
            Place::Docker(c) => (None, c.clone()),
            Place::Local | Place::Ssh(_) => continue,
        };
        let mut args = vec![
            "run".to_owned(),
            "-d".into(),
            "--name".into(),
            c.clone(),
            "--hostname".into(),
            c.clone(),
            "-v".into(),
            format!("{}:{}:ro", lp.mount, p.bin),
        ];
        if !lp.publish.is_empty() {
            args.extend(["-p".into(), lp.publish.clone()]);
        }
        args.extend([cfg.image.clone(), "sleep".into(), "infinity".into()]);
        docker_on(
            host.as_deref(),
            &args.iter().map(String::as_str).collect::<Vec<_>>(),
        )?;
        made.push((host, c));
    }
    let cleanup = |people: &[Person]| {
        for p in people {
            p.stop();
        }
        for (host, c) in &made {
            let _ = docker_on(host.as_deref(), &["rm", "-f", c]);
        }
    };
    let result = live_scenarios(&cfg, &people, &bodies);
    cleanup(&people);
    result
}

/// How a live scenario ended, short of failing.
enum Ran {
    /// It ran and passed; the note says with what.
    Pass(String),
    /// It did not run, for the reason given: the configuration lacks what
    /// it needs.
    Skipped(String),
}

#[allow(clippy::too_many_lines)] // the scenarios in order, read top to bottom
fn live_scenarios(
    cfg: &LiveConfig,
    people: &[Person],
    bodies: &std::sync::Arc<std::sync::Mutex<Vec<Value>>>,
) -> Result<String, String> {
    for p in people {
        p.setup()?;
    }
    let members: Vec<(Value, Value)> = people
        .iter()
        .map(Person::member)
        .collect::<Result<_, _>>()?;
    let all = directory(&members.iter().collect::<Vec<_>>());
    for p in people {
        p.write(
            &p.directory_path(),
            &serde_json::to_string_pretty(&all).map_err(|e| e.to_string())?,
        )?;
        p.start()?;
        p.ok("", &["foremain", "otel", "flush"])?;
    }
    let (a, b, c) = (&people[0], &people[1], &people[2]);
    let (la, lb, lc) = (&cfg.people[0], &cfg.people[1], &cfg.people[2]);
    let logs = || {
        people
            .iter()
            .map(|p| format!("--- {}\n{}", p.party, p.log()))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let mut report = String::from("| Scenario | Result |\n|---|---|\n");
    let mut failed = false;
    let mut record = |name: &str, r: Result<Ran, String>| {
        let _ = writeln!(
            report,
            "| {name} | {} |",
            match &r {
                Ok(Ran::Pass(note)) if note.is_empty() => "pass".to_owned(),
                Ok(Ran::Pass(note)) => format!("pass ({note})"),
                Ok(Ran::Skipped(why)) => format!("skipped ({why})"),
                Err(_) => "FAIL".to_owned(),
            }
        );
        if let Err(e) = r {
            failed = true;
            eprintln!("{name}: {e}");
        }
    };
    let token = format!("LIVE-{}", std::process::id());
    let mut first_id = String::new();

    record(
        "1. a message from party A's Codex session on machine 1 reaches party B's Claude session on machine 2 and is acked",
        (|| {
            let sa = la.sessions.first().ok_or("party A has no session")?;
            let sb = lb.sessions.first().ok_or("party B has no session")?;
            turn(
                a,
                sa,
                "a-live",
                &format!(
                    "Run exactly this shell command and nothing else, then reply DONE: {}/foremain bus post warn '{token} from party-a' --ns {NS} --to party:party-b",
                    a.bin
                ),
            )?;
            let id = a
                .team_file()
                .lines()
                .filter_map(|l| serde_json::from_str::<Value>(l).ok())
                .find(|v| v["msg"].as_str().is_some_and(|m| m.contains(&token)))
                .and_then(|v| v["id"].as_str().map(String::from))
                .ok_or("A's Codex session did not post the message")?;
            first_id.clone_from(&id);
            wait("the message on B", || b.team_file().contains(&id), logs)?;
            let reply = turn(
                b,
                sb,
                "b-live",
                &format!(
                    "Another agent session sent you a message on the agent bus. Reply with its token, then acknowledge it by running: {}/foremain bus ack <its id> --ns {NS}",
                    b.bin
                ),
            )?;
            if !reply.contains(&token) {
                return Err(format!(
                    "B's Claude session did not see the message: {reply}"
                ));
            }
            wait(
                "the ack on A",
                || {
                    a.team_file()
                        .lines()
                        .any(|l| l.contains("\"topic\":\"ack\"") && l.contains(&id))
                },
                logs,
            )?;
            Ok(Ran::Pass(format!("{} and {}", sa.harness, sb.harness)))
        })(),
    );

    record(
        "1b. party C's session on a local model posts, and party A and B receive it",
        (|| {
            let Some(s2) = lc.sessions.first() else {
                return Ok(Ran::Skipped("party C has no session".into()));
            };
            let t2 = format!("{token}-local");
            turn(
                c,
                s2,
                "c-local",
                &format!(
                    "Use your bash tool to run exactly this command, then reply DONE: {}/foremain bus post info '{t2}' --ns {NS}",
                    c.bin
                ),
            )?;
            for p in [a, b] {
                wait(
                    "the local model's message",
                    || p.team_file().contains(&t2),
                    logs,
                )?;
            }
            Ok(Ran::Pass(format!("{} on {}", s2.harness, s2.model)))
        })(),
    );

    record(
        "2. an ask routed to the owning human of the target arrives on that person's surface, not the sender's",
        (|| {
            let out = a.ok(
                "a-live",
                &[
                    "foremain",
                    "asks",
                    "raise",
                    "Merge the live change?",
                    "--route",
                    "person:teammate-b",
                    "-o",
                    "*yes",
                    "-o",
                    "no",
                    "--json",
                ],
            )?;
            let id = serde_json::from_str::<Value>(&out).map_err(|e| e.to_string())?["id"]
                .as_str()
                .unwrap_or("")
                .to_owned();
            for p in [b, c] {
                wait("the ask", || p.team_file().contains(&id), logs)?;
            }
            if !b
                .ok("", &["foremain", "asks", "list"])?
                .contains("Merge the live change?")
            {
                return Err("not on B's queue".into());
            }
            if a.ok("", &["foremain", "asks", "list"])?
                .contains("Merge the live change?")
                || c.ok("", &["foremain", "asks", "list"])?
                    .contains("Merge the live change?")
            {
                return Err("on the sender's or a third party's queue".into());
            }
            b.ok("", &["foremain", "asks", "answer", &id, "1"])?;
            wait(
                "the answer on A",
                || {
                    a.ok("", &["foremain", "asks", "list", "--all", "--json"])
                        .is_ok_and(|o| o.contains("\"answered_by\":\"teammate-b\""))
                },
                logs,
            )?;
            Ok(Ran::Pass(String::new()))
        })(),
    );

    record(
        "3. claims and conflict warnings across parties",
        (|| {
            a.ok(
                "a-live",
                &[
                    "foremain",
                    "track",
                    "pickup",
                    "live-link",
                    "--scope",
                    "crates/abusd",
                ],
            )?;
            wait(
                "the claim on B",
                || b.team_file().contains("track:live-link"),
                logs,
            )?;
            let o = b.exec(
                "b-live",
                &b.repo(),
                &["foremain", "track", "pickup", "live-link"],
                None,
            )?;
            if o.status.success()
                || !String::from_utf8_lossy(&o.stderr).contains("claimed by admin-a")
            {
                return Err(format!(
                    "B's pickup was not refused naming A: {}",
                    String::from_utf8_lossy(&o.stderr)
                ));
            }
            let o = c.exec(
                "",
                &c.repo(),
                &[
                    "foremain",
                    "track",
                    "pickup",
                    "live-tls",
                    "--scope",
                    "crates/abusd/src",
                ],
                None,
            )?;
            if !String::from_utf8_lossy(&o.stderr).contains("held by admin-a") {
                return Err(format!(
                    "no overlap warning on C: {}",
                    String::from_utf8_lossy(&o.stderr)
                ));
            }
            Ok(Ran::Pass(String::new()))
        })(),
    );

    record(
        "5. delivery holds across a partition and catches up after it",
        (|| {
            let (host, cont) = match &c.place {
                Place::SshDocker(on, name) => (Some(on.as_str()), name.as_str()),
                Place::Docker(name) => (None, name.as_str()),
                Place::Local | Place::Ssh(_) => {
                    return Ok(Ran::Skipped("needs a container machine".into()));
                }
            };
            let net = |verb: &str| docker_on(host, &["network", verb, "bridge", cont]);
            net("disconnect")?;
            let from_a = a.post("a-live", "a during the partition", "")?;
            let from_c = c.post("", "c during the partition", "")?;
            wait("A's event on B", || b.team_file().contains(&from_a), logs)?;
            std::thread::sleep(Duration::from_secs(5));
            if c.team_file().contains(&from_a) || a.team_file().contains(&from_c) {
                let _ = net("connect");
                return Err("an event crossed the partition".into());
            }
            net("connect")?;
            for p in [a, b, c] {
                wait(
                    "catch-up",
                    || p.team_file().contains(&from_a) && p.team_file().contains(&from_c),
                    logs,
                )?;
            }
            Ok(Ran::Pass(String::new()))
        })(),
    );

    record(
        "4. a removed teammate's events are refused on every daemon without a restart",
        (|| {
            let without_c = directory(&[&members[0], &members[1]]);
            let text = serde_json::to_string_pretty(&without_c).map_err(|e| e.to_string())?;
            for p in [a, b] {
                p.write(&p.directory_path(), &text)?;
            }
            for p in [a, b] {
                wait("the removal", || p.log().contains("removed party-c"), logs)?;
            }
            let late = c.post("", "after the removal", "")?;
            let after = b.post("b-live", "b after the removal", "")?;
            wait("B's event on A", || a.team_file().contains(&after), logs)?;
            std::thread::sleep(Duration::from_secs(5));
            for p in [a, b] {
                if p.team_file().contains(&late) {
                    return Err(format!("{} accepted a removed party's event", p.party));
                }
                if p.log().matches("abusd: ready").count() != 1 {
                    return Err(format!("{}'s daemon restarted", p.party));
                }
            }
            Ok(Ran::Pass(String::new()))
        })(),
    );

    record(
        "6. observability shows every hop with its party and owner",
        (|| {
            for p in people {
                p.ok("", &["foremain", "otel", "flush"])?;
            }
            let got = bodies.lock().map_err(|e| e.to_string())?.clone();
            let hops = hop_spans(&got);
            let trace = hops
                .iter()
                .find(|h| h.3 == first_id && h.0 == "post")
                .map(|h| h.5.clone())
                .ok_or("no post span for the first message")?;
            let of: Vec<_> = hops.iter().filter(|h| h.5 == trace).collect();
            for want in [
                ("post", "party-a"),
                ("relay", "party-b"),
                ("relay", "party-c"),
                ("deliver", "party-b"),
                ("ack", "party-b"),
                ("relay", "party-a"),
            ] {
                if !of
                    .iter()
                    .any(|h| (h.0.as_str(), h.1.as_str()) == want && !h.2.is_empty())
                {
                    return Err(format!("no {want:?} hop with an owner in {of:?}"));
                }
            }
            let text = serde_json::to_string(&got).map_err(|e| e.to_string())?;
            if text.contains(&token) {
                return Err("message text was exported".into());
            }
            Ok(Ran::Pass(format!(
                "{} hop spans in the message's trace",
                of.len()
            )))
        })(),
    );

    if failed {
        eprintln!("{}", logs());
        return Err(format!("team-e2e live: a scenario failed\n{report}"));
    }
    Ok(format!("team-e2e live\n{report}"))
}

// ---------- the pilot's drills ----------

/// Seconds since the epoch.
fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0))
}

/// Seconds, to a tenth.
fn secs(d: Duration) -> String {
    format!("{:.1} s", d.as_secs_f64())
}

/// A curl run inside a person's container; returns standard output.
fn curl(p: &Person, args: &[&str]) -> Result<String, String> {
    let mut v = vec!["curl", "-s"];
    v.extend(args);
    p.ok_in("/", "", &v, None)
}

/// The phone page's port inside a person's container.
const SERVE_PORT: u16 = 8737;

/// Drill 7a (design 39.11, C13): a paired phone reads the page, its device
/// is revoked with `foremain serve revoke`, and its next request on every
/// route is refused with 401, with the server still running.
#[allow(clippy::too_many_lines)] // one drill's steps in order, read top to bottom
fn drill_phone(a: &Person) -> Result<String, String> {
    let h = a.home();
    let origin = format!("http://127.0.0.1:{SERVE_PORT}");
    let out = a.ok_in(
        &h,
        "",
        &[
            "foremain", "serve", "pair", "--name", "phone-a", "--origin", &origin,
        ],
        None,
    )?;
    let code = out
        .lines()
        .find_map(|l| l.split_once("#pair=").map(|(_, c)| c.trim().to_owned()))
        .ok_or_else(|| format!("no pairing link in {out:?}"))?;
    let line = format!(
        "echo $$ > {h}/serve.pid; exec foremain serve --listen 127.0.0.1:{SERVE_PORT} --origin {origin} >>{h}/serve.log 2>&1"
    );
    if !a
        .command("", &h, &["sh", "-c", &line], true)
        .status()
        .map_err(|e| e.to_string())?
        .success()
    {
        return Err("foremain serve did not start".into());
    }
    let state = format!("{origin}/api/state");
    let status = |device: &str| -> String {
        let mut v = vec!["-o", "/dev/null", "-w", "%{http_code}"];
        let hdr = format!("X-Foremain-Device: {device}");
        if !device.is_empty() {
            v.extend(["-H", hdr.as_str()]);
        }
        v.push(state.as_str());
        curl(a, &v).unwrap_or_default()
    };
    wait(
        "the phone page",
        || status("") == "401",
        || a.read(&format!("{h}/serve.log")),
    )?;
    let n = std::cell::Cell::new(0);
    let post = |path: &str, device: &str, body: &str| -> String {
        n.set(n.get() + 1);
        curl(
            a,
            &[
                "-o",
                "/dev/null",
                "-w",
                "%{http_code}",
                "-X",
                "POST",
                "-H",
                &format!("Origin: {origin}"),
                "-H",
                "Content-Type: application/json",
                "-H",
                &format!("X-Foremain-Device: {device}"),
                "-H",
                &format!("X-Foremain-Nonce: nonce-0123456789ab-{}", n.get()),
                "-H",
                &format!("X-Foremain-Time: {}", unix_now()),
                "-d",
                body,
                &format!("{origin}{path}"),
            ],
        )
        .unwrap_or_default()
    };
    let paired = curl(
        a,
        &[
            "-X",
            "POST",
            "-H",
            &format!("Origin: {origin}"),
            "-H",
            "Content-Type: application/json",
            "-H",
            "X-Foremain-Nonce: nonce-0123456789ab-0",
            "-H",
            &format!("X-Foremain-Time: {}", unix_now()),
            "-d",
            &json!({"code": code}).to_string(),
            &format!("{origin}/api/pair"),
        ],
    )?;
    let key = serde_json::from_str::<Value>(&paired)
        .ok()
        .and_then(|v| v["key"].as_str().map(str::to_owned))
        .ok_or_else(|| format!("pairing gave no device key: {paired:?}"))?;
    if status(&key) != "200" {
        return Err(format!(
            "the paired phone could not read the page: {}",
            status(&key)
        ));
    }
    a.ok_in(&h, "", &["foremain", "serve", "revoke", "phone-a"], None)?;
    let t = Instant::now();
    let read = status(&key);
    let write = post(
        "/api/bus",
        &key,
        &json!({"level": "info", "msg": "m"}).to_string(),
    );
    let took = t.elapsed();
    let alive = status("") == "401";
    let _ = a.ok_in(
        "/",
        "",
        &[
            "sh",
            "-c",
            &format!("kill $(cat {h}/serve.pid) 2>/dev/null; true"),
        ],
        None,
    );
    if read != "401" || write != "401" {
        return Err(format!("after the revoke: read {read}, write {write}"));
    }
    if !alive {
        return Err("the server stopped".into());
    }
    Ok(format!(
        "read and write refused with 401 within {} of the revoke, no restart",
        secs(took)
    ))
}

/// How many times `a`'s daemon has applied a team directory.
fn applied(p: &Person) -> usize {
    p.log().matches("applied directory").count()
}

/// Write `d` as `p`'s applied directory and wait until its daemon applied
/// it; returns how long that took.
fn apply(p: &Person, d: &Value, logs: &dyn Fn() -> String) -> Result<Duration, String> {
    let before = applied(p);
    let t = Instant::now();
    p.write(
        &p.directory_path(),
        &serde_json::to_string_pretty(d).map_err(|e| e.to_string())?,
    )?;
    wait("the directory to be applied", || applied(p) > before, logs)?;
    Ok(t.elapsed())
}

/// Drill 7b (C14): `b`'s machine leaves the directory `a` applies while
/// `b` stays a member; `b`'s next event is refused on `a`. The machine is
/// then put back, and `b`'s events reach `a` again.
fn drill_machine(
    a: &Person,
    b: &Person,
    members: &[(Value, Value)],
    logs: &dyn Fn() -> String,
) -> Result<String, String> {
    let mut without = directory(&[&members[0], &members[1]]);
    without["machines"] = json!([members[0].1.clone()]);
    let took = apply(a, &without, logs)?;
    let late = b.post("b-claude", "b from a revoked machine", "")?;
    std::thread::sleep(Duration::from_secs(4));
    if a.team_file().contains(&late) {
        return Err("A accepted an event from the revoked machine".into());
    }
    apply(a, &directory(&[&members[0], &members[1]]), logs)?;
    let back = b.post("b-claude", "b once the machine is back", "")?;
    wait(
        "B's event on A once restored",
        || a.team_file().contains(&back),
        logs,
    )?;
    Ok(format!(
        "applied in {}; the revoked machine's event refused; restored machine heard again",
        secs(took)
    ))
}

/// Drill 7c (C15): a forge token works, is deleted on the server, and the
/// next two forge commands fail closed, naming the token's variable.
#[allow(clippy::too_many_lines)] // one drill's steps in order, read top to bottom
fn drill_forge(b: &Person, forge: &str, forge_image: &str) -> Result<String, String> {
    let base = format!("http://{forge}:3000");
    wait(
        "Forgejo",
        || curl(b, &["-f", &format!("{base}/api/v1/version")]).is_ok(),
        || docker(&["logs", "--tail", "50", forge]).unwrap_or_default(),
    )?;
    let password = format!("pw-{}-{}", std::process::id(), unix_now());
    docker(&[
        "exec",
        "-u",
        "git",
        forge,
        "forgejo",
        "admin",
        "user",
        "create",
        "--username",
        "pilot",
        "--password",
        &password,
        "--email",
        "pilot@example.org",
        "--must-change-password=false",
    ])?;
    let token = docker(&[
        "exec",
        "-u",
        "git",
        forge,
        "forgejo",
        "admin",
        "user",
        "generate-access-token",
        "--username",
        "pilot",
        "--token-name",
        "drill",
        "--scopes",
        "all",
        "--raw",
    ])?;
    let auth = format!("Authorization: token {token}");
    curl(
        b,
        &[
            "-f",
            "-X",
            "POST",
            "-H",
            &auth,
            "-H",
            "Content-Type: application/json",
            "-d",
            &json!({"name": "pilot", "auto_init": true, "default_branch": "main"}).to_string(),
            &format!("{base}/api/v1/user/repos"),
        ],
    )?;
    let repo = format!("{}/forge-repo", b.home());
    b.ok_in("/", "", &["mkdir", "-p", &repo], None)?;
    b.ok_in(&repo, "", &["git", "init", "-q", "-b", "main"], None)?;
    b.ok_in(
        &repo,
        "",
        &[
            "git",
            "remote",
            "add",
            "origin",
            &format!("{base}/pilot/pilot.git"),
        ],
        None,
    )?;
    b.write(
        &format!("{repo}/.foremain.yaml"),
        &format!(
            "schema_version: 2\nforge:\n  kind: forgejo\n  url: {base}\n  repo: pilot/pilot\n  token_env: FOREMAIN_FORGE_TOKEN\n"
        ),
    )?;
    b.ok_in(
        &repo,
        "",
        &[
            "git",
            "-c",
            "user.name=pilot",
            "-c",
            "user.email=pilot@example.org",
            "add",
            ".foremain.yaml",
        ],
        None,
    )?;
    b.ok_in(
        &repo,
        "",
        &[
            "git",
            "-c",
            "user.name=pilot",
            "-c",
            "user.email=pilot@example.org",
            "commit",
            "-q",
            "-m",
            "chore: declare the forge",
        ],
        None,
    )?;
    // The token reaches the command on standard input, never in an argument.
    let list = |b: &Person| {
        b.exec(
            "",
            &repo,
            &[
                "sh",
                "-c",
                "read -r T; FOREMAIN_FORGE_TOKEN=$T exec foremain forge pr list --json",
            ],
            Some(&format!("{token}\n")),
        )
    };
    let o = list(b)?;
    if !o.status.success() {
        return Err(format!(
            "the token did not work before the revoke: {}",
            String::from_utf8_lossy(&o.stderr)
        ));
    }
    curl(
        b,
        &[
            "-f",
            "-X",
            "DELETE",
            "-u",
            &format!("pilot:{password}"),
            &format!("{base}/api/v1/users/pilot/tokens/drill"),
        ],
    )?;
    let t = Instant::now();
    for i in 1..=2 {
        let o = list(b)?;
        let err = String::from_utf8_lossy(&o.stderr);
        if o.status.success() || !err.contains("FOREMAIN_FORGE_TOKEN") {
            return Err(format!(
                "call {i} after the revoke: exit {:?}, {err}",
                o.status.code()
            ));
        }
    }
    Ok(format!(
        "Forgejo {}; both calls after the delete refused within {}, the fix naming FOREMAIN_FORGE_TOKEN",
        forge_image
            .split('@')
            .next()
            .unwrap_or(forge_image)
            .rsplit(':')
            .next()
            .unwrap_or(""),
        secs(t.elapsed())
    ))
}

/// Drill 8 (C16): every store of design 39.10 on each machine gets a line
/// older than the team's period and one inside it; the team directory sets
/// `retention.days`; `foremain retention --apply` on each machine leaves no
/// older line and every newer one.
fn drill_retention(
    people: &[&Person],
    members: &[(Value, Value)],
    logs: &dyn Fn() -> String,
) -> Result<String, String> {
    let now = unix_now();
    let ts = |days: i64| foremain_core::time::Timestamp::from_unix(now - days * 86_400).to_string();
    let (old, new) = (ts(60), ts(1));
    let (old_unix, new_unix) = (now - 60 * 86_400, now - 86_400);
    let old_month = &old[..7];
    let mut d = directory(&[&members[0], &members[1]]);
    d["retention"] = json!({"days": 30});
    let mut removed = 0;
    for p in people {
        apply(p, &d, logs)?;
        let s = format!("{}/state", p.home());
        let stores = [
            (
                format!("{s}/foremain/audit.jsonl"),
                format!(
                    "{{\"at\":\"{old}\",\"kind\":\"OLDAUDIT\"}}\n{{\"at\":\"{new}\",\"kind\":\"NEWAUDIT\"}}\n"
                ),
            ),
            (
                format!("{s}/foremain/deliver.log"),
                format!("{old} OLDDELIVER\n{new} NEWDELIVER\n"),
            ),
            (
                format!("{s}/foremain/serve/actions.log"),
                format!(
                    "{{\"at\":{old_unix},\"action\":\"OLDPHONE\"}}\n{{\"at\":{new_unix},\"action\":\"NEWPHONE\"}}\n"
                ),
            ),
            (
                format!("{s}/foremain/otel/bus-hops.jsonl"),
                format!(
                    "{{\"ts_ns\":{old_unix}000000000,\"event_id\":\"OLDHOP\"}}\n{{\"ts_ns\":{new_unix}000000000,\"event_id\":\"NEWHOP\"}}\n"
                ),
            ),
            (
                format!("{s}/agent-bus/buses/{BUS}/internal.jsonl-{old_month}"),
                format!(
                    "{{\"v\":2,\"id\":\"01JOLDARCHIVE\",\"ts\":\"{old}\",\"msg\":\"OLDARCHIVE\"}}\n"
                ),
            ),
        ];
        for (path, text) in &stores {
            let existing = p.read(path);
            p.write(path, &format!("{existing}{text}"))?;
        }
        let out = p.ok_in(
            &p.home(),
            "",
            &["foremain", "retention", "--apply", "--json"],
            None,
        )?;
        let v: Value = serde_json::from_str(&out).map_err(|e| format!("{e}: {out}"))?;
        if v["days"] != 30 || v["source"] != "team directory" {
            return Err(format!(
                "{}: the period in force was not the team's: {out}",
                p.party
            ));
        }
        removed += v["files"]
            .as_array()
            .map_or(0, |a| a.iter().filter(|f| f["action"] != "keep").count());
        let all = p.ok_in(
            "/",
            "",
            &["sh", "-c", &format!("find {s} -type f -exec cat {{}} +")],
            None,
        )?;
        for m in ["OLDAUDIT", "OLDDELIVER", "OLDPHONE", "OLDHOP", "OLDARCHIVE"] {
            if all.contains(m) {
                return Err(format!(
                    "{}: {m} is older than the period and remains",
                    p.party
                ));
            }
        }
        for m in ["NEWAUDIT", "NEWDELIVER", "NEWPHONE", "NEWHOP"] {
            if !all.contains(m) {
                return Err(format!(
                    "{}: {m} is inside the period and was removed",
                    p.party
                ));
            }
        }
        if !all.contains("\"kind\":\"retention.run\"") {
            return Err(format!("{}: no retention.run audit line", p.party));
        }
    }
    Ok(format!(
        "30 days from the team directory on both machines; {removed} store files changed; no older line left, every newer one kept; one audit line each"
    ))
}

/// Drill 6 (C12): `a` removes `b` from the directory; within the reload
/// `b`'s events are refused on `a`, `b` receives nothing `a` posts after,
/// and `team status --removed` lists what `b` held. `a`'s daemon never
/// restarts.
fn drill_removal(
    a: &Person,
    b: &Person,
    members: &[(Value, Value)],
    logs: &dyn Fn() -> String,
) -> Result<String, String> {
    let before = a.post("a-codex", "a before the removal", "")?;
    wait("A's event on B", || b.team_file().contains(&before), logs)?;
    let t = Instant::now();
    a.write(
        &a.directory_path(),
        &serde_json::to_string_pretty(&directory(&[&members[0]])).map_err(|e| e.to_string())?,
    )?;
    wait(
        "the removal on A",
        || a.log().contains("removed party-b"),
        logs,
    )?;
    let took = t.elapsed();
    let late = b.post("b-claude", "b after the removal", "")?;
    let after = a.post("a-codex", "a after the removal", "")?;
    std::thread::sleep(Duration::from_secs(4));
    if a.team_file().contains(&late) {
        return Err("A accepted the removed party's event".into());
    }
    if b.team_file().contains(&after) {
        return Err("the removed party received an event posted after the removal".into());
    }
    if a.log().matches("abusd: ready").count() != 1 {
        return Err("A's daemon restarted".into());
    }
    let held: Value = serde_json::from_str(&a.ok(
        "",
        &[
            "foremain",
            "team",
            "status",
            "--removed",
            "party-b",
            "--json",
        ],
    )?)
    .map_err(|e| e.to_string())?;
    let sent = held["sent"]["events"].as_u64().unwrap_or(0);
    let received = held["received"]["events"].as_u64().unwrap_or(0);
    if sent == 0 || received == 0 {
        return Err(format!("team status --removed listed too little: {held}"));
    }
    Ok(format!(
        "applied in {}; B's next event refused, A's next event not received by B; held: {sent} sent, {received} it could have received",
        secs(took)
    ))
}

/// `cargo xtask team-e2e drills --bin-dir <dir> --image <image> --forge-image
/// <image>`: the pilot's drills (design 39.11, steps 6 to 8) between two
/// people, each in their own container with their own party, over the
/// team link, and a Forgejo in a third container on the same network.
#[allow(clippy::too_many_lines)] // the drills in order, read top to bottom
pub fn drills(bin_dir: &str, image: &str, forge_image: &str) -> Result<String, String> {
    let bin = std::fs::canonicalize(bin_dir).map_err(|e| format!("{bin_dir}: {e}"))?;
    for b in ["foremain", "abusd"] {
        if !bin.join(b).exists() {
            return Err(format!(
                "{} has no {b}\n  fix: cargo build -p foremain -p abusd, then pass its directory with --bin-dir",
                bin.display()
            ));
        }
    }
    let run = std::process::id();
    let network = format!("fm-drill-{run}");
    let forge = format!("fm-drill-{run}-forge");
    let mk = |p: &'static str, h: &'static str, harness: &'static str, model: &'static str| {
        let container = format!("fm-drill-{run}-{p}");
        Person {
            place: Place::Docker(container.clone()),
            endpoint: format!("tls/{container}:{TEAM_PORT}"),
            machine: container,
            root: format!("/home/{h}"),
            bin: "/opt/fm".into(),
            path: "/usr/local/bin:/usr/bin:/bin".into(),
            listen: format!("tls/0.0.0.0:{TEAM_PORT}"),
            party: p,
            handle: h,
            harness,
            model,
            extra: vec![],
        }
    };
    let people = [
        mk("party-a", "admin-a", "codex", "openai-gpt"),
        mk("party-b", "teammate-b", "claude-code", "anthropic-claude"),
    ];
    let mut containers: Vec<String> = people.iter().map(|p| p.machine.clone()).collect();
    containers.push(forge.clone());
    let _cleanup = Cleanup {
        containers,
        network: network.clone(),
    };
    docker(&["network", "create", &network])?;
    docker(&[
        "run",
        "-d",
        "--name",
        &forge,
        "--hostname",
        &forge,
        "--network",
        &network,
        "-e",
        "FORGEJO__security__INSTALL_LOCK=true",
        "-e",
        "FORGEJO__database__DB_TYPE=sqlite3",
        "-e",
        &format!("FORGEJO__server__ROOT_URL=http://{forge}:3000/"),
        "-e",
        "FORGEJO__server__DISABLE_SSH=true",
        "-e",
        "FORGEJO__service__DISABLE_REGISTRATION=true",
        "-e",
        "FORGEJO__repository__DEFAULT_BRANCH=main",
        forge_image,
    ])?;
    for p in &people {
        docker(&[
            "run",
            "-d",
            "--name",
            &p.machine,
            "--hostname",
            &p.machine,
            "--network",
            &network,
            "-v",
            &format!("{}:/opt/fm:ro", bin.display()),
            image,
            "sleep",
            "infinity",
        ])?;
        p.setup()?;
    }
    let members: Vec<(Value, Value)> = people
        .iter()
        .map(Person::member)
        .collect::<Result<_, _>>()?;
    let both = directory(&[&members[0], &members[1]]);
    for p in &people {
        p.write(
            &p.directory_path(),
            &serde_json::to_string_pretty(&both).map_err(|e| e.to_string())?,
        )?;
        p.start()?;
    }
    let [a, b] = &people;
    let logs = || {
        people
            .iter()
            .map(|p| format!("--- {}\n{}", p.party, p.log()))
            .collect::<Vec<_>>()
            .join("\n")
    };
    // Both people hear each other before any drill.
    let hello = a.post("a-codex", "a before the drills", "")?;
    wait("A's event on B", || b.team_file().contains(&hello), logs)?;
    let reply = b.post("b-claude", "b before the drills", "")?;
    wait("B's event on A", || a.team_file().contains(&reply), logs)?;

    let mut report = String::from("| Drill | Result | Measured |\n|---|---|---|\n");
    let mut failed = false;
    let mut record = |name: &str, r: Result<String, String>| {
        let (word, what) = match &r {
            Ok(m) => ("pass", m.clone()),
            Err(e) => ("FAIL", e.lines().next().unwrap_or("").to_owned()),
        };
        let _ = writeln!(report, "| {name} | {word} | {what} |");
        if let Err(e) = r {
            failed = true;
            eprintln!("{name}: {e}");
        }
    };
    record("7a. phone device revoked (C13)", drill_phone(a));
    record(
        "7b. machine revoked (C14)",
        drill_machine(a, b, &members, &logs),
    );
    record(
        "7c. forge token revoked (C15)",
        drill_forge(b, &forge, forge_image),
    );
    record(
        "8. retention (C16)",
        drill_retention(&[a, b], &members, &logs),
    );
    record(
        "6. member removal (C12)",
        drill_removal(a, b, &members, &logs),
    );

    if failed {
        eprintln!("{}", logs());
        return Err(format!("team-e2e drills: a drill failed\n{report}"));
    }
    Ok(format!("team-e2e drills ({image})\n{report}"))
}
