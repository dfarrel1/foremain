//! Where phase 6 reads and writes, and the process facts it probes. Every
//! path and fact comes through [`Ctx`], so tests run against a fixture home
//! with a fixed clock and a fake process table.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use foremain_bus::Env;
use serde::Deserialize;

use crate::hook::state;

/// Process facts: which pids live, their CPU and memory, command lines.
pub trait Probe {
    /// The process exists.
    fn alive(&self, pid: i64) -> bool;
    /// CPU percent and resident bytes per pid.
    fn stats(&self) -> BTreeMap<i64, (f64, u64)>;
    /// Every process's command line, one per line.
    fn command_lines(&self) -> String;
    /// `claude agents --json`, when asked for and available.
    fn claude_agents(&self) -> Option<String>;
    /// When this computer last started, Unix milliseconds, when known.
    fn booted_ms(&self) -> Option<i64> {
        None
    }
}

/// When this computer last started, Unix milliseconds: `/proc/uptime` on
/// Linux, `sysctl kern.boottime` on macOS.
pub fn booted_ms() -> Option<i64> {
    if let Ok(t) = std::fs::read_to_string("/proc/uptime") {
        let up: f64 = t.split_whitespace().next()?.parse().ok()?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_millis();
        #[allow(clippy::cast_possible_truncation)]
        return Some(i64::try_from(now).ok()? - (up * 1000.0) as i64);
    }
    if let foremain_git::Outcome::Success(o) =
        foremain_git::run("sysctl", ["-n", "kern.boottime"], None, PROBE_TIMEOUT)
    {
        // `{ sec = 1764849600, usec = 0 } Thu Dec  4 ...`
        let sec: i64 = o
            .stdout
            .split("sec = ")
            .nth(1)?
            .split(',')
            .next()?
            .trim()
            .parse()
            .ok()?;
        return Some(sec * 1000);
    }
    None
}

/// The real process table.
#[derive(Debug, Default)]
pub struct System;

const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

impl Probe for System {
    fn alive(&self, pid: i64) -> bool {
        crate::tools::procs_pid_alive(pid)
    }

    fn booted_ms(&self) -> Option<i64> {
        booted_ms()
    }

    fn stats(&self) -> BTreeMap<i64, (f64, u64)> {
        let mut out = BTreeMap::new();
        if let foremain_git::Outcome::Success(o) =
            foremain_git::run("ps", ["-axo", "pid=,pcpu=,rss="], None, PROBE_TIMEOUT)
        {
            for l in o.stdout.lines() {
                let p: Vec<&str> = l.split_whitespace().collect();
                if let [pid, cpu, rss] = p[..]
                    && let (Ok(pid), Ok(cpu), Ok(rss)) =
                        (pid.parse(), cpu.parse(), rss.parse::<u64>())
                {
                    out.insert(pid, (cpu, rss * 1024));
                }
            }
        }
        out
    }

    fn command_lines(&self) -> String {
        match foremain_git::run("ps", ["-axww", "-o", "command="], None, PROBE_TIMEOUT) {
            foremain_git::Outcome::Success(o) => o.stdout,
            _ => String::new(),
        }
    }

    fn claude_agents(&self) -> Option<String> {
        match foremain_git::run("claude", ["agents", "--json"], None, PROBE_TIMEOUT) {
            foremain_git::Outcome::Success(o) => Some(o.stdout),
            _ => None,
        }
    }
}

/// The `sessions:` section of `${XDG_CONFIG_HOME}/foremain/config.yaml`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct SessionsConfig {
    /// Other computers whose sessions `top` reads over SSH.
    pub machines: Vec<String>,
    /// Extra Claude Code config directories (one per account) the accounts
    /// view reads, besides `~/.claude` and `CLAUDE_CONFIG_DIR`.
    pub claude_config_dirs: Vec<String>,
    /// The command run on another computer: one string for every computer
    /// or a map from computer to command; `foremain top --json` when unset.
    /// Any command that prints a `top --json` snapshot is a row source, so a
    /// host with no sessions (a cloud job runner) shows its jobs through
    /// `foremain top --json --queue <dir> --machine <name>` run elsewhere.
    pub remote_cmd: Option<RemoteCmd>,
    /// SSH names per computer, tried in order, the last one that worked
    /// first: `{host-b: [host-b, host-b-vpn]}`. A computer with no
    /// entry is reached by its own name.
    pub routes: BTreeMap<String, Vec<String>>,
    /// Read account usage (`claude -p /usage` per account, at most every 10
    /// minutes, in the background). Off with `false` or `FOREMAIN_ACCOUNTS=off`.
    pub accounts: Option<bool>,
    /// `iterm`, `wezterm` or `tmux`.
    pub terminal: Option<String>,
    /// The bus `sessions publish` posts to and `top` reads other computers from.
    pub bus: Option<String>,
    /// Put prompt and reply text in published summaries.
    pub publish_text: bool,
    /// Also read `claude agents --json` (starts a `claude` process per refresh).
    pub claude_agents: bool,
    /// The harness Overwatch runs in.
    pub overwatch_harness: Option<String>,
    /// Overwatch's working directory.
    pub overwatch_dir: Option<String>,
    /// The keeper runs `sessions restore` once after each boot (design 36.3).
    pub restore_at_boot: bool,
}

/// `sessions.remote_cmd`: one command, or one per computer.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum RemoteCmd {
    /// The same command everywhere.
    One(String),
    /// A command per computer; a computer not listed gets the default.
    PerHost(BTreeMap<String, String>),
}

/// What `top` runs on another computer when nothing is configured.
pub const DEFAULT_REMOTE_CMD: &str = "foremain top --json";

impl SessionsConfig {
    /// The command whose output lists `host`'s rows.
    pub fn remote_cmd_for(&self, host: &str) -> String {
        match &self.remote_cmd {
            Some(RemoteCmd::One(c)) if !c.trim().is_empty() => c.clone(),
            Some(RemoteCmd::PerHost(m)) => m
                .get(host)
                .filter(|c| !c.trim().is_empty())
                .cloned()
                .unwrap_or_else(|| DEFAULT_REMOTE_CMD.into()),
            _ => DEFAULT_REMOTE_CMD.into(),
        }
    }

    /// The SSH names for `host`, in order.
    pub fn routes_for(&self, host: &str) -> Vec<String> {
        match self.routes.get(host).filter(|r| !r.is_empty()) {
            Some(r) => r.clone(),
            None => vec![host.to_owned()],
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct UserConfig {
    sessions: SessionsConfig,
}

/// Everything a phase 6 command reads from its surroundings.
pub struct Ctx {
    /// Home directory.
    pub home: PathBuf,
    /// `${XDG_STATE_HOME}/foremain`.
    pub state: PathBuf,
    /// The environment (for the bus and identity).
    pub env: Env,
    /// Now, Unix seconds.
    pub now: i64,
    /// This computer's name.
    pub machine: String,
    /// The user config's `sessions:` section, with today's lens config as a
    /// fallback for machines, the remote command and the bus.
    pub config: SessionsConfig,
    /// Process facts.
    pub probe: Box<dyn Probe>,
}

impl std::fmt::Debug for Ctx {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Ctx")
            .field("home", &self.home)
            .field("state", &self.state)
            .field("now", &self.now)
            .field("machine", &self.machine)
            .finish_non_exhaustive()
    }
}

/// Seconds since the epoch.
pub fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

/// Load the user config, then fill gaps from today's lens config
/// (`~/.claude/lens/config.json`: `machines`, `remote_cmd`, `routes`, `bus`,
/// `accounts`).
pub fn load_config(config_dir: &Path, home: &Path) -> Result<SessionsConfig, String> {
    let p = config_dir.join("foremain/config.yaml");
    let mut c = match std::fs::read_to_string(&p) {
        Ok(t) => {
            serde_norway::from_str::<UserConfig>(&t)
                .map_err(|e| format!("{}: {e}", p.display()))?
                .sessions
        }
        Err(_) => SessionsConfig::default(),
    };
    if let Ok(t) = std::fs::read_to_string(home.join(".claude/lens/config.json"))
        && let Ok(v) = serde_json::from_str::<serde_json::Value>(&t)
    {
        if c.machines.is_empty()
            && let Some(m) = v.get("machines").and_then(|m| m.as_array())
        {
            c.machines = m
                .iter()
                .filter_map(|x| x.as_str().map(str::to_owned))
                .collect();
        }
        if c.remote_cmd.is_none() {
            c.remote_cmd = v
                .get("remote_cmd")
                .and_then(|x| serde_json::from_value::<RemoteCmd>(x.clone()).ok());
        }
        if c.routes.is_empty()
            && let Some(r) = v.get("routes")
        {
            c.routes = serde_json::from_value(r.clone()).unwrap_or_default();
        }
        if c.accounts.is_none() {
            c.accounts = v.get("accounts").and_then(serde_json::Value::as_bool);
        }
        if c.bus.is_none() {
            c.bus = v.get("bus").and_then(|x| x.as_str()).map(str::to_owned);
        }
    }
    Ok(c)
}

impl Ctx {
    /// The process's own surroundings.
    pub fn from_process() -> Result<Ctx, String> {
        let env = Env::from_process();
        let home = env.home().map_err(|e| format!("{e}\nfix: set HOME"))?;
        let state = state::state_dir_in(|k| env.get(k).map(str::to_owned))
            .ok_or("no state directory: set HOME or XDG_STATE_HOME to an absolute path")?;
        let config_dir = env
            .get("XDG_CONFIG_HOME")
            .filter(|s| s.starts_with('/'))
            .map_or_else(|| home.join(".config"), PathBuf::from);
        let config = load_config(&config_dir, &home)?;
        let machine = machine_name(&env);
        Ok(Ctx {
            home,
            state,
            env,
            now: unix_now(),
            machine,
            config,
            probe: Box::new(System),
        })
    }

    /// `~/.claude`.
    pub fn claude(&self) -> PathBuf {
        self.home.join(".claude")
    }

    /// Every Claude Code config directory with its account name: `~/.claude`
    /// (`default`), each `~/.claude-acct-<name>` (`<name>`), then
    /// `CLAUDE_CONFIG_DIR` and `sessions.claude_config_dirs` (named by their
    /// folder). One entry per real directory.
    pub fn claude_dirs(&self) -> Vec<(String, PathBuf)> {
        let mut v = vec![("default".to_owned(), self.claude())];
        if let Ok(rd) = std::fs::read_dir(&self.home) {
            let mut acct: Vec<(String, PathBuf)> = rd
                .flatten()
                .filter_map(|e| {
                    let n = e
                        .file_name()
                        .to_str()?
                        .strip_prefix(".claude-acct-")?
                        .to_owned();
                    (!n.is_empty() && e.path().is_dir()).then(|| (n, e.path()))
                })
                .collect();
            acct.sort();
            v.extend(acct);
        }
        let extra = self
            .env
            .get("CLAUDE_CONFIG_DIR")
            .map(str::to_owned)
            .into_iter()
            .chain(self.config.claude_config_dirs.iter().cloned());
        for d in extra {
            let p = PathBuf::from(&d);
            let name = p
                .file_name()
                .and_then(|n| n.to_str())
                .map_or_else(String::new, |n| {
                    n.strip_prefix(".claude-acct-").unwrap_or(n).to_owned()
                });
            v.push((name, p));
        }
        let mut seen = BTreeSet::new();
        v.retain(|(_, p)| {
            p.is_dir() && seen.insert(std::fs::canonicalize(p).unwrap_or_else(|_| p.clone()))
        });
        v
    }

    /// Account usage is read: `sessions.accounts` is not `false` and
    /// `FOREMAIN_ACCOUNTS` is not `off`.
    pub fn accounts_on(&self) -> bool {
        self.config.accounts != Some(false)
            && !matches!(
                self.env
                    .get("FOREMAIN_ACCOUNTS")
                    .map(str::to_ascii_lowercase)
                    .as_deref(),
                Some("off" | "0" | "false" | "no")
            )
    }

    /// pi's agent directory: `PI_CODING_AGENT_DIR`, else `~/.pi/agent`.
    pub fn pi(&self) -> PathBuf {
        self.env
            .get("PI_CODING_AGENT_DIR")
            .filter(|s| s.starts_with('/'))
            .map_or_else(|| self.home.join(".pi/agent"), PathBuf::from)
    }

    /// Codex's home: `CODEX_HOME`, else `~/.codex`.
    pub fn codex(&self) -> PathBuf {
        self.env
            .get("CODEX_HOME")
            .filter(|s| s.starts_with('/'))
            .map_or_else(|| self.home.join(".codex"), PathBuf::from)
    }

    /// foremAIn's session registry.
    pub fn registry(&self) -> PathBuf {
        self.state.join("sessions")
    }

    /// The asks directory.
    pub fn asks(&self) -> PathBuf {
        self.state.join("asks")
    }

    /// Keeper and Overwatch state.
    pub fn keeper_dir(&self) -> PathBuf {
        self.state.join("sessions/keeper")
    }

    /// Launcher scripts.
    pub fn launch_dir(&self) -> PathBuf {
        self.state.join("sessions/launch")
    }

    /// foremAIn's tab names file.
    pub fn tab_names_path(&self) -> PathBuf {
        self.state.join("sessions/tab-names.json")
    }

    /// Tab names: today's file, then foremAIn's, the later winning.
    pub fn tab_names(&self) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        for p in [
            self.claude().join("session-recover/tab-names.json"),
            self.tab_names_path(),
        ] {
            if let Ok(t) = std::fs::read_to_string(&p)
                && let Ok(m) = serde_json::from_str::<BTreeMap<String, String>>(&t)
            {
                out.extend(m);
            }
        }
        out
    }

    /// Record a tab name.
    pub fn remember_name(&self, sid: &str, name: &str) -> std::io::Result<()> {
        let p = self.tab_names_path();
        let mut m: BTreeMap<String, String> = std::fs::read_to_string(&p)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        m.insert(sid.to_owned(), name.to_owned());
        let mut text = serde_json::to_vec_pretty(&m).map_err(std::io::Error::other)?;
        text.push(b'\n');
        state::write_private(&p, &text)
    }

    /// Session ids named on running command lines (`--resume <id>`,
    /// `resume <id>`).
    pub fn resumed_ids(&self) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        for line in self.probe.command_lines().lines() {
            let words: Vec<&str> = line.split_whitespace().collect();
            for w in words.windows(2) {
                if matches!(w[0], "--resume" | "resume" | "-r") {
                    out.insert(w[1].to_owned());
                }
            }
            for w in &words {
                if let Some(id) = w.strip_prefix("--resume=") {
                    out.insert(id.to_owned());
                }
            }
        }
        out
    }
}

/// This computer's name: `machine:` in the bus config, else the short host
/// name (as today's tools do).
pub fn machine_name(env: &Env) -> String {
    if let Ok(dir) = env.config_dir()
        && let Some(m) = foremain_bus::location::read_flat_key(&dir.join("config.yaml"), "machine")
        && !m.is_empty()
    {
        return m;
    }
    let h = gethostname::gethostname().to_string_lossy().into_owned();
    h.split('.').next().unwrap_or("").to_owned()
}
