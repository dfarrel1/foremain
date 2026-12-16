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

/// The version of [`Lease`].
pub const LEASE_SCHEMA_VERSION: u32 = 1;

/// A lane's lease, `lanes/<lane>/lease.yaml` in the fleet store
/// (`fleet-lease.v1`, design 45.4): which machine may work the lane.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Lease {
    /// Always 1.
    pub schema_version: u32,
    /// The lane.
    pub lane: String,
    /// Its repository: a remote URL or `owner/name`; empty when the lane
    /// names none.
    #[serde(default)]
    pub repo: String,
    /// The machine that holds it.
    pub owner: String,
    /// The session carrying it, when one runs: its session id, or its tab
    /// name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// The pull requests the lane works on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prs: Vec<u64>,
    /// The branches the lane works on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub branches: Vec<String>,
    /// 1 when first taken; one more on each transfer.
    pub generation: u64,
    /// When the current owner took it (RFC 3339, UTC).
    pub taken_at: String,
    /// When it was last renewed.
    pub renewed_at: String,
    /// `renewed_at` plus `fleet.lease_ttl`.
    pub expires_at: String,
    /// The previous owner, after a transfer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moved_from: Option<String>,
    /// The failover move that transferred it.
    #[serde(default, rename = "move", skip_serializing_if = "Option::is_none")]
    pub move_id: Option<String>,
}

/// What a take asks for besides the lane.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TakeRequest {
    /// The repository, when given.
    pub repo: Option<String>,
    /// The session carrying the lane, when given.
    pub session: Option<String>,
    /// Pull requests to add to the lease.
    pub prs: Vec<u64>,
    /// Branches to add to the lease.
    pub branches: Vec<String>,
}

/// How a take went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Taken {
    /// The lane had no lease.
    New,
    /// This machine held it already; renewed.
    Renewed,
    /// Another machine's lease had expired; the generation went up.
    FromExpired,
}

/// True when `name` can name a lane's directory in the store.
pub fn lane_name_ok(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 100
        && !name.starts_with(['.', '-'])
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

impl Lease {
    /// The expiry as Unix seconds; an unreadable time counts as expired.
    pub fn expires(&self) -> i64 {
        crate::time::parse_utc_seconds(&self.expires_at).unwrap_or(i64::MIN)
    }

    /// True when the lease has expired at `now`.
    pub fn expired(&self, now: i64) -> bool {
        now >= self.expires()
    }

    /// Renew at `now` for `ttl` seconds.
    pub fn renew(&mut self, now: i64, ttl: i64) {
        self.renewed_at = crate::time::utc_seconds(now);
        self.expires_at = crate::time::utc_seconds(now.saturating_add(ttl));
    }

    /// Hand the lease to `to`, as a failover move does (design 45.5).
    pub fn transfer(&mut self, to: &str, move_id: Option<&str>, now: i64, ttl: i64) {
        if self.owner != to {
            self.moved_from = Some(std::mem::replace(&mut self.owner, to.to_owned()));
        }
        self.generation += 1;
        self.session = None;
        self.move_id = move_id.map(str::to_owned);
        self.taken_at = crate::time::utc_seconds(now);
        self.renew(now, ttl);
    }

    /// True when the lease lists `branch` of a repository at `remote_url`.
    pub fn lists_branch(&self, remote_url: &str, branch: &str) -> bool {
        self.branches.iter().any(|b| b == branch)
            && (self.repo.is_empty() || same_repo(&self.repo, remote_url))
    }
}

/// Take `lane` for `me` at `now` (design 45.4): a new lease when it has
/// none, a renewal when `me` holds it, a transfer when the holder's lease
/// expired. Refused, naming the holder and the expiry, while another
/// machine holds an unexpired lease.
pub fn take(
    existing: Option<&Lease>,
    me: &str,
    lane: &str,
    req: &TakeRequest,
    now: i64,
    ttl: i64,
) -> Result<(Lease, Taken), String> {
    let (mut lease, how) = match existing {
        None => {
            let at = crate::time::utc_seconds(now);
            let l = Lease {
                schema_version: LEASE_SCHEMA_VERSION,
                lane: lane.to_owned(),
                repo: String::new(),
                owner: me.to_owned(),
                session: None,
                prs: Vec::new(),
                branches: Vec::new(),
                generation: 1,
                taken_at: at.clone(),
                renewed_at: at.clone(),
                expires_at: at,
                moved_from: None,
                move_id: None,
            };
            (l, Taken::New)
        }
        Some(l) if l.owner == me => (l.clone(), Taken::Renewed),
        Some(l) if l.expired(now) => {
            let mut l = l.clone();
            l.transfer(me, None, now, ttl);
            (l, Taken::FromExpired)
        }
        Some(l) => {
            return Err(format!(
                "{} holds lane {lane} until {}\nwhy: one machine works a lane at a time, and its lease has not expired (design 45.4)\nfix: foremain lane show {lane}; ask {} to run foremain lane release {lane}, or wait for the lease to expire",
                l.owner, l.expires_at, l.owner
            ));
        }
    };
    if let Some(r) = &req.repo {
        lease.repo.clone_from(r);
    }
    if req.session.is_some() {
        lease.session.clone_from(&req.session);
    }
    for p in &req.prs {
        if !lease.prs.contains(p) {
            lease.prs.push(*p);
        }
    }
    for b in &req.branches {
        if !lease.branches.contains(b) {
            lease.branches.push(b.clone());
        }
    }
    lease.renew(now, ttl);
    Ok((lease, how))
}

/// True when two repository names point at the same repository: their
/// last two path segments (`owner/name`) match, ignoring `.git` and case.
pub fn same_repo(a: &str, b: &str) -> bool {
    let key = |s: &str| -> String {
        let s = s.trim().trim_end_matches('/');
        let s = s.strip_suffix(".git").unwrap_or(s);
        let parts: Vec<&str> = s
            .rsplit(['/', ':'])
            .filter(|p| !p.is_empty())
            .take(2)
            .collect();
        parts
            .iter()
            .rev()
            .copied()
            .collect::<Vec<_>>()
            .join("/")
            .to_ascii_lowercase()
    };
    let (ka, kb) = (key(a), key(b));
    !ka.is_empty() && ka == kb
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

    fn req() -> TakeRequest {
        TakeRequest {
            repo: Some("acme/widgets".into()),
            session: None,
            prs: vec![7],
            branches: vec!["track/x".into()],
        }
    }

    #[test]
    fn a_lane_is_taken_renewed_and_refused_while_another_holds_it() {
        let (l, how) = take(None, "host-a", "fix-x", &req(), 1_000, 1_800).unwrap();
        assert_eq!(how, Taken::New);
        assert_eq!((l.generation, l.owner.as_str()), (1, "host-a"));
        assert_eq!(l.expires(), 2_800);
        // The holder renews; lists merge without duplicates.
        let (l2, how) = take(Some(&l), "host-a", "fix-x", &req(), 2_000, 1_800).unwrap();
        assert_eq!(
            (how, l2.generation, l2.expires()),
            (Taken::Renewed, 1, 3_800)
        );
        assert_eq!(l2.branches, vec!["track/x".to_owned()]);
        // Another machine is refused before the expiry, named in the error.
        let e = take(Some(&l2), "host-b", "fix-x", &req(), 3_799, 1_800).unwrap_err();
        assert!(e.starts_with("host-a holds lane fix-x until"), "{e}");
        // At the expiry it takes it, and the generation goes up.
        let (l3, how) = take(Some(&l2), "host-b", "fix-x", &req(), 3_800, 1_800).unwrap();
        assert_eq!(how, Taken::FromExpired);
        assert_eq!(l3.owner, "host-b");
        assert_eq!(l3.generation, 2);
        assert_eq!(l3.moved_from.as_deref(), Some("host-a"));
    }

    #[test]
    fn a_lease_round_trips_as_yaml_and_refuses_unknown_keys() {
        let (l, _) = take(None, "host-a", "fix-x", &req(), 1_000, 60).unwrap();
        let text = serde_norway::to_string(&l).unwrap();
        assert!(text.contains("expires_at: 1970-01-01T00:17:40Z"), "{text}");
        assert_eq!(serde_norway::from_str::<Lease>(&text).unwrap(), l);
        assert!(serde_norway::from_str::<Lease>(&format!("{text}extra: 1\n")).is_err());
    }

    #[test]
    fn repositories_match_by_owner_and_name() {
        assert!(same_repo(
            "acme/widgets",
            "git@example.org:acme/widgets.git"
        ));
        assert!(same_repo(
            "https://example.org/acme/widgets",
            "ssh://git@example.org/Acme/widgets.git/"
        ));
        assert!(!same_repo(
            "acme/widgets",
            "git@example.org:acme/gadgets.git"
        ));
        let (l, _) = take(None, "host-a", "x", &req(), 0, 60).unwrap();
        assert!(l.lists_branch("git@example.org:acme/widgets.git", "track/x"));
        assert!(!l.lists_branch("git@example.org:acme/widgets.git", "main"));
        assert!(lane_name_ok("fix-x_2.b") && !lane_name_ok("../x") && !lane_name_ok("a/b"));
    }
}
