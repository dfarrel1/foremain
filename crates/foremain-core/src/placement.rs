//! Placement (design 48): the machine and account one lane starts or
//! restarts on, chosen by measured headroom within what the hunger setting
//! allows. Every path that starts a lane asks this one rule: a person's
//! `lane start --place` and `lane restart`, goldilocks' start cards and the
//! failover plan.
//!
//! Pure: it reads the machines' heartbeats and the placements register the
//! caller passes, and writes nothing.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::fleet::{AccountRoom, MachineFile};
use crate::session_view::{View, ago};

/// The version of [`Placement`].
pub const PLACEMENT_SCHEMA_VERSION: u32 = 1;

/// How long a placed lane counts as pending on its target: the time the
/// five-minute load average takes to show most of it.
pub const PENDING_SECS: i64 = 300;

/// Without bursts, an account takes one start in this many seconds.
pub const START_GAP_SECS: i64 = 60;

/// How long a placement whose session never appeared is named as not
/// started.
pub const NOT_STARTED_NAMED_SECS: i64 = 86_400;

/// One line of `registers/placements/<machine>.jsonl` in the fleet store
/// (design 48.3), written by the machine that placed the lane.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Placement {
    /// Always 1.
    pub schema_version: u32,
    /// When it was placed, Unix seconds.
    pub at: i64,
    /// The lane.
    pub lane: String,
    /// The machine it goes to.
    pub target: String,
    /// The account it starts on, by its short name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// The lane had a lease already.
    #[serde(default)]
    pub restart: bool,
    /// The lease generation written for the target.
    pub generation: u64,
    /// The machine that placed it; the register file is named for it.
    pub by: String,
    /// The target's headroom when it was chosen; absent for `--on`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headroom: Option<f64>,
    /// This line voids the placement of `lane` at `generation` by `by`: the
    /// lease another machine wrote at the same time was the one kept.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub void: bool,
    /// The harness the target starts the lane in; absent means Claude Code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<String>,
    /// The target prepares the checkout and launcher and opens no session.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_launch: bool,
}

/// Whether the lane has a lease yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// No lease yet: placed only at a level that starts new lanes.
    New,
    /// A lease already: a move, or a lane whose session ended. Held by the
    /// deployment's limits alone.
    Restart,
}

/// What the hunger setting and the deployment allow, in the terms the rule
/// reads. `foremain_workgraph::hunger` builds it from the setting.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Rules {
    /// The level's name, for the answer at `off`.
    pub level: String,
    /// The level starts new lanes.
    pub starts_new: bool,
    /// Machines that take new lanes; `None` for every machine up.
    pub machines: Option<u32>,
    /// Live sessions one account may carry, for a new lane.
    pub lanes_per_account: u32,
    /// The deployment's most live sessions on one account, for a restart.
    pub max_lanes_per_account: Option<u32>,
    /// An account at or past this percent used takes no new lane.
    pub ceiling: f64,
    /// The accounts lanes may use; `None` for every signed-in account.
    pub accounts: Option<Vec<String>>,
    /// New lanes may start in bursts; otherwise one start per account a
    /// minute.
    pub burst: bool,
    /// Free disk, GiB, a machine needs to take a lane.
    pub min_disk_gib: u64,
    /// The `high` of the default band.
    pub high: f64,
    /// A machine's own `high`, by name.
    pub machine_high: BTreeMap<String, f64>,
    /// A heartbeat older than this is not read for placement.
    pub fresh_secs: i64,
    /// A placement whose session has not appeared within this stops
    /// counting as pending.
    pub start_secs: i64,
}

impl Rules {
    /// The `high` of `machine`'s band.
    pub fn high_of(&self, machine: &str) -> f64 {
        self.machine_high.get(machine).copied().unwrap_or(self.high)
    }

    fn account_allowed(&self, name: &str, key: &str) -> bool {
        self.accounts
            .as_ref()
            .is_none_or(|a| a.iter().any(|x| x == name || x == key))
    }
}

/// One machine in an answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Seat {
    /// Its name.
    pub machine: String,
    /// `high` minus its load per core and the load its pending placements
    /// will add; absent when its heartbeat carries no capacity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headroom: Option<f64>,
    /// Load over 5 minutes per core.
    pub load_per_core: f64,
    /// Its band's `high`.
    pub high: f64,
    /// Free slots after its pending placements.
    pub free: u32,
    /// Placements pending on it.
    pub pending: u32,
    /// The account a lane would take there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// Why it takes no lane; absent for a candidate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why_not: Option<String>,
}

/// Where one lane goes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Answer {
    /// The lane.
    pub lane: String,
    /// New or restart.
    pub kind: Kind,
    /// The machine chosen; absent when the lane waits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    /// The account chosen on it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// The chosen machine's headroom.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headroom: Option<f64>,
    /// Why the lane waits, when no machine is chosen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waits: Option<String>,
    /// Every machine heard from, best first.
    pub machines: Vec<Seat>,
    /// Placements whose session never appeared on their target.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_started: Vec<String>,
}

/// An account's name across machines: `default` is each machine's own.
pub fn account_key(machine: &str, name: &str) -> String {
    if name == "default" {
        format!("default@{machine}")
    } else {
        name.to_owned()
    }
}

/// True when one of `m`'s sessions carries `lane`: its tab or its name is
/// the lane.
pub fn shows_lane(m: &MachineFile, lane: &str) -> bool {
    m.top
        .sessions
        .iter()
        .any(|r| r.tab.as_deref() == Some(lane) || r.label == lane)
}

/// The placements that still stand: the newest of each lane, unless a
/// later line voided it.
pub fn standing(register: &[Placement]) -> Vec<&Placement> {
    let voided: BTreeSet<(&str, u64, &str)> = register
        .iter()
        .filter(|p| p.void)
        .map(|p| (p.lane.as_str(), p.generation, p.by.as_str()))
        .collect();
    let mut newest: BTreeMap<&str, &Placement> = BTreeMap::new();
    for p in register.iter().filter(|p| !p.void) {
        if voided.contains(&(p.lane.as_str(), p.generation, p.by.as_str())) {
            continue;
        }
        match newest.get(p.lane.as_str()) {
            Some(q) if q.at > p.at => {}
            _ => {
                newest.insert(&p.lane, p);
            }
        }
    }
    newest.into_values().collect()
}

/// True when the target's heartbeat, taken after `p`, shows its session.
fn shown(p: &Placement, machines: &[MachineFile]) -> bool {
    machines
        .iter()
        .find(|m| m.machine == p.target)
        .is_some_and(|m| m.at > p.at && shows_lane(m, &p.lane))
}

/// Whether a standing placement still counts on its target at `now`
/// (design 48.3): for its first five minutes, and after that until the
/// target's heartbeat shows its session, for at most `rules.start_secs`.
/// `Err` names a placement whose session never appeared.
pub fn pending(
    p: &Placement,
    machines: &[MachineFile],
    rules: &Rules,
    now: i64,
) -> Result<bool, String> {
    let age = now - p.at;
    if age < PENDING_SECS {
        return Ok(true);
    }
    if shown(p, machines) {
        return Ok(false);
    }
    if age <= rules.start_secs {
        return Ok(true);
    }
    if age <= NOT_STARTED_NAMED_SECS {
        return Err(format!(
            "lane {} placed on {} {} ago has not started there",
            p.lane,
            p.target,
            ago(now, p.at)
        ));
    }
    Ok(false)
}

/// Where `lane` goes (design 48.4) among `machines` (the heartbeats read,
/// this machine's taken now), with `register` the placements of every
/// machine.
pub fn place(
    lane: &str,
    kind: Kind,
    machines: &[MachineFile],
    register: &[Placement],
    rules: &Rules,
    now: i64,
) -> Answer {
    let mut not_started = Vec::new();
    let mut counted: Vec<&Placement> = Vec::new();
    for p in standing(register) {
        if p.lane == lane {
            continue;
        }
        match pending(p, machines, rules, now) {
            Ok(true) => counted.push(p),
            Ok(false) => {}
            Err(e) => not_started.push(e),
        }
    }
    // Live sessions and pending placements on each account, across every
    // machine heard from.
    let mut sessions: BTreeMap<String, usize> = BTreeMap::new();
    for m in machines {
        for r in m.capacity.iter().flat_map(|c| &c.accounts) {
            *sessions
                .entry(account_key(&m.machine, &r.name))
                .or_default() += r.sessions;
        }
    }
    // A placement adds to its account only until the target's heartbeat
    // shows its session, which the account's count then holds.
    for p in counted.iter().filter(|p| !shown(p, machines)) {
        if let Some(a) = &p.account {
            *sessions.entry(account_key(&p.target, a)).or_default() += 1;
        }
    }
    let recent: BTreeSet<String> = register
        .iter()
        .filter(|p| !p.void && now - p.at < START_GAP_SECS)
        .filter_map(|p| Some(account_key(&p.target, p.account.as_deref()?)))
        .collect();

    let allowed = allowed_machines(kind, machines, rules, now);

    let mut seats: Vec<(Seat, f64)> = machines
        .iter()
        .map(|m| {
            let here: Vec<&Placement> = counted
                .iter()
                .copied()
                .filter(|p| p.target == m.machine)
                .collect();
            let ctx = SeatCtx {
                rules,
                kind,
                sessions: &sessions,
                recent: &recent,
                now,
                allowed: allowed.as_ref(),
            };
            seat(m, &here, &ctx)
        })
        .collect();
    sort_seats(&mut seats);
    let seats: Vec<Seat> = seats.into_iter().map(|(s, _)| s).collect();
    let mut answer = Answer {
        lane: lane.to_owned(),
        kind,
        to: None,
        account: None,
        headroom: None,
        waits: None,
        machines: Vec::new(),
        not_started,
    };
    if kind == Kind::New && !rules.starts_new {
        answer.waits = Some(format!(
            "hunger is {}: no new lane starts\nfix: foremain hunger set <low|medium|high|max>",
            rules.level
        ));
    } else if let Some(best) = seats.first().filter(|s| s.why_not.is_none()) {
        answer.to = Some(best.machine.clone());
        answer.account.clone_from(&best.account);
        answer.headroom = best.headroom;
    } else if seats.is_empty() {
        answer.waits = Some("no machine is heard from".into());
    } else {
        answer.waits = Some("no machine is a candidate".into());
    }
    answer.machines = seats;
    answer
}

/// Under fewer machines than are up, new lanes go where most already run:
/// the `rules.machines` fresh machines with the most lanes, then the least
/// load per core. `None` when every machine may take the lane.
fn allowed_machines<'m>(
    kind: Kind,
    machines: &'m [MachineFile],
    rules: &Rules,
    now: i64,
) -> Option<BTreeSet<&'m str>> {
    let (Kind::New, Some(n)) = (kind, rules.machines) else {
        return None;
    };
    let mut by: Vec<&MachineFile> = machines
        .iter()
        .filter(|m| m.capacity.is_some() && now - m.at <= rules.fresh_secs)
        .collect();
    by.sort_by(|a, b| {
        let (ca, cb) = (a.capacity.as_ref(), b.capacity.as_ref());
        cb.map(|c| c.lanes)
            .cmp(&ca.map(|c| c.lanes))
            .then_with(|| {
                ca.map_or(0.0, |c| c.load_per_core)
                    .total_cmp(&cb.map_or(0.0, |c| c.load_per_core))
            })
            .then_with(|| a.machine.cmp(&b.machine))
    });
    Some(
        by.into_iter()
            .take(n as usize)
            .map(|m| m.machine.as_str())
            .collect(),
    )
}

/// Candidates first, then the most headroom, the most free slots, the
/// best account's room, and the name.
fn sort_seats(seats: &mut [(Seat, f64)]) {
    seats.sort_by(|(a, ra), (b, rb)| {
        let cand = |s: &Seat| s.why_not.is_none();
        cand(b)
            .cmp(&cand(a))
            .then_with(|| {
                b.headroom
                    .unwrap_or(f64::MIN)
                    .total_cmp(&a.headroom.unwrap_or(f64::MIN))
            })
            .then_with(|| b.free.cmp(&a.free))
            .then_with(|| rb.total_cmp(ra))
            .then_with(|| a.machine.cmp(&b.machine))
    });
}

struct SeatCtx<'a> {
    rules: &'a Rules,
    kind: Kind,
    sessions: &'a BTreeMap<String, usize>,
    recent: &'a BTreeSet<String>,
    now: i64,
    allowed: Option<&'a BTreeSet<&'a str>>,
}

/// One machine's seat, and its best account's room for the tie-break.
fn seat(m: &MachineFile, here: &[&Placement], x: &SeatCtx<'_>) -> (Seat, f64) {
    let high = x.rules.high_of(&m.machine);
    let pending = u32::try_from(here.len()).unwrap_or(u32::MAX);
    let mut s = Seat {
        machine: m.machine.clone(),
        headroom: None,
        load_per_core: 0.0,
        high,
        free: 0,
        pending,
        account: None,
        why_not: None,
    };
    let Some(c) = &m.capacity else {
        s.why_not = Some("its heartbeat carries no capacity".into());
        return (s, 0.0);
    };
    s.load_per_core = c.load_per_core;
    let busy = u32::try_from(
        m.top
            .sessions
            .iter()
            .filter(|r| r.state == View::Busy)
            .count(),
    )
    .unwrap_or(u32::MAX);
    // A placement written after this heartbeat is not in its lease count
    // yet; a session started by hand holds no lease and still takes a slot.
    let unseen = u32::try_from(here.iter().filter(|p| p.at >= m.at).count()).unwrap_or(u32::MAX);
    let used = c.lanes.max(busy).saturating_add(unseen);
    s.free = c.slots.saturating_sub(used);
    let cores = m
        .top
        .resources
        .as_ref()
        .map(|r| r.cores)
        .filter(|c| *c > 0)
        .unwrap_or_else(|| c.slots.saturating_mul(4).max(1));
    // One lane's load per core: the machine's own measure, its load per
    // busy session; one core with none busy.
    let lane_load = if busy > 0 {
        c.load_per_core / f64::from(busy)
    } else {
        1.0 / f64::from(cores)
    };
    let headroom = high - c.load_per_core - f64::from(pending) * lane_load;
    s.headroom = Some(headroom);
    let (account, room, no_account) = best_account(m, &c.accounts, x);
    let age = x.now - m.at;
    s.why_not = if age > x.rules.fresh_secs {
        Some(format!("heartbeat {} old", ago(x.now, m.at)))
    } else if c.critical {
        Some("its load, memory or disk is critical".into())
    } else if c.free_disk_gib < x.rules.min_disk_gib {
        Some(format!(
            "{} GiB of disk free, under {}",
            c.free_disk_gib, x.rules.min_disk_gib
        ))
    } else if x.allowed.is_some_and(|a| !a.contains(m.machine.as_str())) {
        Some(format!(
            "the setting allows {} machine(s), the ones carrying the most lanes",
            x.rules.machines.unwrap_or(0)
        ))
    } else if c.load_per_core >= high {
        Some(format!(
            "load {:.2} per core, at or over its {high:.2}",
            c.load_per_core
        ))
    } else if headroom <= 0.0 {
        Some(format!(
            "load {:.2} per core and {pending} pending reach its {high:.2}",
            c.load_per_core
        ))
    } else if s.free == 0 {
        Some(format!(
            "no free slot: {used} of {} in use, {pending} pending",
            c.slots
        ))
    } else if account.is_none() && !(x.kind == Kind::Restart && c.accounts.is_empty()) {
        // A machine that lists no account read nothing: a restart may go
        // there and start on the account it finds, as failover did.
        Some(no_account)
    } else {
        None
    };
    s.account = account;
    (s, room)
}

/// The account a lane would take on `m`: allowed and with room, first by
/// [`crate::capacity::by_room`]. Returns it, its room, and why there is none.
fn best_account(
    m: &MachineFile,
    accounts: &[AccountRoom],
    x: &SeatCtx<'_>,
) -> (Option<String>, f64, String) {
    if accounts.is_empty() {
        return (None, 0.0, "no account's usage is read".into());
    }
    let mut first_no = None;
    let mut best: Option<(&AccountRoom, usize)> = None;
    for a in accounts {
        let key = account_key(&m.machine, &a.name);
        let on = x.sessions.get(&key).copied().unwrap_or(a.sessions);
        let no = room_of(a, &key, on, x);
        if let Some(no) = no {
            first_no.get_or_insert_with(|| format!("{}: {no}", a.name));
            continue;
        }
        let better = best.is_none_or(|(b, bon)| {
            let used = |a: &AccountRoom| a.used_percent.unwrap_or(100.0);
            crate::capacity::by_room((used(a), on), (used(b), bon)).is_lt()
        });
        if better {
            best = Some((a, on));
        }
    }
    match best {
        Some((a, _)) => (
            Some(a.name.clone()),
            100.0 - a.used_percent.unwrap_or(100.0),
            String::new(),
        ),
        None => (
            None,
            0.0,
            format!(
                "no account with room ({})",
                first_no.unwrap_or_else(|| "none listed".into())
            ),
        ),
    }
}

/// Why `a` takes no lane, or `None` when it has room.
fn room_of(a: &AccountRoom, key: &str, on: usize, x: &SeatCtx<'_>) -> Option<String> {
    let r = x.rules;
    if !r.account_allowed(&a.name, key) {
        return Some("not in the allowed accounts".into());
    }
    if a.maxed {
        return Some("a usage limit is used up".into());
    }
    match x.kind {
        Kind::Restart => match r.max_lanes_per_account {
            Some(cap) if on >= cap as usize => Some(format!("at the deployment's {cap} lanes")),
            _ => None,
        },
        Kind::New => {
            let Some(used) = a.used_percent else {
                return Some("its usage is not read".into());
            };
            let cap = r.lanes_per_account as usize;
            if used >= r.ceiling {
                Some(format!("at or past {:.0}% used", r.ceiling))
            } else if on >= cap {
                Some(format!("at its {cap} lanes"))
            } else if !r.burst && x.recent.contains(key) {
                Some("took a start in the last minute, and bursts are off".into())
            } else {
                None
            }
        }
    }
}

/// Place each of `lanes` in turn, each counting the ones placed before it
/// as pending: the placements written, by `by`, in order. A lane that finds
/// no machine is left out.
pub fn place_all(
    lanes: &[(String, Kind)],
    machines: &[MachineFile],
    register: &[Placement],
    rules: &Rules,
    by: &str,
    now: i64,
) -> Vec<Answer> {
    let mut reg = register.to_vec();
    lanes
        .iter()
        .map(|(lane, kind)| {
            let a = place(lane, *kind, machines, &reg, rules, now);
            if let Some(to) = &a.to {
                reg.push(Placement {
                    schema_version: PLACEMENT_SCHEMA_VERSION,
                    at: now,
                    lane: lane.clone(),
                    target: to.clone(),
                    account: a.account.clone(),
                    restart: *kind == Kind::Restart,
                    generation: 0,
                    by: by.to_owned(),
                    headroom: a.headroom,
                    void: false,
                    harness: None,
                    no_launch: false,
                });
            }
            a
        })
        .collect()
}

/// Cores one job counts for while the load averages do not show it yet: a
/// slot's worth, as for a lane.
pub const JOB_CORES: u32 = 4;

/// What one machine answered when asked, just now, whether it can take a
/// job.
#[derive(Debug, Clone, PartialEq)]
pub struct JobRoom {
    /// Its cores.
    pub cores: u32,
    /// Load over 1 minute.
    pub load1: f64,
    /// Load over 5 minutes.
    pub load5: f64,
    /// Memory a new process could take, GiB.
    pub free_memory_gib: f64,
    /// Free disk where a job's files go, GiB.
    pub free_disk_gib: u64,
    /// Jobs running there that started within [`PENDING_SECS`].
    pub new_jobs: u32,
}

/// One machine asked to take a job.
#[derive(Debug, Clone, PartialEq)]
pub struct JobReading {
    /// Its name.
    pub machine: String,
    /// Its band's `high`.
    pub high: f64,
    /// What it answered, or why nothing was read from it.
    pub room: Result<JobRoom, String>,
}

/// What a job needs of the machine it runs on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct JobNeeds {
    /// Free memory, GiB.
    pub memory_gib: f64,
    /// Free disk, GiB.
    pub disk_gib: u64,
    /// The machine was named: its load does not refuse the job, while its
    /// memory and disk still do.
    pub named: bool,
}

/// The machines a job could run on, candidates first, then by headroom; the
/// first is where it goes when it has no `why_not`. The load read is the
/// greater of the 1 and 5 minute averages: one shows a burst that just
/// began, the other work that pauses.
pub fn place_job(readings: &[JobReading], needs: JobNeeds) -> Vec<Seat> {
    let mut seats: Vec<(Seat, f64)> = readings
        .iter()
        .map(|r| match &r.room {
            Ok(room) => (job_seat(r, room, needs), room.free_memory_gib),
            Err(why) => (
                Seat {
                    machine: r.machine.clone(),
                    headroom: None,
                    load_per_core: 0.0,
                    high: r.high,
                    free: 0,
                    pending: 0,
                    account: None,
                    why_not: Some(why.clone()),
                },
                0.0,
            ),
        })
        .collect();
    sort_seats(&mut seats);
    seats.into_iter().map(|(s, _)| s).collect()
}

fn job_seat(r: &JobReading, room: &JobRoom, needs: JobNeeds) -> Seat {
    let cores = f64::from(room.cores.max(1));
    let load_per_core = room.load1.max(room.load5) / cores;
    let starting = f64::from(room.new_jobs.saturating_mul(JOB_CORES)) / cores;
    let headroom = r.high - load_per_core - starting;
    let why_not = if room.free_disk_gib < needs.disk_gib {
        Some(format!(
            "{} GiB of disk free, under {}",
            room.free_disk_gib, needs.disk_gib
        ))
    } else if room.free_memory_gib < needs.memory_gib {
        Some(format!(
            "{:.1} GiB of memory free, under {}",
            room.free_memory_gib, needs.memory_gib
        ))
    } else if needs.named || headroom > 0.0 {
        None
    } else if load_per_core >= r.high {
        Some(format!(
            "load {load_per_core:.2} per core, at or over its {:.2}",
            r.high
        ))
    } else {
        Some(format!(
            "load {load_per_core:.2} per core and {} job(s) just started reach its {:.2}",
            room.new_jobs, r.high
        ))
    };
    Seat {
        machine: r.machine.clone(),
        headroom: Some(headroom),
        load_per_core,
        high: r.high,
        free: (room.cores / JOB_CORES).saturating_sub(room.new_jobs),
        pending: room.new_jobs,
        account: None,
        why_not,
    }
}

/// Every line of a register file's text; a line that does not parse is an
/// error naming it.
pub fn parse(text: &str) -> Result<Vec<Placement>, String> {
    text.lines()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty())
        .map(|(i, l)| {
            serde_json::from_str::<Placement>(l).map_err(|e| format!("line {}: {e}", i + 1))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fleet::Capacity;

    const NOW: i64 = 1_000_000;

    fn rules() -> Rules {
        Rules {
            level: "medium".into(),
            starts_new: true,
            machines: None,
            lanes_per_account: 4,
            max_lanes_per_account: None,
            ceiling: 70.0,
            accounts: None,
            burst: false,
            min_disk_gib: 20,
            high: 0.9,
            machine_high: BTreeMap::new(),
            fresh_secs: 600,
            start_secs: 900,
        }
    }

    fn row(lane: &str, state: &str) -> serde_json::Value {
        serde_json::json!({
            "machine": "m", "harness": "claude-code", "session_id": lane,
            "label": lane, "state": state, "named": true, "cwd": "/srv/w",
            "active": NOW, "spoke": NOW,
        })
    }

    /// A machine with `cores`, a load average of `load` and `busy` working
    /// sessions, and accounts of `(name, used, sessions)`.
    fn machine(
        name: &str,
        cores: u32,
        load: f64,
        busy: usize,
        accounts: &[(&str, f64, usize)],
    ) -> MachineFile {
        let rows: Vec<_> = (0..busy).map(|i| row(&format!("s{i}"), "busy")).collect();
        MachineFile {
            schema_version: 1,
            machine: name.into(),
            at: NOW - 30,
            top: serde_json::from_value(serde_json::json!({
                "schema_version": 1, "machine": name, "sessions": rows,
                "resources": {"at": NOW, "cores": cores, "load1": load, "load5": load,
                  "load15": load, "mem_total": 1, "mem_available": 1},
            }))
            .unwrap(),
            capacity: Some(Capacity {
                slots: cores / 4,
                lanes: 0,
                free_disk_gib: 500,
                disk_unread: false,
                critical: false,
                load_per_core: load / f64::from(cores),
                accounts: accounts
                    .iter()
                    .map(|(n, u, s)| AccountRoom {
                        name: (*n).into(),
                        used_percent: Some(*u),
                        maxed: false,
                        sessions: *s,
                    })
                    .collect(),
            }),
        }
    }

    fn placed(lane: &str, target: &str, account: &str, at: i64) -> Placement {
        Placement {
            schema_version: 1,
            at,
            lane: lane.into(),
            target: target.into(),
            account: Some(account.into()),
            restart: false,
            generation: 1,
            by: "host-a".into(),
            headroom: Some(0.5),
            void: false,
            harness: None,
            no_launch: false,
        }
    }

    #[test]
    fn the_lane_goes_to_the_machine_with_the_most_headroom_not_the_most_slots() {
        // host-a: 64 cores at 0.5 per core; host-b: 16 cores at 0.2.
        let ms = [
            machine("host-a", 64, 32.0, 8, &[("a", 10.0, 0)]),
            machine("host-b", 16, 3.2, 2, &[("b", 10.0, 0)]),
        ];
        let a = place("l1", Kind::New, &ms, &[], &rules(), NOW);
        assert_eq!(a.to.as_deref(), Some("host-b"));
        assert_eq!(a.account.as_deref(), Some("b"));
        assert!((a.headroom.unwrap() - 0.7).abs() < 1e-9);
        assert_eq!(a.machines[1].machine, "host-a");
    }

    #[test]
    fn two_placements_in_one_minute_spread_by_the_pending_count() {
        // Equal machines: the first lane's placement lowers host-a's
        // headroom by one lane's load, so the second goes to host-b.
        let ms = [
            machine("host-a", 16, 3.2, 2, &[("a", 10.0, 0)]),
            machine("host-b", 16, 3.2, 2, &[("b", 10.0, 0)]),
        ];
        let first = place("l1", Kind::New, &ms, &[], &rules(), NOW);
        assert_eq!(first.to.as_deref(), Some("host-a"));
        let reg = [placed("l1", "host-a", "a", NOW)];
        let second = place("l2", Kind::New, &ms, &reg, &rules(), NOW);
        assert_eq!(second.to.as_deref(), Some("host-b"));
        let s = &second.machines[1];
        assert_eq!((s.machine.as_str(), s.pending), ("host-a", 1));
        // One lane's load is the machine's own measure: 0.2 per core over
        // two busy sessions.
        assert!((s.headroom.unwrap() - (0.9 - 0.2 - 0.1)).abs() < 1e-9);
    }

    #[test]
    fn under_sixty_percent_the_account_with_fewest_sessions_takes_the_lane() {
        let ms = [machine(
            "host-a",
            16,
            1.6,
            1,
            &[("a", 4.0, 3), ("b", 11.0, 0), ("c", 62.0, 0)],
        )];
        let a = place("l1", Kind::New, &ms, &[], &rules(), NOW);
        assert_eq!(a.account.as_deref(), Some("b"));
    }

    #[test]
    fn an_account_takes_one_start_a_minute_without_bursts() {
        let ms = [machine("host-a", 16, 1.6, 1, &[("a", 10.0, 0)])];
        let reg = [placed("l1", "host-a", "a", NOW - 10)];
        let a = place("l2", Kind::New, &ms, &reg, &rules(), NOW);
        assert_eq!(a.to, None);
        let why = a.machines[0].why_not.as_deref().unwrap();
        assert!(why.contains("last minute"), "{why}");
        let burst = Rules {
            burst: true,
            ..rules()
        };
        assert_eq!(
            place("l2", Kind::New, &ms, &reg, &burst, NOW).to.as_deref(),
            Some("host-a")
        );
        let later = place("l2", Kind::New, &ms, &reg, &rules(), NOW + 60);
        assert_eq!(later.to.as_deref(), Some("host-a"));
    }

    #[test]
    fn at_off_a_new_lane_waits_and_a_restart_is_held_by_the_deployment_alone() {
        let off = Rules {
            level: "off".into(),
            starts_new: false,
            lanes_per_account: 0,
            ceiling: 0.0,
            max_lanes_per_account: Some(3),
            ..rules()
        };
        let ms = [machine("host-a", 16, 1.6, 1, &[("a", 95.0, 2)])];
        let new = place("l1", Kind::New, &ms, &[], &off, NOW);
        assert_eq!(new.to, None);
        assert!(new.waits.unwrap().contains("hunger is off"));
        let restart = place("l1", Kind::Restart, &ms, &[], &off, NOW);
        assert_eq!(restart.to.as_deref(), Some("host-a"));
        let full = [machine("host-a", 16, 1.6, 1, &[("a", 10.0, 3)])];
        let r = place("l1", Kind::Restart, &full, &[], &off, NOW);
        assert_eq!(r.to, None);
        assert!(
            r.machines[0]
                .why_not
                .as_deref()
                .unwrap()
                .contains("deployment's 3 lanes")
        );
    }

    #[test]
    fn each_machine_that_is_not_a_candidate_names_why() {
        let mut stale = machine("host-a", 16, 1.6, 1, &[("a", 10.0, 0)]);
        stale.at = NOW - 3600;
        let hot = machine("host-b", 16, 15.0, 4, &[("b", 10.0, 0)]);
        let mut full = machine("host-c", 16, 1.6, 1, &[("c", 10.0, 0)]);
        full.capacity.as_mut().unwrap().lanes = 4;
        let used = machine("host-d", 16, 1.6, 1, &[("d", 80.0, 0)]);
        let mut sick = machine("host-e", 16, 1.6, 1, &[("e", 10.0, 0)]);
        sick.capacity.as_mut().unwrap().critical = true;
        let a = place(
            "l1",
            Kind::New,
            &[stale, hot, full, used, sick],
            &[],
            &rules(),
            NOW,
        );
        assert_eq!(a.to, None);
        let why: BTreeMap<&str, &str> = a
            .machines
            .iter()
            .map(|s| (s.machine.as_str(), s.why_not.as_deref().unwrap()))
            .collect();
        assert!(
            why["host-a"].starts_with("heartbeat 1h"),
            "{}",
            why["host-a"]
        );
        assert!(why["host-b"].contains("over its 0.90"), "{}", why["host-b"]);
        assert!(
            why["host-c"].starts_with("no free slot"),
            "{}",
            why["host-c"]
        );
        assert!(why["host-d"].contains("70% used"), "{}", why["host-d"]);
        assert!(why["host-e"].contains("critical"), "{}", why["host-e"]);
    }

    #[test]
    fn a_placement_stops_counting_once_its_session_shows_and_is_named_when_it_never_does() {
        let mut ms = vec![machine("host-a", 16, 1.6, 1, &[("a", 10.0, 0)])];
        let r = rules();
        let p = placed("l1", "host-a", "a", NOW - 400);
        assert_eq!(pending(&p, &ms, &r, NOW), Ok(true));
        let shown: crate::session_view::Row = serde_json::from_value(row("l1", "busy")).unwrap();
        ms[0].top.sessions.push(shown);
        assert_eq!(pending(&p, &ms, &r, NOW), Ok(false));
        let young = placed("l1", "host-a", "a", NOW - 100);
        assert_eq!(pending(&young, &ms, &r, NOW), Ok(true));
        let old = placed("l2", "host-a", "a", NOW - 1000);
        assert!(
            pending(&old, &ms, &r, NOW)
                .unwrap_err()
                .contains("has not started")
        );
        let a = place("l3", Kind::New, &ms, &[old], &r, NOW);
        assert_eq!(a.not_started.len(), 1);
    }

    #[test]
    fn a_young_placement_adds_to_its_account_only_until_its_session_shows() {
        // Two lanes an account; the heartbeat counts l1's session on it.
        let r = Rules {
            lanes_per_account: 2,
            ..rules()
        };
        let mut ms = vec![machine("host-a", 16, 1.6, 1, &[("a", 10.0, 1)])];
        let reg = [placed("l1", "host-a", "a", NOW - 100)];
        assert_eq!(place("l2", Kind::New, &ms, &reg, &r, NOW).to, None);
        let shown: crate::session_view::Row = serde_json::from_value(row("l1", "busy")).unwrap();
        ms[0].top.sessions.push(shown);
        let a = place("l2", Kind::New, &ms, &reg, &r, NOW);
        assert_eq!(a.to.as_deref(), Some("host-a"));
        assert_eq!(a.machines[0].pending, 1, "headroom still counts it");
    }

    #[test]
    fn a_voided_or_superseded_placement_does_not_count() {
        let mut void = placed("l1", "host-a", "a", NOW);
        void.void = true;
        let reg = [placed("l1", "host-a", "a", NOW - 10), void];
        assert_eq!(standing(&reg).len(), 0);
        let moved = [
            placed("l1", "host-a", "a", NOW - 20),
            placed("l1", "host-b", "b", NOW - 10),
        ];
        let s = standing(&moved);
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].target, "host-b");
    }

    #[test]
    fn under_fewer_machines_than_are_up_new_lanes_go_where_most_run() {
        let mut busy = machine("host-a", 16, 8.0, 4, &[("a", 10.0, 0)]);
        busy.capacity.as_mut().unwrap().slots = 8;
        busy.capacity.as_mut().unwrap().lanes = 3;
        let idle = machine("host-b", 16, 0.0, 0, &[("b", 10.0, 0)]);
        let one = Rules {
            machines: Some(1),
            ..rules()
        };
        let a = place(
            "l1",
            Kind::New,
            &[busy.clone(), idle.clone()],
            &[],
            &one,
            NOW,
        );
        assert_eq!(a.to.as_deref(), Some("host-a"));
        // A restart is not held to the level's machine count.
        let r = place("l1", Kind::Restart, &[busy, idle], &[], &one, NOW);
        assert_eq!(r.to.as_deref(), Some("host-b"));
    }

    #[test]
    fn place_all_counts_each_earlier_lane_as_pending() {
        let ms = [
            machine("host-a", 16, 3.2, 2, &[("a", 10.0, 0)]),
            machine("host-b", 16, 3.2, 2, &[("b", 10.0, 0)]),
        ];
        let lanes = [
            ("l1".to_owned(), Kind::Restart),
            ("l2".to_owned(), Kind::Restart),
        ];
        let got: Vec<Option<String>> = place_all(&lanes, &ms, &[], &rules(), "host-c", NOW)
            .into_iter()
            .map(|a| a.to)
            .collect();
        assert_eq!(got, [Some("host-a".into()), Some("host-b".into())]);
    }

    #[test]
    fn a_machine_that_read_no_account_takes_a_restart_but_no_new_lane() {
        let ms = [machine("host-a", 16, 1.6, 1, &[])];
        let new = place("l1", Kind::New, &ms, &[], &rules(), NOW);
        assert_eq!(new.to, None);
        assert_eq!(
            new.machines[0].why_not.as_deref(),
            Some("no account's usage is read")
        );
        let r = place("l1", Kind::Restart, &ms, &[], &rules(), NOW);
        assert_eq!((r.to.as_deref(), r.account), (Some("host-a"), None));
    }

    fn reading(name: &str, cores: u32, load1: f64, load5: f64) -> JobReading {
        JobReading {
            machine: name.into(),
            high: 0.9,
            room: Ok(JobRoom {
                cores,
                load1,
                load5,
                free_memory_gib: 32.0,
                free_disk_gib: 100,
                new_jobs: 0,
            }),
        }
    }

    const NEEDS: JobNeeds = JobNeeds {
        memory_gib: 4.0,
        disk_gib: 20,
        named: false,
    };

    fn with(mut r: JobReading, f: impl Fn(&mut JobRoom)) -> JobReading {
        f(r.room.as_mut().unwrap());
        r
    }

    #[test]
    fn a_job_goes_to_the_machine_with_the_most_headroom() {
        let seats = place_job(
            &[
                reading("host-a", 16, 8.0, 8.0),
                reading("host-b", 48, 4.8, 2.0),
            ],
            NEEDS,
        );
        assert_eq!(seats[0].machine, "host-b");
        assert!((seats[0].headroom.unwrap() - 0.8).abs() < 1e-9);
        assert!(seats.iter().all(|s| s.why_not.is_none()));
    }

    #[test]
    fn a_burst_in_either_load_average_passes_a_machine_over() {
        for (one, five) in [(45.0, 17.8), (17.8, 45.0)] {
            let s = place_job(&[reading("host-a", 48, one, five)], NEEDS);
            assert_eq!(
                s[0].why_not.as_deref(),
                Some("load 0.94 per core, at or over its 0.90")
            );
        }
    }

    #[test]
    fn full_disk_short_memory_and_silence_each_say_so() {
        let seats = place_job(
            &[
                with(reading("disk", 48, 0.0, 0.0), |r| r.free_disk_gib = 7),
                with(reading("memory", 48, 0.0, 0.0), |r| r.free_memory_gib = 1.5),
                JobReading {
                    machine: "silent".into(),
                    high: 0.9,
                    room: Err("no answer: timed out".into()),
                },
                reading("works", 4, 3.0, 3.0),
            ],
            NEEDS,
        );
        assert_eq!(seats[0].machine, "works");
        let why = |n: &str| {
            let s = seats.iter().find(|s| s.machine == n).unwrap();
            s.why_not.clone().unwrap()
        };
        assert_eq!(why("disk"), "7 GiB of disk free, under 20");
        assert_eq!(why("memory"), "1.5 GiB of memory free, under 4");
        assert_eq!(why("silent"), "no answer: timed out");
    }

    #[test]
    fn jobs_that_just_started_count_before_the_load_shows_them() {
        let two = with(reading("host-a", 8, 0.8, 0.8), |r| r.new_jobs = 2);
        let seats = place_job(&[two, reading("host-b", 8, 4.0, 4.0)], NEEDS);
        assert_eq!(seats[0].machine, "host-b");
        assert_eq!(
            seats[1].why_not.as_deref(),
            Some("load 0.10 per core and 2 job(s) just started reach its 0.90")
        );
    }

    #[test]
    fn a_named_machine_is_held_to_disk_and_memory_and_not_to_load() {
        let named = JobNeeds {
            named: true,
            ..NEEDS
        };
        let busy = reading("host-a", 4, 9.0, 9.0);
        assert_eq!(
            place_job(std::slice::from_ref(&busy), named)[0].why_not,
            None
        );
        let full = with(busy, |r| r.free_disk_gib = 0);
        assert!(place_job(&[full], named)[0].why_not.is_some());
    }

    #[test]
    fn a_register_line_round_trips_and_a_bad_line_is_named() {
        let p = placed("l1", "host-a", "a", NOW);
        let text = format!("{}\n\n", serde_json::to_string(&p).unwrap());
        assert_eq!(parse(&text).unwrap(), [p]);
        assert!(parse("{}\n").unwrap_err().starts_with("line 1:"));
    }
}
