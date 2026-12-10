//! Fleet failover (design 45): the `fleet` section of the user config,
//! and the heartbeat each machine writes to the fleet store.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::session_view::Snapshot;

use crate::track_rules::parse_duration;

/// The `fleet` section of the user config (design 45.9).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FleetConfig {
    /// The git remote that holds the fleet store; failover is off without it.
    pub repo: Option<String>,
    /// The branch of `repo` that holds the store.
    pub branch: String,
    /// How often a machine writes its heartbeat.
    pub heartbeat: String,
    /// Heartbeat age at which a machine is severed.
    pub severed_after: String,
    /// Lease lifetime after its last renewal.
    pub lease_ttl: String,
    /// Severed time after which a failover plan is proposed.
    pub failover_after: String,
    /// Approve proposed plans without asking.
    pub auto_approve: bool,
    /// Lanes this machine runs at once; a quarter of its cores when absent.
    pub slots: Option<u32>,
    /// Free disk, in GiB, a machine needs to take a lane.
    pub min_disk_gib: u64,
}

impl Default for FleetConfig {
    fn default() -> Self {
        Self {
            repo: None,
            branch: DEFAULT_BRANCH.into(),
            heartbeat: "5m".into(),
            severed_after: "15m".into(),
            lease_ttl: "30m".into(),
            failover_after: "12h".into(),
            auto_approve: false,
            slots: None,
            min_disk_gib: 20,
        }
    }
}

/// The store's branch when the config names none.
pub const DEFAULT_BRANCH: &str = "foremain/fleet";

impl FleetConfig {
    /// The durations, in seconds, each checked to be positive; the first
    /// that is not names its key.
    pub fn durations(&self) -> Result<Durations, String> {
        let secs = |key: &str, v: &str| match parse_duration(v) {
            Some(s) if s > 0 => Ok(s),
            _ => Err(format!(
                "fleet.{key}: {v:?} is not a duration such as 90s, 15m or 12h"
            )),
        };
        Ok(Durations {
            heartbeat: secs("heartbeat", &self.heartbeat)?,
            severed_after: secs("severed_after", &self.severed_after)?,
            lease_ttl: secs("lease_ttl", &self.lease_ttl)?,
            failover_after: secs("failover_after", &self.failover_after)?,
        })
    }

    /// The branch, refused when git would not take it as a plain branch
    /// name.
    pub fn branch(&self) -> Result<&str, String> {
        let b = self.branch.as_str();
        let ok = !b.is_empty()
            && !b.starts_with(['-', '/', '.'])
            && !b.ends_with(['/', '.'])
            && !b.contains("..")
            && b.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '-' | '_' | '.'));
        if ok {
            Ok(b)
        } else {
            Err(format!("fleet.branch: {b:?} is not a plain branch name"))
        }
    }
}

/// The fleet's durations in seconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Durations {
    /// How often a heartbeat is written.
    pub heartbeat: i64,
    /// Heartbeat age at which a machine is severed.
    pub severed_after: i64,
    /// Lease lifetime after renewal.
    pub lease_ttl: i64,
    /// Severed time before a plan is proposed.
    pub failover_after: i64,
}

/// The version of [`MachineFile`].
pub const MACHINE_SCHEMA_VERSION: u32 = 1;

/// A machine's heartbeat, `machines/<machine>.json` in the fleet store
/// (`fleet-machine.v1`, design 45.3): when it was written and what
/// `foremain top --json` printed on that machine then.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct MachineFile {
    /// Always 1.
    pub schema_version: u32,
    /// The machine that wrote it; the file is named for it.
    pub machine: String,
    /// When it was written, Unix seconds.
    pub at: i64,
    /// Its sessions and resources, as `top --json` prints them.
    pub top: Snapshot,
}

/// Whether a machine is heard from (design 45.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Liveness {
    /// Its heartbeat is this many seconds old, within `severed_after`.
    Live(i64),
    /// Its heartbeat is this many seconds old, past `severed_after`.
    Severed(i64),
}

/// The liveness of a heartbeat written at `at`, at `now`.
pub fn liveness(at: i64, now: i64, severed_after: i64) -> Liveness {
    let age = (now - at).max(0);
    if age > severed_after {
        Liveness::Severed(age)
    } else {
        Liveness::Live(age)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_durations() {
        let c = FleetConfig::default();
        assert_eq!(c.branch().unwrap(), "foremain/fleet");
        let d = c.durations().unwrap();
        assert_eq!(
            (d.heartbeat, d.severed_after, d.lease_ttl, d.failover_after),
            (300, 900, 1800, 43_200)
        );
    }

    #[test]
    fn bad_values_name_their_key() {
        let c = FleetConfig {
            severed_after: "soon".into(),
            ..FleetConfig::default()
        };
        assert!(
            c.durations()
                .unwrap_err()
                .starts_with("fleet.severed_after:")
        );
        let c = FleetConfig {
            branch: "--force".into(),
            ..FleetConfig::default()
        };
        assert!(c.branch().is_err());
        let c: Result<FleetConfig, _> = serde_norway::from_str("repo: x\nbogus: 1\n");
        assert!(c.is_err());
    }

    #[test]
    fn a_machine_is_severed_past_the_threshold() {
        assert_eq!(liveness(1000, 1600, 900), Liveness::Live(600));
        assert_eq!(liveness(1000, 1900, 900), Liveness::Live(900));
        assert_eq!(liveness(1000, 1901, 900), Liveness::Severed(901));
        assert_eq!(liveness(2000, 1000, 900), Liveness::Live(0));
    }
}
