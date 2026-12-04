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
            ("AGENT_OWNER".into(), self.handle.into()),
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
            v.push(("AGENT_NAME".into(), self.model.into()));
        }
        v.extend(self.extra.iter().cloned());
        v
    }

    /// The command that runs `argv` in `cwd` on this person's machine.
    fn command(&self, session: &str, cwd: &str, argv: &[&str], detach: bool) -> Command {
        let env = self.env(session);
        let docker_args = |container: &str| -> Vec<String> {
            let mut v: Vec<String> = vec!["exec".into(), if detach { "-d" } else { "-i" }.into(), "-w".into(), cwd.into()];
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
            Place::Docker(_) | Place::SshDocker(..) => self
                .command("", &h, &["sh", "-c", &line], true)
                .status(),
            Place::Local | Place::Ssh(_) => self
                .command("", &h, &["sh", "-c", &format!("nohup sh -c {} >/dev/null 2>&1 &", shq(&line))], false)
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
            .command("", "/", &["sh", "-c", &format!("kill $(cat {}) 2>/dev/null; true", shq(&pid))], false)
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
    let mk =
        |p: &'static str, h: &'static str, harness: &'static str, model: &'static str| {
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
