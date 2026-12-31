//! Goldilocks (design 46.4): what to start, hold and stop so that each
//! machine and account carries neither too much work nor too little, within
//! what [`crate::hunger`] allows.
//!
//! Pure: the caller reads the machines' heartbeats and the ready work. The
//! result is proposals only; nothing here starts or stops anything.

use std::collections::BTreeMap;

use foremain_core::fleet::{self, Capacity, MachineFile};
use foremain_core::placement::{self, account_key};
use foremain_core::session_view::{Rest, Row, View, ago, rest};
use serde::{Deserialize, Serialize};

use crate::hunger::{Allowed, Level, Limits};
use crate::reconcile::{NodeStatus, Outcome, Status};

/// The load per core a machine is held within (5-minute load average).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Band {
    /// Below this the machine has room for more.
    pub low: f64,
    /// Above this it gets no new lane.
    pub high: f64,
}

impl Default for Band {
    fn default() -> Self {
        Self {
            low: 0.4,
            high: 0.9,
        }
    }
}

impl Band {
    /// Refuse a band that holds nothing, naming `key`.
    pub fn check(&self, key: &str) -> Result<(), String> {
        if self.low.is_finite() && self.high.is_finite() && 0.0 <= self.low && self.low < self.high
        {
            Ok(())
        } else {
            Err(format!("{key}: low must be 0 or more, and under high"))
        }
    }
}

/// Where a machine's load stands against its band.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Standing {
    /// Room for more.
    Low,
    /// Within its band.
    Right,
    /// No new lane.
    High,
}

impl Standing {
    /// The word shown.
    pub fn word(self) -> &'static str {
        match self {
            Standing::Low => "low",
            Standing::Right => "right",
            Standing::High => "high",
        }
    }
}

/// One machine in the report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MachineLine {
    /// Its name.
    pub machine: String,
    /// Its load against its band.
    pub standing: Standing,
    /// Load over 5 minutes per core.
    pub load_per_core: f64,
    /// Its band.
    pub band: Band,
    /// Live sessions working.
    pub busy: usize,
    /// Live sessions at their prompt.
    pub idle: usize,
    /// Lanes it has room for.
    pub free: u32,
}

/// One account in the report, summed over the machines it is signed in on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccountLine {
    /// Its name; `default` names each machine's own, so it carries the
    /// machine (`default@host-a`).
    pub account: String,
    /// Live sessions on it.
    pub sessions: usize,
    /// The fullest usage window's percent, when read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_percent: Option<f64>,
    /// Why it gets no new lane; absent when it has room.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no_room: Option<String>,
}

/// What a card proposes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    /// Start a session on ready work.
    Start,
    /// Add a work machine.
    AddMachine,
    /// Start nothing new here, or not this work yet.
    Hold,
    /// Offer held work to the session whose work it would wait on, as its
    /// next (design 51.8).
    Offer,
    /// Push or hand off an idle session's open work; it is not closed.
    HandOff,
    /// Close an idle session that holds nothing.
    Stop,
}

impl Kind {
    /// The word shown.
    pub fn word(self) -> &'static str {
        match self {
            Kind::Start => "start",
            Kind::AddMachine => "add machine",
            Kind::Hold => "hold",
            Kind::Offer => "offer",
            Kind::HandOff => "hand off",
            Kind::Stop => "stop",
        }
    }
}

/// One proposal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Card {
    /// What it proposes.
    pub kind: Kind,
    /// The work, session or machine it is about.
    pub subject: String,
    /// The machine, when the subject is not one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
    /// The account a start uses.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// Why, in one line.
    pub why: String,
}

/// Work whose dependencies are met and that no live session holds.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Ready {
    /// `<program>/<node>`.
    pub id: String,
    /// The lane a start runs it in: `<program>.<node>` (design 46.7).
    pub lane: String,
    /// The repository the lane clones: the node's, else the graph's.
    pub repo: Option<String>,
    /// The branch the lane works on, when the node names one.
    pub branch: Option<String>,
    /// The program grants `start`, so acting may carry the card out.
    pub granted: bool,
    /// The lane's first prompt: the work, its next step and what marks it
    /// done.
    pub brief: String,
}

impl Ready {
    /// `id` alone, as a pass that does not act needs it.
    pub fn named(id: &str) -> Ready {
        Ready {
            id: id.to_owned(),
            lane: id.replace('/', "."),
            ..Ready::default()
        }
    }
}

/// The brief a lane started on `n` opens with (design 46.7).
pub fn brief(program: &str, n: &crate::Node) -> String {
    let mut out = format!("# {program}/{}: {}\n\n", n.id, n.title);
    out.push_str(&format!(
        "foremAIn's hunger pass started this lane on work node `{}` of program `{program}`.\n",
        n.id
    ));
    if let Some(s) = n.step.as_deref().filter(|s| !s.trim().is_empty()) {
        out.push_str(&format!("\nNext step: {}\n", s.trim()));
    }
    if let Some(p) = &n.done {
        out.push_str(&format!("\nDone when: {}.\n", p.words()));
    }
    out
}

/// The ready work of one program's last pass that no live session holds,
/// most urgent first: the critical path, then the least slack. Work a
/// person owns is theirs, and work whose predicate could not be read is
/// not known to be open; neither is listed. `graph` is the program's work
/// graph, read for what a start needs (design 46.7): the repository, the
/// branch, the `start` grant and the brief.
pub fn ready_of(s: &Status, graph: Option<&crate::WorkGraph>) -> Vec<Ready> {
    let free = |n: &&NodeStatus| {
        let open = matches!(
            n.outcome,
            Outcome::OnTrack | Outcome::Diverged | Outcome::Silent
        );
        // Work with a session or lane owner is being worked unless it has
        // gone silent and no live session holds it.
        let unheld =
            n.owner == "unassigned" || (n.outcome == Outcome::Silent && n.owner_state.is_none());
        open && unheld && !n.unchecked && n.taken.is_none() && !n.owner.starts_with("person:")
    };
    let mut v: Vec<&NodeStatus> = s.nodes.iter().filter(free).collect();
    v.sort_by_key(|n| (!n.critical, n.slack));
    let granted = graph.is_some_and(|g| g.grants.contains(&crate::Grant::Start));
    v.into_iter()
        .map(|n| {
            let mut r = Ready::named(&format!("{}/{}", s.program, n.id));
            r.granted = granted;
            if let Some(g) = graph {
                let node = g.nodes.iter().find(|x| x.id == n.id);
                r.repo = node
                    .and_then(|x| x.repo.clone())
                    .or_else(|| g.repo.clone())
                    .filter(|x| !x.trim().is_empty());
                r.branch = node.and_then(|x| x.branch.clone());
                r.brief = node.map_or_else(String::new, |x| brief(&s.program, x));
            }
            r
        })
        .collect()
}

/// One pass: where capacity stands and what it proposes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Report {
    /// When (Unix seconds).
    pub at: i64,
    /// The level it ran under.
    pub level: Level,
    /// Every live machine.
    pub machines: Vec<MachineLine>,
    /// Every account.
    pub accounts: Vec<AccountLine>,
    /// Ready work found; absent when no source of it is configured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ready: Option<usize>,
    /// The proposals.
    pub cards: Vec<Card>,
    /// Each ready item this pass found no seat for, with why it waits; the
    /// cards name only how many. Not written to the log or `--json`.
    #[serde(skip)]
    pub waits: Vec<(String, String)>,
}

impl Report {
    /// Whether `other` proposes the same: the reasons carry loads and ages
    /// that change on every pass, so they are left out.
    pub fn same_cards(&self, other: &Report) -> bool {
        let key = |r: &Report| {
            r.cards
                .iter()
                .map(|c| {
                    (
                        c.kind,
                        c.subject.clone(),
                        c.machine.clone(),
                        c.account.clone(),
                    )
                })
                .collect::<Vec<_>>()
        };
        self.level == other.level && key(self) == key(other)
    }
}

fn account_lines(machines: &[MachineFile], a: &Allowed) -> Vec<AccountLine> {
    struct Sum {
        name: String,
        sessions: usize,
        used: Option<f64>,
        maxed: bool,
    }
    let mut by: BTreeMap<String, Sum> = BTreeMap::new();
    for m in machines {
        for r in m.capacity.iter().flat_map(|c| &c.accounts) {
            let s = by
                .entry(account_key(&m.machine, &r.name))
                .or_insert_with(|| Sum {
                    name: r.name.clone(),
                    sessions: 0,
                    used: None,
                    maxed: false,
                });
            s.sessions += r.sessions;
            s.maxed |= r.maxed;
            s.used = match (s.used, r.used_percent) {
                (Some(x), Some(y)) => Some(x.max(y)),
                (x, y) => x.or(y),
            };
        }
    }
    by.into_iter()
        .map(|(account, s)| {
            let cap = a.lanes_per_account as usize;
            let no_room = if !a.account_ok(&s.name) && !a.account_ok(&account) {
                Some("not in the allowed accounts".to_owned())
            } else if a.level == Level::Off {
                Some("hunger is off".to_owned())
            } else if s.maxed {
                Some("a usage limit is used up".to_owned())
            } else if s.used.is_none() {
                Some("its usage is not read".to_owned())
            } else if s.used.is_some_and(|u| u >= a.ceiling) {
                Some(format!("at or past {:.0}% used", a.ceiling))
            } else if s.sessions >= cap {
                Some(format!("at its {cap} lanes"))
            } else {
                None
            };
            AccountLine {
                account,
                sessions: s.sessions,
                used_percent: s.used,
                no_room,
            }
        })
        .collect()
}

fn name_of(r: &Row) -> String {
    r.tab
        .clone()
        .filter(|t| !t.is_empty())
        .or_else(|| Some(r.label.clone()).filter(|l| !l.is_empty()))
        .unwrap_or_else(|| r.session_id.clone())
}

/// The idle sessions of one machine: closed when they hold nothing, handed
/// off first when they hold open work, left alone while they wait on
/// something alive.
fn idle_cards(m: &MachineFile, idle_after: i64, now: i64) -> Vec<Card> {
    m.top
        .sessions
        .iter()
        .filter_map(|r| {
            let (kind, why) = idle_kind(r, idle_after, now)?;
            Some(Card {
                kind,
                subject: name_of(r),
                machine: Some(m.machine.clone()),
                account: None,
                why,
            })
        })
        .collect()
}

/// What an idle session past `idle_after` gets, and why: `stop` when it
/// holds nothing, `hand off` when it holds open work or waits on something
/// dead. `None` while it works, has been idle less long, or waits on
/// something alive (design 46.4).
pub fn idle_kind(r: &Row, idle_after: i64, now: i64) -> Option<(Kind, String)> {
    if r.state != View::Idle {
        return None;
    }
    let last = r.active.max(r.spoke);
    if last <= 0 || now - last < idle_after {
        return None;
    }
    let (kind, what) = match rest(r) {
        Rest::Waiting(_) => return None,
        Rest::Stalled(why) => (Kind::HandOff, why),
        Rest::Done => (Kind::Stop, "holds no open work".to_owned()),
    };
    Some((kind, format!("idle {} · {what}", ago(now, last))))
}

/// A machine a lane may start on, and what is left of it.
struct Seat<'a> {
    machine: &'a str,
    capacity: &'a Capacity,
    free: u32,
}

/// A machine's line in the table, the hold it is under if any, and the
/// lanes it can still take. `None` when it reports no capacity.
fn seat_of<'a>(
    m: &'a MachineFile,
    limits: &Limits,
    min_disk_gib: u64,
) -> Option<(MachineLine, Option<Card>, Seat<'a>)> {
    let c = m.capacity.as_ref()?;
    let band = limits.band_of(&m.machine);
    let count = |v: View| m.top.sessions.iter().filter(|r| r.state == v).count();
    let busy = count(View::Busy);
    // A session started by hand holds no lease and still takes a slot.
    let used = c.lanes.max(u32::try_from(busy).unwrap_or(u32::MAX));
    let standing = if c.load_per_core > band.high {
        Standing::High
    } else if c.load_per_core < band.low {
        Standing::Low
    } else {
        Standing::Right
    };
    let no_new = if standing == Standing::High {
        Some(format!(
            "load {:.2} per core, over its {:.2}",
            c.load_per_core, band.high
        ))
    } else if c.critical {
        Some("its load, memory or disk is critical".to_owned())
    } else if c.free_disk_gib < min_disk_gib {
        Some(format!(
            "{} GiB of disk free, under {min_disk_gib}",
            c.free_disk_gib
        ))
    } else {
        None
    };
    let free = if no_new.is_some() {
        0
    } else {
        c.slots.saturating_sub(used)
    };
    let line = MachineLine {
        machine: m.machine.clone(),
        standing,
        load_per_core: c.load_per_core,
        band,
        busy,
        idle: count(View::Idle),
        free,
    };
    let hold = no_new.map(|why| Card {
        kind: Kind::Hold,
        subject: m.machine.clone(),
        machine: None,
        account: None,
        why: format!("no new lanes: {why}"),
    });
    let seat = Seat {
        machine: &m.machine,
        capacity: c,
        free,
    };
    Some((line, hold, seat))
}

/// The card for `n` ready items that found no seat: why they wait, or a
/// machine to add when that is all that stands in their way.
fn waiting_card(
    n: usize,
    accounts: &[AccountLine],
    seats: &[Seat<'_>],
    up: u32,
    allowed: &Allowed,
) -> Card {
    let account_room = accounts.iter().any(|a| a.no_room.is_none());
    let seat_free = seats.iter().any(|s| s.free > 0);
    let seat_and_account = seats.iter().filter(|s| s.free > 0).any(|s| {
        s.capacity.accounts.iter().any(|r| {
            let key = account_key(s.machine, &r.name);
            accounts
                .iter()
                .any(|a| a.no_room.is_none() && a.account == key)
        })
    });
    let (kind, why) = if !account_room {
        (Kind::Hold, "no account has room".to_owned())
    } else if seat_and_account {
        (
            Kind::Hold,
            "one start per account a minute, to hold a steady pace".to_owned(),
        )
    } else if seat_free {
        (
            Kind::Hold,
            "no account with room is signed in on a machine with a free slot".to_owned(),
        )
    } else if allowed.needs_spend_cap {
        (
            Kind::Hold,
            "every machine is full, and no spend cap allows another".to_owned(),
        )
    } else if up >= allowed.machines {
        (Kind::Hold, "every allowed machine is full".to_owned())
    } else {
        (
            Kind::AddMachine,
            format!(
                "every machine is full; {up} of {} allowed are up",
                allowed.machines
            ),
        )
    };
    Card {
        kind,
        subject: format!("{n} ready {}", if n == 1 { "item" } else { "items" }),
        machine: None,
        account: None,
        why,
    }
}

/// The one card for the waiting items, none at level off, and each item with
/// why it waits.
fn waits(
    waiting: &[&str],
    accounts: &[AccountLine],
    seats: &[Seat<'_>],
    up: u32,
    allowed: &Allowed,
) -> (Option<Card>, Vec<(String, String)>) {
    let card = (!waiting.is_empty() && allowed.level != Level::Off)
        .then(|| waiting_card(waiting.len(), accounts, seats, up, allowed));
    let why = card.as_ref().map_or("hunger is off", |c| &c.why);
    let each = waiting
        .iter()
        .map(|id| ((*id).to_owned(), why.to_owned()))
        .collect();
    (card, each)
}

/// The hold card for a ready item no lane can be started for, whatever room
/// there is: it names no repository a lane can clone, it names a branch in
/// one whose owner and name a lease cannot match, or a lane cannot carry
/// its name.
fn unplaceable_card(r: &Ready) -> Option<Card> {
    let repo = r.repo.as_deref().map_or_default(str::trim);
    let why = if repo.is_empty() {
        "names no repository to start a lane in\nfix: set `repo` on the node or its graph (design 46.7)"
    } else if !fleet::cloneable(repo) {
        "its `repo` is not one a lane can clone\nfix: set `repo` to a remote URL or an absolute path (design 46.7)"
    } else if r.branch.is_some() && !fleet::names_owner_and_name(repo) {
        "it names a `branch`, and its `repo` names no owner/name for the lane's lease to guard it in\nfix: set `repo` to the remote URL (design 45.4)"
    } else if !fleet::lane_name_ok(&r.lane) {
        "its lane name is not one a lane can carry (letters, digits, `-`, `_`, `.`)"
    } else {
        return None;
    };
    Some(Card {
        kind: Kind::Hold,
        subject: r.id.clone(),
        machine: None,
        account: None,
        why: why.to_owned(),
    })
}

/// One pass over the live machines. `ready` is in the order it should
/// start; `None` when no source of ready work is configured. Each start is
/// placed by the rule of design 48 ([`placement::place`]), counting the
/// placements in `register` and the starts before it in this pass as
/// pending. `min_disk_gib` is the free disk a machine needs to take a lane;
/// `heartbeat_secs` is how often machines write their heartbeat.
#[allow(clippy::too_many_arguments)]
pub fn pass(
    machines: &[MachineFile],
    ready: Option<&[Ready]>,
    register: &[placement::Placement],
    allowed: &Allowed,
    limits: &Limits,
    min_disk_gib: u64,
    heartbeat_secs: i64,
    now: i64,
) -> Report {
    let idle_after = limits.idle_secs().unwrap_or(7200);
    let mut accounts = account_lines(machines, allowed);
    let mut lines = Vec::new();
    let mut seats: Vec<Seat<'_>> = Vec::new();
    let mut holds = Vec::new();
    let mut idle = Vec::new();
    for m in machines {
        idle.extend(idle_cards(m, idle_after, now));
        let Some((line, hold, seat)) = seat_of(m, limits, min_disk_gib) else {
            continue;
        };
        lines.push(line);
        holds.extend(hold);
        seats.push(seat);
    }
    let up = u32::try_from(machines.len()).unwrap_or(u32::MAX);
    // Under fewer machines than are up, lanes stay where most already run.
    seats.sort_by(|a, b| {
        b.capacity
            .lanes
            .cmp(&a.capacity.lanes)
            .then_with(|| {
                a.capacity
                    .load_per_core
                    .total_cmp(&b.capacity.load_per_core)
            })
            .then_with(|| a.machine.cmp(b.machine))
    });
    seats.truncate(allowed.machines as usize);

    let rules = allowed.rules(limits, min_disk_gib, heartbeat_secs);
    let mut reg = register.to_vec();
    let mut cards = Vec::new();
    let mut waiting: Vec<&str> = Vec::new();
    let mut unplaceable = Vec::new();
    for r in ready.unwrap_or_default() {
        if let Some(c) = unplaceable_card(r) {
            unplaceable.push(c);
            continue;
        }
        let a = placement::place(&r.lane, placement::Kind::New, machines, &reg, &rules, now);
        let (Some(machine), Some(account)) = (a.to, a.account) else {
            waiting.push(&r.id);
            continue;
        };
        // What is left after this start, for the reason the rest wait.
        if let Some(s) = seats.iter_mut().find(|s| s.machine == machine) {
            s.free = s.free.saturating_sub(1);
        }
        let key = account_key(&machine, &account);
        if let Some(l) = accounts.iter_mut().find(|l| l.account == key) {
            l.sessions += 1;
            if l.sessions >= allowed.lanes_per_account as usize {
                l.no_room = Some("full after this pass".into());
            }
        }
        reg.push(placement::Placement {
            schema_version: placement::PLACEMENT_SCHEMA_VERSION,
            at: now,
            lane: r.lane.clone(),
            target: machine.clone(),
            account: Some(account.clone()),
            restart: false,
            generation: 0,
            by: String::new(),
            headroom: a.headroom,
            void: false,
            harness: None,
            no_launch: false,
        });
        cards.push(Card {
            kind: Kind::Start,
            subject: r.id.clone(),
            machine: Some(machine),
            account: Some(key),
            why: if r.granted {
                "ready, and no session holds it".into()
            } else {
                "ready, and no session holds it · its program does not grant `start`, so a person starts it"
                    .into()
            },
        });
    }
    cards.extend(unplaceable);
    let (card, waits) = waits(&waiting, &accounts, &seats, up, allowed);
    cards.extend(card);
    cards.extend(holds);
    idle.sort_by_key(|c| c.kind);
    cards.extend(idle);
    // The table shows what is true now, before any proposed start.
    Report {
        at: now,
        level: allowed.level,
        machines: lines,
        accounts: account_lines(machines, allowed),
        ready: ready.map(<[Ready]>::len),
        cards,
        waits,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hunger::{Entry, Overrides, allowed};
    use foremain_core::fleet::AccountRoom;

    const NOW: i64 = 1_000_000;

    fn row(name: &str, state: &str, idle_for: i64) -> Row {
        serde_json::from_value(serde_json::json!({
            "machine": "host-a", "harness": "claude-code", "session_id": name,
            "label": name, "state": state, "named": true, "cwd": "/srv/w",
            "active": NOW - idle_for, "spoke": NOW - idle_for,
        }))
        .unwrap()
    }

    fn machine(name: &str, cores: u32, load: f64, accounts: &[(&str, f64, usize)]) -> MachineFile {
        MachineFile {
            schema_version: 1,
            machine: name.into(),
            at: NOW,
            top: serde_json::from_value(
                serde_json::json!({"schema_version": 1, "machine": name, "sessions": []}),
            )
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

    fn at(level: Level, limits: &Limits, up: u32) -> Allowed {
        let e = Entry {
            schema_version: 1,
            at: 1,
            machine: "host-a".into(),
            level,
            overrides: Overrides::default(),
            act: false,
            focus: Vec::new(),
        };
        allowed(Some(&e), limits, up, NOW)
    }

    fn work(n: usize) -> Vec<Ready> {
        (0..n)
            .map(|i| Ready {
                repo: Some("https://example.com/p.git".into()),
                ..Ready::named(&format!("p/n{i}"))
            })
            .collect()
    }

    fn run(m: &[MachineFile], n: usize, level: Level, limits: &Limits) -> Report {
        let up = u32::try_from(m.len()).unwrap();
        pass(
            m,
            Some(&work(n)),
            &[],
            &at(level, limits, up),
            limits,
            20,
            300,
            NOW,
        )
    }

    fn starts(r: &Report) -> Vec<(&str, &str)> {
        r.cards
            .iter()
            .filter(|c| c.kind == Kind::Start)
            .map(|c| (c.machine.as_deref().unwrap(), c.account.as_deref().unwrap()))
            .collect()
    }

    /// One machine overloaded, the other near idle: new work goes to the
    /// idle one and the overloaded one is held.
    #[test]
    fn new_work_goes_to_the_idle_machine_and_the_overloaded_one_is_held() {
        let m = [
            machine("host-a", 16, 200.0, &[("work", 40.0, 2)]),
            machine("host-b", 48, 7.0, &[("team", 10.0, 0), ("work", 40.0, 0)]),
        ];
        let r = run(&m, 2, Level::Medium, &Limits::default());
        assert_eq!(starts(&r), [("host-b", "team"), ("host-b", "work")]);
        assert_eq!(
            r.machines.iter().map(|l| l.standing).collect::<Vec<_>>(),
            [Standing::High, Standing::Low]
        );
        assert!(
            r.cards
                .iter()
                .any(|c| c.kind == Kind::Hold && c.subject == "host-a")
        );
    }

    #[test]
    fn off_starts_nothing_at_any_load() {
        let m = [machine("host-a", 48, 0.1, &[("work", 0.0, 0)])];
        let r = run(&m, 5, Level::Off, &Limits::default());
        assert!(r.cards.is_empty(), "{:?}", r.cards);
        assert_eq!(r.ready, Some(5));
    }

    #[test]
    fn a_pass_starts_one_lane_per_account_unless_bursts_are_allowed() {
        let m = [machine(
            "host-a",
            48,
            1.0,
            &[("team", 5.0, 0), ("work", 6.0, 0)],
        )];
        let steady = run(&m, 6, Level::Medium, &Limits::default());
        assert_eq!(starts(&steady).len(), 2);
        assert!(steady.cards[2].why.contains("steady pace"));
        let burst = run(&m, 6, Level::Max, &Limits::default());
        assert_eq!(starts(&burst).len(), 6);
    }

    /// An account signed in on two machines is one account: its sessions
    /// add up. Each machine's `default` is its own.
    #[test]
    fn an_accounts_sessions_add_up_over_machines() {
        let m = [
            machine("host-a", 48, 1.0, &[("work", 5.0, 2), ("default", 5.0, 1)]),
            machine("host-b", 48, 1.0, &[("work", 9.0, 2), ("default", 5.0, 1)]),
        ];
        let r = run(&m, 0, Level::Medium, &Limits::default());
        let got: Vec<_> = r
            .accounts
            .iter()
            .map(|a| {
                (
                    a.account.as_str(),
                    a.sessions,
                    a.used_percent,
                    a.no_room.is_some(),
                )
            })
            .collect();
        assert_eq!(
            got,
            [
                ("default@host-a", 1, Some(5.0), false),
                ("default@host-b", 1, Some(5.0), false),
                ("work", 4, Some(9.0), true),
            ]
        );
    }

    #[test]
    fn an_account_past_its_ceiling_unread_or_not_allowed_gets_nothing() {
        let mut m = [machine(
            "host-a",
            48,
            1.0,
            &[
                ("full", 70.0, 0),
                ("unread", 0.0, 0),
                ("other", 0.0, 0),
                ("maxed", 1.0, 0),
            ],
        )];
        let c = m[0].capacity.as_mut().unwrap();
        c.accounts[1].used_percent = None;
        c.accounts[3].maxed = true;
        let limits = Limits {
            accounts: vec!["full".into(), "unread".into(), "maxed".into()],
            ..Limits::default()
        };
        let r = run(&m, 3, Level::Medium, &limits);
        assert_eq!(starts(&r), []);
        assert_eq!(r.cards[0].why, "no account has room");
    }

    /// Every ready item that found no seat says why it waits; at level off,
    /// where no card is made for them, that hunger is off.
    #[test]
    fn each_waiting_item_carries_the_reason_of_the_waiting_card() {
        let m = [machine("host-a", 48, 1.0, &[("work", 95.0, 0)])];
        let ready = [Ready::named("p/none"), {
            let mut r = Ready::named("p/a");
            r.repo = Some("https://github.com/acme/app".into());
            r
        }];
        let pass_at = |level| {
            pass(
                &m,
                Some(&ready),
                &[],
                &at(level, &Limits::default(), 1),
                &Limits::default(),
                0,
                60,
                NOW,
            )
        };
        let r = pass_at(Level::Medium);
        // `p/none` has a hold card of its own, which changes no other item's
        // reason.
        assert!(r.cards.iter().any(|c| c.subject == "p/none"));
        assert_eq!(
            r.waits,
            [("p/a".to_owned(), "no account has room".to_owned())],
            "{:?}",
            r.cards
        );
        let r = pass_at(Level::Off);
        assert_eq!(r.waits, [("p/a".to_owned(), "hunger is off".to_owned())]);
    }

    /// The account with room is signed in only on the full machine: the
    /// wait is for a sign-in, not for the next pass.
    #[test]
    fn ready_work_names_a_missing_sign_in_not_the_pace() {
        let mut full = machine("host-a", 8, 4.0, &[("work", 5.0, 0)]);
        full.capacity.as_mut().unwrap().lanes = 2;
        let m = [full, machine("host-b", 8, 4.0, &[("team", 95.0, 0)])];
        let r = run(&m, 2, Level::Medium, &Limits::default());
        assert_eq!(starts(&r), []);
        assert_eq!(
            r.cards[0].why,
            "no account with room is signed in on a machine with a free slot"
        );
        // With `work` signed in there too, one starts and the rest wait a pass.
        let m = [m[0].clone(), machine("host-b", 8, 4.0, &[("work", 5.0, 0)])];
        let r = run(&m, 2, Level::Medium, &Limits::default());
        assert_eq!(starts(&r), [("host-b", "work")]);
        assert!(r.cards[1].why.starts_with("one start per account"));
    }

    #[test]
    fn low_keeps_to_one_machine() {
        let mut a = machine("host-a", 48, 1.0, &[("work", 5.0, 0)]);
        a.capacity.as_mut().unwrap().lanes = 1;
        let m = [machine("host-b", 48, 1.0, &[("team", 5.0, 0)]), a];
        let r = run(&m, 4, Level::Low, &Limits::default());
        assert_eq!(starts(&r), [("host-a", "work")]);
    }

    #[test]
    fn a_machine_is_added_only_when_all_are_full_and_a_spend_cap_allows_it() {
        let mut m = [machine("host-a", 8, 4.0, &[("work", 5.0, 0)])];
        m[0].capacity.as_mut().unwrap().lanes = 2;
        let mut limits = Limits {
            max_machines: Some(3),
            ..Limits::default()
        };
        let r = run(&m, 2, Level::High, &limits);
        assert_eq!(r.cards[0].kind, Kind::Hold);
        assert!(r.cards[0].why.contains("no spend cap"));
        limits.spend_cap_usd = Some(200.0);
        assert_eq!(
            run(&m, 2, Level::High, &limits).cards[0].kind,
            Kind::AddMachine
        );
        // `medium` uses the machines that are up.
        assert_eq!(run(&m, 2, Level::Medium, &limits).cards[0].kind, Kind::Hold);
        m[0].capacity.as_mut().unwrap().lanes = 0;
        assert_eq!(starts(&run(&m, 1, Level::High, &limits)).len(), 1);
    }

    /// A session holding open work is handed off, never closed; one waiting
    /// on something alive, working or recently active is left alone.
    #[test]
    fn idle_sessions_close_only_when_they_hold_nothing() {
        let mut m = machine("host-a", 48, 1.0, &[]);
        let mut holds = row("holds", "idle", 9000);
        holds.holds = Some("branch track/x".into());
        let mut waits = row("waits", "idle", 9000);
        waits.waits = vec![serde_json::from_value(serde_json::json!({"on": "job 7"})).unwrap()];
        m.top.sessions = vec![
            row("empty", "idle", 9000),
            holds,
            waits,
            row("recent", "idle", 60),
            row("busy", "busy", 9000),
        ];
        let r = run(&[m], 0, Level::Off, &Limits::default());
        let got: Vec<_> = r
            .cards
            .iter()
            .map(|c| (c.kind, c.subject.as_str()))
            .collect();
        assert_eq!(got, [(Kind::HandOff, "holds"), (Kind::Stop, "empty")]);
    }

    #[test]
    fn the_same_proposals_compare_equal_when_only_the_load_moved() {
        let a = run(
            &[machine("host-a", 16, 100.0, &[])],
            0,
            Level::Low,
            &Limits::default(),
        );
        let b = run(
            &[machine("host-a", 16, 120.0, &[])],
            0,
            Level::Low,
            &Limits::default(),
        );
        let c = run(
            &[machine("host-a", 16, 1.0, &[])],
            0,
            Level::Low,
            &Limits::default(),
        );
        assert_ne!(a, b);
        assert!(a.same_cards(&b) && !a.same_cards(&c));
    }

    #[test]
    fn ready_work_is_what_no_live_session_or_person_holds() {
        let node = |id: &str, outcome: &str, owner: &str, critical: bool, slack: i64| {
            serde_json::json!({"id": id, "title": id, "outcome": outcome, "owner": owner,
                "age": 0, "finish": 0, "slack": slack, "critical": critical, "rung": 0})
        };
        let mut s: Status = serde_json::from_value(serde_json::json!({
            "schema_version": 1, "program": "p", "title": "P", "at": 0, "finish": 0,
            "critical": [],
            "nodes": [
                node("slack", "silent", "unassigned", false, 50),
                node("tight", "silent", "lane:x", false, 5),
                node("worked", "on_track", "lane:y", true, 0),
                node("crit", "silent", "session:gone", true, 0),
                node("held", "silent", "session:live", true, 0),
                node("done", "done", "unassigned", true, 0),
                node("later", "waiting", "unassigned", true, 0),
                node("theirs", "silent", "person:sam", true, 0),
            ],
        }))
        .unwrap();
        s.nodes[4].owner_state = Some("busy".into());
        let got: Vec<_> = ready_of(&s, None).into_iter().map(|r| r.id).collect();
        assert_eq!(got, ["p/crit", "p/tight", "p/slack"]);
    }

    #[test]
    fn a_start_needs_a_repository_and_carries_the_programs_grant() {
        let node = |id: &str, slack: i64| {
            serde_json::json!({"id": id, "title": id, "outcome": "silent", "owner": "unassigned",
                "age": 0, "finish": 0, "slack": slack, "critical": false, "rung": 0})
        };
        let s: Status = serde_json::from_value(serde_json::json!({
            "schema_version": 1, "program": "p", "title": "P", "at": 0, "finish": 0,
            "critical": [], "nodes": [node("own", 1), node("graphs", 2)],
        }))
        .unwrap();
        let mut g: crate::WorkGraph = serde_json::from_value(serde_json::json!({
            "schema_version": 1, "program": "p", "grants": ["wake", "start"],
            "repo": "https://example.com/g.git",
            "nodes": [
                {"id": "own", "title": "Own repo", "repo": "/srv/own", "branch": "work/own",
                 "step": "open the PR", "done": {"kind": "pr_merged", "pr": "o/r#1"}},
                {"id": "graphs", "title": "Graph repo"},
            ],
        }))
        .unwrap();
        let r = ready_of(&s, Some(&g));
        assert_eq!(r[0].lane, "p.own");
        assert_eq!(
            (r[0].repo.as_deref(), r[0].branch.as_deref()),
            (Some("/srv/own"), Some("work/own"))
        );
        assert_eq!(r[1].repo.as_deref(), Some("https://example.com/g.git"));
        assert!(r[0].granted && r[0].brief.contains("Next step: open the PR"));
        assert!(r[0].brief.contains("Done when: get o/r#1 merged."));

        // Without the grant the card says a person starts it; without a
        // repository the work is held, never started.
        g.grants.retain(|x| *x != crate::Grant::Start);
        g.repo = None;
        let r = ready_of(&s, Some(&g));
        assert!(!r[0].granted && r[1].repo.is_none());
        let limits = Limits::default();
        let rep = pass(
            &[machine("host-a", 16, 1.0, &[("work", 10.0, 0)])],
            Some(&r),
            &[],
            &at(Level::Max, &limits, 1),
            &limits,
            0,
            60,
            NOW,
        );
        let start = rep.cards.iter().find(|c| c.kind == Kind::Start).unwrap();
        assert_eq!(start.subject, "p/own");
        assert!(start.why.contains("does not grant `start`"));
        let hold = rep.cards.iter().find(|c| c.subject == "p/graphs").unwrap();
        assert!(hold.kind == Kind::Hold && hold.why.contains("names no repository"));

        // A repository no lane can clone, or a branch no lease can guard.
        let mut x = Ready::named("p/x");
        x.repo = Some("o/r".into());
        assert!(unplaceable_card(&x).unwrap().why.contains("can clone"));
        x.repo = Some("https://example.com/r.git".into());
        assert!(unplaceable_card(&x).is_none());
        x.branch = Some("work/x".into());
        assert!(unplaceable_card(&x).unwrap().why.contains("no owner/name"));
        x.repo = Some("https://example.com/o/r.git".into());
        assert!(unplaceable_card(&x).is_none());
    }
}
