//! `guard.build-placement` in the hook (design 30.9): reads the machine
//! roles and declared heavy commands from the user config, and the build
//! machines' last headroom from the cache the resource watch writes, then
//! lets the core decide.
//!
//! ```yaml
//! # ${XDG_CONFIG_HOME}/foremain/config.yaml
//! placement:
//!   roles:
//!     laptop: interactive
//!     build-1: build
//!   heavy:            # optional, regexes on one command segment
//!     - '^make\b'
//!   light:            # optional, the same: these always pass
//!     - '^pytest tests/unit\b'
//! ```
//!
//! No `placement.roles`, or this machine not `interactive`, or no `build`
//! machine: nothing is refused.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;

use foremain_core::command::ParsedCommand;
use foremain_core::guard::GuardContext;
use foremain_core::guard::build_placement::{self, Placement, Target, Verdict};
use regex::Regex;
use serde::{Deserialize, Serialize};

use super::HookEnv;

/// A build machine's reading is used for this long (seconds).
pub const FRESH_SECS: i64 = 30 * 60;

/// One machine's headroom in the cache (`peripheral/machines.json` under
/// the state folder), written by `foremain peripheral resources watch`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Reading {
    /// Unix seconds.
    pub at: i64,
    /// Load average over 5 minutes per core.
    pub load_per_core: f64,
    /// Free bytes on its fullest disk.
    pub disk_free: u64,
}

/// The cache file under a state folder.
pub fn cache_path(state: &Path) -> std::path::PathBuf {
    state.join("peripheral/machines.json")
}

/// The `placement` block: roles, and heavy and light patterns.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Config {
    /// Machine name to role (`interactive`, `build`), in file order.
    pub roles: Vec<(String, String)>,
    /// Declared heavy commands.
    pub heavy: Vec<String>,
    /// Declared light commands: they pass.
    pub light: Vec<String>,
}

/// Parse `placement` (and the bus's `machine:` name) from the user config
/// text.
pub fn config(user: &foremain_core::user_config::UserConfig) -> (Config, Option<String>) {
    let v = user.doc();
    let mut c = Config::default();
    if let Some(serde_norway::Value::Mapping(m)) = v.get("placement").and_then(|p| p.get("roles")) {
        for (k, r) in m {
            if let (Some(k), Some(r)) = (k.as_str(), r.as_str()) {
                c.roles.push((k.to_owned(), r.trim().to_ascii_lowercase()));
            }
        }
    }
    let patterns = |key: &str| -> Vec<String> {
        match v.get("placement").and_then(|p| p.get(key)) {
            Some(serde_norway::Value::Sequence(s)) => s
                .iter()
                .filter_map(|x| x.as_str().map(str::to_owned))
                .collect(),
            _ => Vec::new(),
        }
    };
    c.heavy = patterns("heavy");
    c.light = patterns("light");
    let machine = v.get("machine").and_then(|m| m.as_str()).map(str::to_owned);
    (c, machine)
}

/// The patterns that parse.
fn regexes(patterns: &[String]) -> Vec<Regex> {
    patterns.iter().filter_map(|p| Regex::new(p).ok()).collect()
}

/// How much of a script is read for its imports.
const SCRIPT_BYTES: u64 = 64 * 1024;

/// The start of a script, for the imports at its top. Only a regular file is
/// opened, so a pipe cannot hold the hook.
fn script_start(path: &str) -> Option<String> {
    if !std::fs::metadata(path).ok()?.is_file() {
        return None;
    }
    let mut text = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(SCRIPT_BYTES)
        .read_to_end(&mut text)
        .ok()?;
    Some(String::from_utf8_lossy(&text).into_owned())
}

/// What the core needs, for `machine` at `now`.
pub fn placement(
    c: &Config,
    machine: &str,
    cache: &BTreeMap<String, Reading>,
    now: i64,
) -> Placement {
    let interactive = c
        .roles
        .iter()
        .any(|(m, r)| m == machine && r == "interactive");
    let targets = c
        .roles
        .iter()
        .filter(|(m, r)| r == "build" && m != machine)
        .map(|(m, _)| {
            let fresh = cache.get(m).filter(|x| now - x.at < FRESH_SECS);
            Target {
                machine: m.clone(),
                load_per_core: fresh.map(|x| x.load_per_core),
                disk_free: fresh.map(|x| x.disk_free),
                age_min: fresh.map(|x| (now - x.at) / 60),
            }
        })
        .collect();
    Placement {
        machine: machine.to_owned(),
        interactive,
        heavy: regexes(&c.heavy),
        light: regexes(&c.light),
        targets,
    }
}

/// Decide a shell call.
pub(super) fn check(
    env: &HookEnv,
    command: &str,
    parsed: &ParsedCommand,
    ctx: &GuardContext,
) -> Verdict {
    let (c, named) = config(env.user_config());
    if c.roles.is_empty() {
        return Verdict::default();
    }
    let machine = named.unwrap_or_else(|| {
        let h = gethostname::gethostname().to_string_lossy().into_owned();
        h.split('.').next().unwrap_or("").to_owned()
    });
    let cache: BTreeMap<String, Reading> = env
        .state_dir()
        .and_then(|s| std::fs::read(cache_path(&s)).ok())
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let now = foremain_sys::clock::unix_secs();
    build_placement::check(
        command,
        parsed,
        &placement(&c, &machine, &cache, now),
        ctx,
        &script_start,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use foremain_core::user_config::UserConfig;

    const CFG: &str = "machine: laptop\nplacement:\n  roles:\n    laptop: interactive\n    build-1: build\n    spare: build\n  heavy:\n    - '^make\\b'\n  light:\n    - '^pytest unit'\n";

    #[test]
    fn the_config_names_roles_in_order_and_the_cache_ranks_build_machines() {
        let (c, m) = config(&UserConfig::parse(CFG).unwrap());
        assert_eq!(m.as_deref(), Some("laptop"));
        assert_eq!(c.heavy, ["^make\\b"]);
        assert_eq!(c.light, ["^pytest unit"]);
        let mut cache = BTreeMap::new();
        cache.insert(
            "build-1".to_owned(),
            Reading {
                at: 1000,
                load_per_core: 0.1,
                disk_free: 9,
            },
        );
        cache.insert(
            "spare".to_owned(),
            Reading {
                at: 1000 - FRESH_SECS - 1,
                load_per_core: 0.0,
                disk_free: 9,
            },
        );
        let p = placement(&c, "laptop", &cache, 1000);
        assert!(p.interactive);
        let names: Vec<&str> = p.ranked().iter().map(|t| t.machine.as_str()).collect();
        assert_eq!(
            names,
            ["build-1", "spare"],
            "a stale reading counts as none"
        );
        assert!(!placement(&c, "build-1", &cache, 1000).interactive);
        assert_eq!(
            config(&UserConfig::parse("sessions: {}\n").unwrap())
                .0
                .roles
                .len(),
            0
        );
    }
}
