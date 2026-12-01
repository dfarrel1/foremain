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
}

/// The real process table.
#[derive(Debug, Default)]
pub struct System;

const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

impl Probe for System {
    fn alive(&self, pid: i64) -> bool {
        crate::tools::procs_pid_alive(pid)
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
    /// The command run on another computer; `foremain top --json` when unset.
    pub remote_cmd: Option<String>,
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
/// (`~/.claude/lens/config.json`: `machines`, `remote_cmd`, `bus`).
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
                .and_then(|x| x.as_str())
                .map(str::to_owned);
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
