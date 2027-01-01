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
    /// Open a terminal tab for each lane moved here; false prepares the
    /// checkout and launcher only.
    pub launch: bool,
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
            launch: true,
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
    /// What it has room for (45.7).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capacity: Option<Capacity>,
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

/// What a machine has room for (design 45.7), carried in its heartbeat.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Capacity {
    /// Lanes it runs at once: `fleet.slots`, or a quarter of its cores.
    pub slots: u32,
    /// Lanes it holds now: its unexpired leases.
    pub lanes: u32,
    /// Free disk under its home directory, GiB; 0 when it was not read.
    pub free_disk_gib: u64,
    /// Its free disk could not be read.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub disk_unread: bool,
    /// Its headroom is critical: load, memory or disk (30.8).
    pub critical: bool,
    /// Load over 5 minutes per core.
    pub load_per_core: f64,
    /// Each harness account and its room (31.2).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub accounts: Vec<AccountRoom>,
}

/// One account's room in a heartbeat.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AccountRoom {
    /// Its short name (`default`, `<name>` of `~/.claude-acct-<name>`).
    pub name: String,
    /// The fullest limit's used percent, when read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_percent: Option<f64>,
    /// A limit is used up.
    #[serde(default)]
    pub maxed: bool,
    /// Live sessions on it.
    #[serde(default)]
    pub sessions: usize,
}

/// The default slot count: a quarter of the cores, at least one.
pub fn default_slots(cores: u32) -> u32 {
    (cores / 4).max(1)
}

impl Capacity {
    /// Free slots.
    pub fn free_slots(&self) -> u32 {
        self.slots.saturating_sub(self.lanes)
    }

    /// False when the machine read its accounts and none has room under
    /// `ceiling`: lanes started there would stop at the limit. A machine
    /// with no account's usage read stays a candidate, unless every
    /// account it lists is used up (`maxed`).
    pub fn has_account_room(&self, ceiling: f64) -> bool {
        if self.accounts.iter().all(|a| a.used_percent.is_none()) {
            return self.accounts.is_empty() || self.accounts.iter().any(|a| !a.maxed);
        }
        self.account_room(ceiling) > 0.0
    }

    /// The most room of any account under `ceiling` percent that is not
    /// maxed: 100 minus its used percent. 0 when none has room or none was
    /// read.
    pub fn account_room(&self, ceiling: f64) -> f64 {
        self.accounts
            .iter()
            .filter(|a| !a.maxed)
            .filter_map(|a| a.used_percent)
            .filter(|u| *u < ceiling)
            .map(|u| 100.0 - u)
            .fold(0.0, f64::max)
    }
}

/// Where each lane of a severed machine goes (design 45.7): one answer
/// per lane, in order, with no target when no machine is a candidate. Each
/// lane is a restart placed by the rule of design 48 among `live` (the
/// caller passes only live machines), counting `register` and the lanes
/// placed before it as pending.
pub fn place(
    lanes: &[String],
    live: &[MachineFile],
    register: &[crate::placement::Placement],
    rules: &crate::placement::Rules,
    by: &str,
    now: i64,
) -> Vec<crate::placement::Answer> {
    let asks: Vec<(String, crate::placement::Kind)> = lanes
        .iter()
        .map(|l| (l.clone(), crate::placement::Kind::Restart))
        .collect();
    crate::placement::place_all(&asks, live, register, rules, by, now)
}

/// Why a lane has no target: each machine's reason, or the answer's own
/// when no machine was heard from. `None` when it has a target.
pub fn no_room(a: &crate::placement::Answer) -> Option<String> {
    if a.to.is_some() {
        return None;
    }
    let each: Vec<String> = a
        .machines
        .iter()
        .filter_map(|s| s.why_not.as_ref().map(|w| format!("{}: {w}", s.machine)))
        .collect();
    Some(if each.is_empty() {
        a.waits
            .clone()
            .unwrap_or_else(|| "no machine is a candidate".into())
    } else {
        each.join("; ")
    })
}

/// Two `no room` reasons say the same thing: they differ only in their
/// numbers (a load, a heartbeat's age), which move at every sync.
pub fn same_reason(a: &str, b: &str) -> bool {
    let words = |s: &str| {
        s.chars()
            .filter(|c| !c.is_ascii_digit())
            .collect::<String>()
    };
    words(a) == words(b)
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
    /// [`take`] writes no lease that lists branches without a repository
    /// named by owner and name; one written before that rule matches the
    /// branch in every repository, so it refuses too much rather than too
    /// little.
    pub fn lists_branch(&self, remote_url: &str, branch: &str) -> bool {
        self.branches.iter().any(|b| b == branch)
            && (!names_owner_and_name(&self.repo) || same_repo(&self.repo, remote_url))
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
    if !lease.branches.is_empty() && lease.repo.trim().is_empty() {
        return Err(format!(
            "lane {lane} lists branches {} but names no repository\nwhy: the push and pull request refusals match a lease's branches in its repository only; a lease with none would refuse those branch names in every repository (design 45.4)\nfix: foremain lane take {lane} --repo <owner/name or remote URL>",
            lease.branches.join(", ")
        ));
    }
    if !lease.branches.is_empty() && !names_owner_and_name(&lease.repo) {
        return Err(format!(
            "lane {lane} lists branches {} in repository {:?}, which names no owner/name\nwhy: the push and pull request refusals match a remote by its owner/name; a repository without both matches no remote, so its branches would never be refused (design 45.4)\nfix: foremain lane take {lane} --repo <owner/name or remote URL>",
            lease.branches.join(", "),
            lease.repo
        ));
    }
    lease.renew(now, ttl);
    Ok((lease, how))
}

/// The `owner/name` a repository name or remote URL ends in: the last two
/// segments of its path, without `.git`, lowercased. The path of a URL is
/// what follows its host (`https://host/owner/name`,
/// `ssh://git@host:22/owner/name`), and of an scp-style remote what follows
/// the colon after the host (`git@host:owner/name`, `git@[::1]:owner/name`),
/// so a host is never read as an owner.
/// Fewer segments give fewer.
fn repo_key(s: &str) -> Vec<String> {
    let s = s.trim();
    let path = if let Some((_, rest)) = s.split_once("://") {
        rest.split_once('/').map_or("", |(_, p)| p)
    } else {
        // An scp-style host may be a bracketed IPv6 address
        // (`git@[::1]:owner/name`): its colon comes after the bracket.
        let from = s.find(']').map_or(0, |i| i + 1);
        match s[from..].find(':') {
            Some(i) if !s[..from + i].contains('/') => &s[from + i + 1..],
            _ => s,
        }
    };
    let path = path.trim_end_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let mut parts: Vec<String> = path
        .rsplit('/')
        .filter(|p| !p.is_empty())
        .take(2)
        .map(str::to_ascii_lowercase)
        .collect();
    parts.reverse();
    parts
}

/// True when `repo` is one git can clone: a remote URL or an absolute path,
/// not a bare `owner/name`.
pub fn cloneable(repo: &str) -> bool {
    repo.contains("://") || repo.contains(':') || repo.starts_with('/')
}

/// True when a repository name has both an owner and a name to match.
pub fn names_owner_and_name(repo: &str) -> bool {
    repo_key(repo).len() == 2
}

/// True when two repository names point at the same repository: their
/// last two path segments (`owner/name`) match, ignoring `.git` and case.
pub fn same_repo(a: &str, b: &str) -> bool {
    let ka = repo_key(a);
    !ka.is_empty() && ka == repo_key(b)
}

/// The version of [`Move`].
pub const MOVE_SCHEMA_VERSION: u32 = 1;

/// Where a failover move stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum MoveState {
    /// Proposed, waiting for approval.
    Proposed,
    /// Approved and applied: the leases moved.
    Applied,
}

/// One lane of a move.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct MoveLane {
    /// The lane.
    pub lane: String,
    /// The machine it goes to; `None` when no machine has room.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    /// Why no machine has room, each machine's reason, while the lane
    /// waits for one (design 45.5).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waits: Option<String>,
    /// Its repository.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub repo: String,
    /// Its branches, as the lease lists them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub branches: Vec<String>,
    /// Its pull requests.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prs: Vec<u64>,
    /// The lane's brief, as the store holds it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub brief: String,
    /// The lane's branches the repository's remote has, when it was read;
    /// `None` when it could not be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branches_on_remote: Option<Vec<String>>,
    /// The lease's generation when the plan was made; applying refuses a
    /// lane whose lease changed since.
    pub generation: u64,
    /// The last lines of its status log.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub status_tail: Vec<String>,
    /// Its sessions in the severed machine's last heartbeat: label and
    /// state.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub last_sessions: Vec<String>,
}

/// A failover move, `moves/<id>.yaml` (`fleet-move.v1`, design 45.5).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Move {
    /// Always 1.
    pub schema_version: u32,
    /// `<machine>-<UTC time>`.
    pub id: String,
    /// The severed machine.
    pub machine: String,
    /// Its last heartbeat (RFC 3339, UTC).
    pub last_heard: String,
    /// Proposed or applied.
    pub state: MoveState,
    /// The machine that proposed it.
    pub proposed_by: String,
    /// When.
    pub proposed_at: String,
    /// Who approved it: a person's answer, `auto` for `fleet.auto_approve`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved_by: Option<String>,
    /// When it was applied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applied_at: Option<String>,
    /// The ask raised for it on the proposing machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask: Option<String>,
    /// Each lane of the severed machine.
    pub lanes: Vec<MoveLane>,
}

/// The id of a move of `machine` proposed at `now`: file-name safe.
pub fn move_id(machine: &str, now: i64) -> String {
    let t = crate::time::utc_seconds(now).replace([':', '-'], "");
    format!("{machine}-{t}")
}

/// The proposer among the live machines: the one whose name sorts first
/// (design 45.5).
pub fn proposer(live: &[&str]) -> Option<String> {
    live.iter().min().map(|m| (*m).to_owned())
}

/// The move proposed for `severed`: each lane it holds, placed by
/// [`place`] on the live machines' capacity.
#[allow(clippy::too_many_arguments)]
pub fn plan(
    severed: &MachineFile,
    leases: &[Lease],
    live: &[MachineFile],
    register: &[crate::placement::Placement],
    rules: &crate::placement::Rules,
    status_tails: &std::collections::BTreeMap<String, Vec<String>>,
    proposed_by: &str,
    now: i64,
) -> Move {
    let held: Vec<&Lease> = leases
        .iter()
        .filter(|l| l.owner == severed.machine)
        .collect();
    let names: Vec<String> = held.iter().map(|l| l.lane.clone()).collect();
    let placed = place(&names, live, register, rules, proposed_by, now);
    let lanes = held
        .iter()
        .zip(placed)
        .map(|(l, a)| MoveLane {
            lane: l.lane.clone(),
            waits: no_room(&a),
            to: a.to,
            repo: l.repo.clone(),
            branches: l.branches.clone(),
            prs: l.prs.clone(),
            brief: String::new(),
            branches_on_remote: None,
            generation: l.generation,
            status_tail: status_tails.get(&l.lane).cloned().unwrap_or_default(),
            last_sessions: severed
                .top
                .sessions
                .iter()
                .filter(|r| {
                    r.tab.as_deref() == Some(l.lane.as_str())
                        || r.label == l.lane
                        || l.session.as_deref().is_some_and(|s| r.session_id == s)
                })
                .map(|r| format!("{} ({})", r.label, r.state.word()))
                .collect(),
        })
        .collect();
    Move {
        schema_version: MOVE_SCHEMA_VERSION,
        id: move_id(&severed.machine, now),
        machine: severed.machine.clone(),
        last_heard: crate::time::utc_seconds(severed.at),
        state: MoveState::Proposed,
        proposed_by: proposed_by.to_owned(),
        proposed_at: crate::time::utc_seconds(now),
        approved_by: None,
        applied_at: None,
        ask: None,
        lanes,
    }
}

/// True when a machine last heard at `at` has been severed long enough
/// for a failover plan at `now` (design 45.5).
pub fn failover_due(at: i64, now: i64, severed_after: i64, failover_after: i64) -> bool {
    matches!(liveness(at, now, severed_after), Liveness::Severed(age) if age >= failover_after)
}

/// The version of [`Rescue`].
pub const RESCUE_SCHEMA_VERSION: u32 = 1;

/// What a returning machine rescued for one lane another machine now
/// holds, `rescues/<machine>/<lane>.yaml` (`fleet-rescue.v1`, design 45.6).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Rescue {
    /// Always 1.
    pub schema_version: u32,
    /// The returning machine.
    pub machine: String,
    /// The lane.
    pub lane: String,
    /// Who holds the lane now.
    pub new_owner: String,
    /// The lease generation the new owner holds.
    pub generation: u64,
    /// When it was rescued (RFC 3339, UTC).
    pub at: String,
    /// Each rescue branch pushed.
    pub branches: Vec<Rescued>,
}

/// One rescue branch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Rescued {
    /// `rescue/<machine>/<lane>`, with `-2`, `-3` for further checkouts.
    pub branch: String,
    /// The commit pushed.
    pub sha: String,
    /// The local branch it rescues.
    pub local: String,
    /// Its commits that no remote branch has, `<sha> <subject>`.
    pub commits: Vec<String>,
    /// Files that were not committed, carried in the last commit.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub uncommitted: Vec<String>,
    /// Uncommitted files left out, as checkpoint leaves them out (36.4):
    /// names that look like credentials, and files over 10 MB.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left_out: Vec<String>,
}

/// The rescue branch of the `n`th checkout (0-based) of `lane` on `machine`.
pub fn rescue_branch(machine: &str, lane: &str, n: usize) -> String {
    if n == 0 {
        format!("rescue/{machine}/{lane}")
    } else {
        format!("rescue/{machine}/{lane}-{}", n + 1)
    }
}

/// The lanes of `before`, held here at the last sync, that this machine
/// must stand down from: each whose lease is now another machine's, or
/// gone (design 45.6). A lane this machine holds now is never one, whatever
/// its generation.
pub fn stand_down(me: &str, before: &[String], now_leases: &[Lease]) -> Vec<String> {
    before
        .iter()
        .filter(|lane| {
            now_leases
                .iter()
                .find(|l| &l.lane == *lane)
                .is_none_or(|l| l.owner != me)
        })
        .cloned()
        .collect()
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

    #[test]
    fn a_lease_that_lists_branches_names_its_repository() {
        let no_repo = TakeRequest {
            repo: None,
            ..req()
        };
        let e = take(None, "host-a", "fix-x", &no_repo, 0, 60).unwrap_err();
        assert!(
            e.contains("names no repository") && e.contains("--repo"),
            "{e}"
        );
        // A blank repository counts as none.
        let blank = TakeRequest {
            repo: Some("  ".into()),
            ..req()
        };
        assert!(take(None, "host-a", "fix-x", &blank, 0, 60).is_err());
        // A renewal of a lease written without one must name it too.
        let (mut old, _) = take(None, "host-a", "fix-x", &req(), 0, 60).unwrap();
        old.repo.clear();
        let renew = TakeRequest {
            repo: None,
            session: None,
            prs: Vec::new(),
            branches: Vec::new(),
        };
        assert!(take(Some(&old), "host-a", "fix-x", &renew, 10, 60).is_err());
        let (fixed, _) = take(Some(&old), "host-a", "fix-x", &req(), 10, 60).unwrap();
        assert_eq!(fixed.repo, "acme/widgets");
        // A lease with no branches needs no repository.
        let bare = TakeRequest {
            repo: None,
            session: None,
            prs: Vec::new(),
            branches: Vec::new(),
        };
        assert!(take(None, "host-a", "fix-x", &bare, 0, 60).is_ok());
    }

    #[test]
    fn a_lease_that_lists_branches_names_its_repository_by_owner_and_name() {
        // One segment matches no remote's owner/name, so its branches
        // would never be refused: take refuses it.
        let one = TakeRequest {
            repo: Some("widgets".into()),
            ..req()
        };
        let e = take(None, "host-a", "fix-x", &one, 0, 60).unwrap_err();
        assert!(e.contains("\"widgets\"") && e.contains("owner/name"), "{e}");
        // Without branches it refuses nothing, so it is taken.
        let bare = TakeRequest {
            branches: Vec::new(),
            prs: Vec::new(),
            ..one
        };
        assert!(take(None, "host-a", "fix-x", &bare, 0, 60).is_ok());
        // A lease written before this rule refuses its branches in every
        // repository, as one with no repository does.
        let (mut old, _) = take(None, "host-a", "fix-x", &req(), 0, 60).unwrap();
        old.repo = "widgets".into();
        assert!(old.lists_branch("git@example.org:acme/gadgets.git", "track/x"));
        assert!(!old.lists_branch("git@example.org:acme/gadgets.git", "main"));
    }

    #[test]
    fn a_repository_url_names_its_owner_and_name_in_its_path() {
        let with = |repo: &str| TakeRequest {
            repo: Some(repo.into()),
            ..req()
        };
        // A host alone, or a host and an owner, names no repository.
        for bad in [
            "https://example.org",
            "https://example.org/",
            "ssh://git@example.org",
            "ssh://git@example.org:22",
            "https://example.org/acme",
            "git@example.org:acme",
        ] {
            let e = take(None, "host-a", "fix-x", &with(bad), 0, 60).unwrap_err();
            assert!(e.contains("owner/name"), "{bad}: {e}");
        }
        // Every remote form with an owner and a name still matches.
        for good in [
            "acme/widgets",
            "https://example.org/acme/widgets",
            "https://example.org/acme/widgets.git/",
            "ssh://git@example.org:22/acme/widgets",
            "git@example.org:acme/widgets.git",
            "/srv/git/acme/widgets.git",
            "git@[::1]:acme/widgets.git",
            "ssh://git@[::1]:22/acme/widgets",
        ] {
            let (l, _) = take(None, "host-a", "fix-x", &with(good), 0, 60).unwrap();
            assert!(
                l.lists_branch("git@example.org:Acme/widgets.git", "track/x"),
                "{good}"
            );
            assert!(
                !l.lists_branch("https://example.org/acme/gadgets", "track/x"),
                "{good}"
            );
        }
    }

    fn cap(slots: u32, lanes: u32, used: f64, load: f64) -> Capacity {
        Capacity {
            slots,
            lanes,
            free_disk_gib: 100,
            disk_unread: false,
            critical: false,
            load_per_core: load,
            accounts: vec![AccountRoom {
                name: "default".into(),
                used_percent: Some(used),
                maxed: false,
                sessions: 0,
            }],
        }
    }

    fn rules() -> crate::placement::Rules {
        crate::placement::Rules {
            level: "off".into(),
            starts_new: false,
            machines: None,
            lanes_per_account: 0,
            max_lanes_per_account: None,
            ceiling: 0.0,
            accounts: None,
            burst: false,
            min_disk_gib: 20,
            high: 0.9,
            machine_high: std::collections::BTreeMap::new(),
            fresh_secs: 600,
            start_secs: 900,
        }
    }

    fn live(machine: &str, c: Capacity) -> MachineFile {
        let mut f = machine_file(machine, 50_000, Vec::new());
        f.capacity = Some(c);
        f
    }

    #[test]
    fn lanes_go_to_the_most_headroom_each_counting_the_ones_before_it() {
        let lanes: Vec<String> = ["l1", "l2", "l3", "l4"].map(String::from).to_vec();
        let machines = vec![
            live("host-b", cap(2, 0, 50.0, 0.1)),
            live("host-c", cap(2, 0, 20.0, 0.5)),
            live("host-d", cap(1, 1, 0.0, 0.0)),
        ];
        let p = place(&lanes, &machines, &[], &rules(), "host-a", 50_000);
        let to: Vec<Option<&str>> = p.iter().map(|a| a.to.as_deref()).collect();
        // host-b has the most headroom until its slots fill; host-d has
        // none free; host-c takes the rest; l4 finds no slot.
        assert_eq!(
            to,
            vec![
                Some("host-b"),
                Some("host-b"),
                Some("host-c"),
                Some("host-c")
            ]
        );
        let p = place(
            &["x".to_owned()],
            &machines[2..],
            &[],
            &rules(),
            "host-a",
            50_000,
        );
        assert_eq!(p[0].to, None);
        let why = no_room(&p[0]).unwrap();
        assert!(
            why.starts_with("host-d: no free slot: 1 of 1 in use"),
            "{why}"
        );
        assert!(
            no_room(
                &p.into_iter()
                    .next()
                    .map(|mut a| {
                        a.to = Some("host-d".into());
                        a
                    })
                    .unwrap()
            )
            .is_none()
        );
        // A reason is the same when only its numbers moved.
        assert!(same_reason(
            "host-b: load 0.95 per core, at or over its 0.90",
            "host-b: load 1.20 per core, at or over its 0.90"
        ));
        assert!(!same_reason(
            "host-b: load 0.95 per core, at or over its 0.90",
            "host-b: no free slot: 1 of 1 in use, 0 pending"
        ));
    }

    #[test]
    fn a_critical_or_full_machine_takes_no_lane() {
        let mut critical = cap(4, 0, 0.0, 0.0);
        critical.critical = true;
        let mut full = cap(4, 0, 0.0, 0.0);
        full.free_disk_gib = 5;
        let m = vec![live("host-b", critical), live("host-c", full)];
        assert_eq!(
            place(&["x".to_owned()], &m, &[], &rules(), "host-a", 50_000)[0].to,
            None
        );
        // A moved lane is held by the deployment's limits alone: an account
        // past the level's ceiling still takes it, a used-up one does not.
        let mut maxed = cap(8, 0, 95.0, 0.0);
        maxed.accounts[0].maxed = true;
        let m = vec![live("host-b", maxed), live("host-c", cap(1, 0, 95.0, 0.5))];
        assert_eq!(
            place(&["x".to_owned()], &m, &[], &rules(), "host-a", 50_000)[0]
                .to
                .as_deref(),
            Some("host-c")
        );
        assert_eq!(default_slots(48), 12);
        assert_eq!(default_slots(2), 1);
        // An account over the ceiling or maxed gives no room.
        let mut c = cap(1, 0, 95.0, 0.0);
        assert_eq!(c.account_room(90.0), 0.0);
        c.accounts[0].used_percent = Some(30.0);
        assert_eq!(c.account_room(90.0), 70.0);
        c.accounts[0].maxed = true;
        assert_eq!(c.account_room(90.0), 0.0);
    }

    #[test]
    fn a_used_up_account_is_no_room_even_unread() {
        // Every account unread: a candidate while one is not used up.
        let mut c = cap(1, 0, 0.0, 0.0);
        c.accounts[0].used_percent = None;
        c.accounts.push(AccountRoom {
            name: "work".into(),
            used_percent: None,
            maxed: true,
            sessions: 0,
        });
        assert!(c.has_account_room(90.0));
        // Every account unread and used up: not a candidate.
        c.accounts[0].maxed = true;
        assert!(!c.has_account_room(90.0));
        let m = vec![live("host-d", c.clone())];
        assert_eq!(
            place(&["x".to_owned()], &m, &[], &rules(), "host-a", 50_000)[0].to,
            None
        );
        // No account listed at all: nothing was read, a candidate.
        c.accounts.clear();
        assert!(c.has_account_room(90.0));
        let m = vec![live("host-d", c)];
        assert_eq!(
            place(&["x".to_owned()], &m, &[], &rules(), "host-a", 50_000)[0]
                .to
                .as_deref(),
            Some("host-d")
        );
    }

    fn machine_file(machine: &str, at: i64, rows: Vec<crate::session_view::Row>) -> MachineFile {
        MachineFile {
            schema_version: 1,
            machine: machine.into(),
            at,
            top: Snapshot {
                schema_version: 1,
                machine: machine.into(),
                sessions: rows,
                resources: None,
            },
            capacity: None,
        }
    }

    #[test]
    fn a_plan_places_each_lane_of_the_severed_machine() {
        let mut leases = Vec::new();
        for lane in ["l1", "l2", "other"] {
            let owner = if lane == "other" { "host-b" } else { "host-c" };
            leases.push(take(None, owner, lane, &req(), 0, 60).unwrap().0);
        }
        let live = vec![
            live("host-a", cap(1, 0, 10.0, 0.5)),
            live("host-b", cap(4, 1, 10.0, 0.1)),
        ];
        let severed = machine_file("host-c", 1_000, Vec::new());
        let tails = std::collections::BTreeMap::from([("l1".to_owned(), vec!["did x".to_owned()])]);
        let m = plan(
            &severed,
            &leases,
            &live,
            &[],
            &rules(),
            &tails,
            "host-a",
            50_000,
        );
        assert_eq!(m.machine, "host-c");
        assert_eq!(m.state, MoveState::Proposed);
        assert_eq!(m.id, "host-c-19700101T135320Z");
        assert_eq!(m.last_heard, "1970-01-01T00:16:40Z");
        let lanes: Vec<(&str, Option<&str>)> = m
            .lanes
            .iter()
            .map(|l| (l.lane.as_str(), l.to.as_deref()))
            .collect();
        assert_eq!(lanes, vec![("l1", Some("host-b")), ("l2", Some("host-b"))]);
        assert_eq!(m.lanes[0].status_tail, vec!["did x".to_owned()]);
        assert_eq!(m.lanes[0].branches, vec!["track/x".to_owned()]);
        let text = serde_norway::to_string(&m).unwrap();
        assert_eq!(serde_norway::from_str::<Move>(&text).unwrap(), m);
    }

    #[test]
    fn the_first_live_name_proposes_and_failover_waits_for_its_time() {
        assert_eq!(proposer(&["host-b", "host-a"]).as_deref(), Some("host-a"));
        assert_eq!(proposer(&[]), None);
        assert!(!failover_due(0, 900, 900, 43_200));
        assert!(!failover_due(0, 43_199, 900, 43_200));
        assert!(failover_due(0, 43_200, 900, 43_200));
    }

    #[test]
    fn a_returning_machine_stands_down_from_lanes_others_hold() {
        let mut mine = take(None, "host-c", "kept", &req(), 0, 60).unwrap().0;
        mine.generation = 1;
        let moved = take(None, "host-b", "moved", &req(), 0, 60).unwrap().0;
        let before: Vec<String> = ["kept", "moved", "gone"].map(String::from).to_vec();
        let out = stand_down("host-c", &before, &[mine, moved]);
        assert_eq!(out, vec!["moved".to_owned(), "gone".to_owned()]);
        assert_eq!(rescue_branch("host-c", "x", 0), "rescue/host-c/x");
        assert_eq!(rescue_branch("host-c", "x", 1), "rescue/host-c/x-2");
    }
}
