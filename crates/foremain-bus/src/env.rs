//! The environment a bus command runs in, passed explicitly so every
//! decision can be tested without touching the process environment.

use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::{Result, anyhow};
use foremain_sys::paths::{Base, Paths};

/// Environment variables, home directory and parent process of one run.
#[derive(Debug, Clone, Default)]
pub struct Env {
    vars: BTreeMap<String, String>,
    /// Parent process ID, the session fallback (`p<ppid>`).
    pub ppid: u32,
}

impl Env {
    /// The environment of this process.
    pub fn from_process() -> Env {
        Env {
            vars: std::env::vars().collect(),
            #[cfg(unix)]
            ppid: std::os::unix::process::parent_id(),
            #[cfg(not(unix))]
            ppid: 0,
        }
    }

    /// An environment from pairs, for tests and for callers that build one.
    pub fn from_pairs<I, K, V>(pairs: I) -> Env
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<String>,
        V: Into<String>,
    {
        Env {
            vars: pairs
                .into_iter()
                .map(|(k, v)| (k.into(), v.into()))
                .collect(),
            ppid: 1,
        }
    }

    /// Set one variable; an empty value counts as unset.
    pub fn set(&mut self, key: &str, val: &str) {
        self.vars.insert(key.into(), val.into());
    }

    /// A variable's value, `None` when unset or empty.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.vars
            .get(key)
            .map(String::as_str)
            .filter(|v| !v.is_empty())
    }

    /// The first of `keys` that is set.
    pub fn first(&self, keys: &[&str]) -> Option<&str> {
        keys.iter().find_map(|k| self.get(k))
    }

    /// An integer knob, `def` when unset or not a number.
    pub fn int(&self, keys: &[&str], def: i64) -> i64 {
        self.first(keys)
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or(def)
    }

    /// `$HOME`.
    pub fn home(&self) -> Result<PathBuf> {
        self.get("HOME")
            .map(PathBuf::from)
            .ok_or_else(|| anyhow!("HOME is not set; set it to your home directory"))
    }

    /// The XDG base directories of this environment, resolved by
    /// `foremain_sys::paths` (a relative value is ignored, as the XDG rules
    /// say).
    pub fn paths(&self) -> Paths {
        Paths::from_lookup(|k| self.get(k).map(String::from))
    }

    fn bus_dir(&self, base: Base) -> Result<PathBuf> {
        self.paths()
            .app(base, crate::BUS_DIR)
            .map_err(|e| anyhow!("{e}"))
    }

    /// `${XDG_STATE_HOME:-~/.local/state}/agent-bus`: bus files and cursors.
    pub fn state_dir(&self) -> Result<PathBuf> {
        self.bus_dir(Base::State)
    }

    /// `${XDG_CONFIG_HOME:-~/.config}/agent-bus`: `config.yaml`, `abusd.json`,
    /// `trust.json`, keys.
    pub fn config_dir(&self) -> Result<PathBuf> {
        self.bus_dir(Base::Config)
    }
}
