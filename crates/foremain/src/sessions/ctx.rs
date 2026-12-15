//! Where phase 6 reads and writes, and the process facts it probes. Every
//! path and fact comes through [`Ctx`], so tests run against a fixture home
//! with a fixed clock and a fake process table.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use foremain_adapters::{Harness, TranscriptRoots};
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
    /// The process's `CLAUDE_CONFIG_DIR`: `Some("")` when its environment
    /// was read and the variable is unset or empty, `None` when the
    /// environment cannot be read.
    fn config_dir(&self, pid: i64) -> Option<String>;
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

    #[cfg(target_os = "linux")]
    fn config_dir(&self, pid: i64) -> Option<String> {
        let environ = std::fs::read(format!("/proc/{pid}/environ")).ok()?;
        Some(config_dir_in(&environ))
    }

    #[cfg(not(target_os = "linux"))]
    fn config_dir(&self, _pid: i64) -> Option<String> {
        None
    }
}

/// `CLAUDE_CONFIG_DIR` in a NUL-separated environment block
/// (`/proc/<pid>/environ`); empty when unset.
pub fn config_dir_in(environ: &[u8]) -> String {
    environ
        .split(|b| *b == 0)
        .find_map(|kv| kv.strip_prefix(b"CLAUDE_CONFIG_DIR="))
        .map_or_default(|v| String::from_utf8_lossy(v).into_owned())
}

/// The account name of a Claude Code config directory: `default` for
/// `~/.claude`, `<name>` for `.claude-acct-<name>`, otherwise the
/// directory's own name.
pub fn account_name(dir: &Path, home: &Path) -> String {
    let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    if canon(dir) == canon(&home.join(".claude")) {
        return "default".to_owned();
    }
    let n = dir.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    n.strip_prefix(".claude-acct-")
        .filter(|a| !a.is_empty())
        .unwrap_or(n)
        .to_owned()
}

/// The `sessions:` section of `${XDG_CONFIG_HOME}/foremain/config.yaml`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
#[allow(clippy::struct_excessive_bools)]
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
    /// The keeper checkpoints and pushes each ledger session's work every
    /// 15 minutes (design 36.4).
    pub checkpoint: bool,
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
    /// The user config, read at most once.
    pub user_config: std::sync::OnceLock<crate::user_config::Loaded>,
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
    foremain_sys::clock::unix_secs()
}

/// The `sessions` section of the user config.
pub fn load_config(user: &crate::user_config::Loaded) -> Result<SessionsConfig, String> {
    let path = || {
        user.path
            .as_deref()
            .map_or_else(|| "config.yaml".into(), Path::to_string_lossy)
            .into_owned()
    };
    user.required()?
        .parse_section::<SessionsConfig>("sessions")
        .map(Option::unwrap_or_default)
        .map_err(|e| format!("{}: {e}", path()))
}

impl Ctx {
    /// The unit that runs `bin` as `svc` on this computer (launchd when
    /// `macos`, else systemd), writing standard error to `log`. Fails when
    /// there is no config directory (neither `XDG_CONFIG_HOME` nor `HOME` is
    /// an absolute path).
    pub fn service_unit(
        &self,
        svc: &foremain_sys::service::Service,
        macos: bool,
        bin: &Path,
        uid: u32,
        log: PathBuf,
    ) -> Result<foremain_sys::service::Unit, String> {
        use foremain_sys::service::{Manager, Place};
        let paths = self.env.paths();
        let config = paths
            .base(foremain_sys::paths::Base::Config)
            .map_err(|e| e.to_string())?;
        let uid = uid.to_string();
        Ok(foremain_sys::service::unit(
            svc,
            if macos {
                Manager::Launchd
            } else {
                Manager::Systemd
            },
            bin,
            log,
            &Place {
                home: &self.home,
                config,
                uid: &uid,
            },
            |k| self.env.get(k).map(str::to_owned),
        ))
    }

    /// The process's own surroundings.
    pub fn from_process() -> Result<Ctx, String> {
        Ctx::from_sys(&foremain_sys::ctx::Ctx::from_process())
    }

    /// The surroundings a command was given, sharing its user config.
    pub fn from_repo(c: &crate::repo::Ctx) -> Result<Ctx, String> {
        Ctx::with_user_config(&c.sys(), c.user_config().clone())
    }

    /// A command's surroundings as `foremain_sys` reads them.
    pub fn from_sys(sys: &foremain_sys::ctx::Ctx) -> Result<Ctx, String> {
        Ctx::with_user_config(sys, crate::user_config::load(&sys.vars))
    }

    /// The process's surroundings for a hook step: a user config that does
    /// not parse is read as the empty config. The hook logs the file once
    /// per run itself.
    pub fn for_hook() -> Result<Ctx, String> {
        let sys = foremain_sys::ctx::Ctx::from_process();
        let user = crate::user_config::load(&sys.vars);
        Ctx::with_user_config(&sys, user.defaulted())
    }

    /// The process's surroundings for one pass of a service or a
    /// long-running loop: a user config that does not parse is read as the
    /// empty config, and `log` gets one line naming the file and the error
    /// when this process has not logged that error yet. A service keeps
    /// running on the defaults; exiting would stop the unit.
    pub fn for_service(log: impl FnOnce(&str)) -> Result<Ctx, String> {
        static LOGGED: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
        let sys = foremain_sys::ctx::Ctx::from_process();
        let user = crate::user_config::load(&sys.vars);
        let broken = user.broken().map(str::to_owned);
        {
            let mut logged = LOGGED
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(e) = broken.as_deref().filter(|e| logged.as_deref() != Some(*e)) {
                log(&format!("{e}; using the defaults until the file is fixed"));
            }
            *logged = broken;
        }
        Ctx::with_user_config(&sys, user.defaulted())
    }

    fn with_user_config(
        sys: &foremain_sys::ctx::Ctx,
        user: crate::user_config::Loaded,
    ) -> Result<Ctx, String> {
        let env = Env::from_ctx(sys);
        let home = env.home().map_err(|e| format!("{e}\nfix: set HOME"))?;
        let state = state::state_dir_in(|k| env.get(k).map(str::to_owned))
            .ok_or("no state directory: set HOME or XDG_STATE_HOME to an absolute path")?;
        let config = load_config(&user)?;
        let machine = machine_name(&env);
        Ok(Ctx {
            home,
            state,
            env,
            now: sys.now,
            machine,
            config,
            probe: Box::new(System),
            user_config: user.into(),
        })
    }

    /// The user config, read once per command.
    pub fn user_config(&self) -> &crate::user_config::Loaded {
        self.user_config
            .get_or_init(|| crate::user_config::load(self.env.vars()))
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
        let mut dirs = vec![self.claude()];
        if let Ok(rd) = std::fs::read_dir(&self.home) {
            let mut acct: Vec<PathBuf> = rd
                .flatten()
                .filter(|e| {
                    e.file_name()
                        .to_str()
                        .and_then(|n| n.strip_prefix(".claude-acct-"))
                        .is_some_and(|n| !n.is_empty())
                        && e.path().is_dir()
                })
                .map(|e| e.path())
                .collect();
            acct.sort();
            dirs.extend(acct);
        }
        dirs.extend(
            self.env
                .get("CLAUDE_CONFIG_DIR")
                .map(str::to_owned)
                .into_iter()
                .chain(self.config.claude_config_dirs.iter().cloned())
                .map(PathBuf::from),
        );
        let mut seen = BTreeSet::new();
        dirs.into_iter()
            .filter(|p| {
                p.is_dir() && seen.insert(std::fs::canonicalize(p).unwrap_or_else(|_| p.clone()))
            })
            .map(|p| (account_name(&p, &self.home), p))
            .collect()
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

    /// `var` when it holds an absolute path, else `under_home` under the
    /// home directory.
    fn own_dir(&self, var: &str, under_home: &str) -> PathBuf {
        self.env
            .get(var)
            .filter(|s| s.starts_with('/'))
            .map_or_else(|| self.home.join(under_home), PathBuf::from)
    }

    /// pi's agent directory: `PI_CODING_AGENT_DIR`, else `~/.pi/agent`.
    pub fn pi(&self) -> PathBuf {
        self.own_dir("PI_CODING_AGENT_DIR", ".pi/agent")
    }

    /// Codex's home: `CODEX_HOME`, else `~/.codex`.
    pub fn codex(&self) -> PathBuf {
        self.own_dir("CODEX_HOME", ".codex")
    }

    /// The configuration directories foremAIn reads `h`'s session files
    /// under, as its spec's [`TranscriptRoots`] says: every Claude Code
    /// account's ([`Self::claude_dirs`]) or the harness's own directory;
    /// none for a harness it has no reader for.
    pub fn transcript_config_dirs(&self, h: Harness) -> Vec<PathBuf> {
        match foremain_adapters::spec(h).transcript_dir.map(|t| t.roots) {
            Some(TranscriptRoots::ClaudeAccounts) => {
                self.claude_dirs().into_iter().map(|(_, d)| d).collect()
            }
            Some(TranscriptRoots::Own(c)) => vec![self.own_dir(c.var, c.under_home)],
            None => Vec::new(),
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(home: &Path, vars: &[(&str, &str)]) -> Ctx {
        Ctx {
            home: home.to_path_buf(),
            state: home.join("state"),
            env: Env::from_pairs(vars.iter().copied()),
            now: 0,
            machine: "host-a".into(),
            config: SessionsConfig::default(),
            probe: Box::new(System),
            user_config: std::sync::OnceLock::new(),
        }
    }

    #[test]
    fn transcript_config_dirs_follow_each_spec() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        std::fs::create_dir_all(home.join(".claude")).unwrap();
        std::fs::create_dir_all(home.join(".claude-acct-b")).unwrap();
        for (vars, codex, pi) in [
            (
                vec![("CODEX_HOME", "/cx"), ("PI_CODING_AGENT_DIR", "/pa")],
                PathBuf::from("/cx"),
                PathBuf::from("/pa"),
            ),
            (
                vec![("CODEX_HOME", "cx"), ("PI_CODING_AGENT_DIR", "pa")],
                home.join(".codex"),
                home.join(".pi/agent"),
            ),
            (Vec::new(), home.join(".codex"), home.join(".pi/agent")),
        ] {
            let c = ctx(home, &vars);
            for h in Harness::ALL {
                let want = match h.name() {
                    "claude-code" => vec![home.join(".claude"), home.join(".claude-acct-b")],
                    "codex" => vec![codex.clone()],
                    "pi" => vec![pi.clone()],
                    _ => Vec::new(),
                };
                assert_eq!(c.transcript_config_dirs(h), want, "{h} {vars:?}");
            }
            assert_eq!((c.codex(), c.pi()), (codex, pi));
        }
    }

    #[test]
    fn a_command_reads_the_user_config_once() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let home_s = home.to_str().unwrap();
        let file = home.join(".config/foremain/config.yaml");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let days = |n: u32| std::fs::write(&file, format!("retention:\n  days: {n}\n")).unwrap();
        let fresh = || {
            crate::user_config::load(&foremain_sys::ctx::Vars::from_pairs([("HOME", home_s)]))
                .or_default()
        };

        days(7);
        let c = ctx(home, &[("HOME", home_s)]);
        let first = c.user_config();
        let seven = first.or_default();
        days(9);
        assert!(std::ptr::eq(first, c.user_config()));
        assert_eq!(c.user_config().or_default(), seven);
        assert_ne!(fresh(), seven);

        let rctx =
            crate::repo::Ctx::from_sys(foremain_sys::ctx::Ctx::from_pairs([("HOME", home_s)]));
        let nine = rctx.user_config().or_default();
        days(7);
        let s = Ctx::from_repo(&rctx).unwrap();
        assert!(std::ptr::eq(s.user_config(), s.user_config()));
        assert_eq!(s.user_config().or_default(), nine);
        assert_eq!(fresh(), seven);
    }
}
