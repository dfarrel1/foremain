//! The environment a bus command runs in, passed explicitly so every
//! decision can be tested without touching the process environment.

use std::path::PathBuf;

use anyhow::{Result, anyhow};
use foremain_sys::ctx::Vars;
use foremain_sys::paths::{Base, Paths};

/// Environment variables, home directory and parent process of one run.
#[derive(Debug, Clone, Default)]
pub struct Env {
    vars: Vars,
    /// Parent process ID, the session fallback (`p<ppid>`).
    pub ppid: u32,
}

impl Env {
    /// The environment of this process.
    pub fn from_process() -> Env {
        Env::from_ctx(&foremain_sys::ctx::Ctx::from_process())
    }

    /// The environment of a command's surroundings.
    pub fn from_ctx(ctx: &foremain_sys::ctx::Ctx) -> Env {
        Env {
            vars: ctx.vars.clone(),
            ppid: ctx.ppid,
        }
    }

    /// These variables, with parent process 1.
    pub fn from_vars(vars: &Vars) -> Env {
        Env {
            vars: vars.clone(),
            ppid: 1,
        }
    }

    /// The variables.
    pub fn vars(&self) -> &Vars {
        &self.vars
    }

    /// An environment from pairs, for tests and for callers that build one.
    pub fn from_pairs<I, K, V>(pairs: I) -> Env
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<String>,
        V: Into<String>,
    {
        Env {
            vars: Vars::from_pairs(pairs),
            ppid: 1,
        }
    }

    /// Set one variable; an empty value counts as unset.
    pub fn set(&mut self, key: &str, val: &str) {
        self.vars.set(key, val);
    }

    /// A variable's value, `None` when unset or empty.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.vars.get(key)
    }

    /// The first of `keys` that is set.
    pub fn first(&self, keys: &[&str]) -> Option<&str> {
        self.vars.first(keys)
    }

    /// An integer knob, `def` when unset or not a number.
    pub fn int(&self, keys: &[&str], def: i64) -> i64 {
        self.vars.int(keys, def)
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
        self.vars.paths()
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
