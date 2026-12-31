//! Nothing waits unseen (design 54): every wait there is at this moment,
//! for whom or what, since when, and whether it is past its limit.
//!
//! No I/O: sessions, jobs, nodes, results and machines come in as plain
//! states with the clock. [`tell::Deliver`] is where telling somebody is
//! connected; nothing here sends anything.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

pub mod config;
pub mod record;
pub mod tell;

/// A session idle for longer than this is left to close-out (25.5), unless
/// it was waiting before; seconds.
pub const RECENT_SECS: i64 = 24 * 3600;
/// The least a forecast has to move to be reported, and what counts as the
/// limit of a kind that has none when its doubling is told, seconds.
pub const STEP_SECS: i64 = 600;

/// What kind of wait it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    /// A machine is under its floor of free disk.
    Floor,
    /// What a session waited for is gone.
    Dead,
    /// A lane ended its turn, holds open work and has no next piece.
    Turn,
    /// A job stands in a queue or is held.
    Room,
    /// A finished result that nobody has looked at.
    Look,
    /// Ready work that no lane has.
    Start,
    /// A session stopped at its account's usage limit.
    Account,
    /// A question to a person.
    Answer,
    /// A session follows something that is alive.
    Run,
    /// A node follows another node of its graph.
    Step,
}

impl Kind {
    /// Every kind, the most pressing first.
    pub const ALL: [Kind; 10] = [
        Kind::Floor,
        Kind::Dead,
        Kind::Turn,
        Kind::Room,
        Kind::Look,
        Kind::Start,
        Kind::Account,
        Kind::Answer,
        Kind::Run,
        Kind::Step,
    ];

    /// The word shown.
    pub fn word(self) -> &'static str {
        match self {
            Kind::Floor => "floor",
            Kind::Dead => "dead",
            Kind::Turn => "turn",
            Kind::Room => "room",
            Kind::Look => "look",
            Kind::Start => "start",
            Kind::Account => "account",
            Kind::Answer => "answer",
            Kind::Run => "run",
            Kind::Step => "step",
        }
    }

    /// How long an unplanned wait of this kind may last, in seconds; `None`
    /// for the kinds that are always planned.
    pub fn limit(self) -> Option<i64> {
        match self {
            Kind::Floor | Kind::Dead => Some(0),
            Kind::Turn => Some(180),
            Kind::Room => Some(240),
            Kind::Look | Kind::Start | Kind::Account => Some(600),
            Kind::Answer => Some(1800),
            Kind::Run | Kind::Step => None,
        }
    }
}

/// What a session is doing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Doing {
    /// Working: it waits for nothing.
    Busy,
    /// Asks a person.
    Asks(String),
    /// Stopped at a usage limit.
    Limit(String),
    /// Follows something alive.
    On(String),
    /// Follows something that is gone.
    Dead {
        /// Why it counts as gone, in words that may change with the clock.
        why: String,
        /// What it follows, the same as long as it follows it.
        what: String,
    },
    /// Its turn ended and it follows nothing.
    Ended,
}

/// A session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lane {
    /// Its session id.
    pub id: String,
    /// The name people and graphs use for it.
    pub name: String,
    /// Its machine.
    pub machine: String,
    /// What it does.
    pub doing: Doing,
    /// Since when (Unix seconds).
    pub since: i64,
    /// It holds open work: a branch, a worktree or a lane's lease.
    pub holds: bool,
}

/// A job in a queue, not running.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    /// Its name.
    pub name: String,
    /// The machine whose queue it stands in.
    pub machine: String,
    /// Since when.
    pub since: i64,
    /// Why it does not run, in its queue's words.
    pub why: String,
}

/// An open node of a program's work graph.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    /// `<program>/<node>`.
    pub id: String,
    /// Its program.
    pub program: String,
    /// The lane or session that owns it, without its prefix.
    pub owner: Option<String>,
    /// The nodes it still depends on; none when it is ready.
    pub after: Vec<String>,
    /// Ready, and no lane has it.
    pub free: bool,
    /// Since when it is ready.
    pub since: Option<i64>,
    /// When the nodes it depends on should be done.
    pub deadline: Option<i64>,
}

/// A finished result laid out to be looked at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finished {
    /// Its name.
    pub name: String,
    /// The machine or program it was read from.
    pub source: String,
    /// When it was finished; `None` when that is not known, and then any
    /// look ends its wait.
    pub at: Option<i64>,
    /// When somebody last looked at it.
    pub looked: Option<i64>,
    /// Who is to look, when that is known.
    pub by: Option<String>,
}

/// A machine's free disk against its floor, in GiB.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Disk {
    /// The machine.
    pub machine: String,
    /// Free now.
    pub free: u64,
    /// Never under this.
    pub floor: u64,
}

/// Everything the waits are read from.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct States {
    /// Sessions.
    pub lanes: Vec<Lane>,
    /// Jobs that do not run yet.
    pub jobs: Vec<Job>,
    /// Open nodes.
    pub nodes: Vec<Node>,
    /// Results.
    pub finished: Vec<Finished>,
    /// Machines.
    pub disks: Vec<Disk>,
    /// The sessions with an open wait in the record, by id: age alone ends
    /// none of these.
    pub waiting: BTreeSet<String>,
}

/// Who can end a wait.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", tag = "who", content = "name")]
pub enum Resolver {
    /// The one who hands out the work.
    Lead,
    /// A person.
    Person,
    /// This session, by its id.
    Session(String),
    /// Whoever keeps this machine.
    Machine(String),
    /// This named one.
    Named(String),
}

/// One wait.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Wait {
    /// The same as long as the wait lasts: `<kind>:<source>/<who>`.
    pub key: String,
    /// Its kind.
    pub kind: Kind,
    /// Who waits.
    pub who: String,
    /// The session that stands still, when it is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// For whom or what.
    pub on: String,
    /// What a `dead` wait stands for, whatever the session does meanwhile.
    #[serde(skip)]
    pub cause: Option<String>,
    /// Who can end it.
    pub resolver: Resolver,
    /// The machine or program it was read from.
    pub source: String,
    /// It follows an edge of a graph or something alive.
    pub planned: bool,
    /// Since when; `None` when one reading cannot tell.
    pub since: Option<i64>,
    /// When it should have ended: for an unplanned wait, its start and its
    /// kind's limit. `None` for a wait that nothing bounds.
    pub deadline: Option<i64>,
    /// Seconds it has lasted.
    pub age: Option<i64>,
    /// Seconds past its deadline; `None` when it is not past it.
    pub overdue: Option<i64>,
}

impl Wait {
    fn new(kind: Kind, source: &str, who: &str, on: String, resolver: Resolver) -> Wait {
        Wait {
            key: format!("{}:{source}/{who}", kind.word()),
            kind,
            who: who.to_owned(),
            session: None,
            on,
            cause: None,
            resolver,
            source: source.to_owned(),
            planned: kind.limit().is_none(),
            since: None,
            deadline: None,
            age: None,
            overdue: None,
        }
    }

    /// The wait of a session: two may carry one name, so its key is its id.
    fn of(mut self, l: &Lane) -> Wait {
        self.key = format!("{}:{}/{}", self.kind.word(), self.source, l.id);
        self.session = Some(l.id.clone());
        self
    }

    fn since(mut self, t: i64) -> Wait {
        self.since = Some(t);
        self
    }

    /// Set the deadline of an unplanned wait, the age and the time overdue.
    pub fn clock(&mut self, now: i64) {
        self.age = self.since.map(|s| (now - s).max(0));
        if !self.planned {
            self.deadline = match (self.kind.limit(), self.since) {
                (Some(l), Some(s)) => Some(s.min(now).saturating_add(l)),
                // Nothing to wait out: over its limit from the first reading.
                (Some(0), None) => Some(now),
                _ => None,
            };
        }
        self.overdue = self.deadline.filter(|d| now >= *d).map(|d| now - d);
    }
}

/// Every wait in `s` at `now`: those past their deadline first, the longest
/// overdue first, then the oldest.
pub fn waits(s: &States, now: i64) -> Vec<Wait> {
    let mut out: Vec<Wait> = s.lanes.iter().filter_map(|l| of_lane(l, s, now)).collect();
    out.extend(s.jobs.iter().map(|j| {
        let r = Resolver::Machine(j.machine.clone());
        Wait::new(
            Kind::Room,
            &j.machine,
            &j.name,
            format!("room: {}", j.why),
            r,
        )
        .since(j.since)
    }));
    for n in &s.nodes {
        if !n.after.is_empty() {
            let on = n.after.join(", ");
            let r = Resolver::Named(n.after[0].clone());
            let mut w = Wait::new(Kind::Step, &n.program, &n.id, on, r);
            w.deadline = n.deadline;
            out.push(w);
        } else if n.free {
            let mut w = Wait::new(
                Kind::Start,
                &n.program,
                &n.id,
                "a lane".into(),
                Resolver::Lead,
            );
            w.since = n.since;
            out.push(w);
        }
    }
    for f in &s.finished {
        if f.looked.is_some_and(|l| f.at.is_none_or(|at| l >= at)) {
            continue;
        }
        let (on, r) = match &f.by {
            Some(b) => (format!("a look by {b}"), Resolver::Named(b.clone())),
            None => ("a look".into(), Resolver::Lead),
        };
        let mut w = Wait::new(Kind::Look, &f.source, &f.name, on, r);
        w.since = f.at;
        out.push(w);
    }
    for d in s.disks.iter().filter(|d| d.free < d.floor) {
        let on = format!("room: {} GiB free, its floor is {}", d.free, d.floor);
        let r = Resolver::Machine(d.machine.clone());
        out.push(Wait::new(Kind::Floor, &d.machine, "disk", on, r));
    }
    for w in &mut out {
        w.clock(now);
    }
    sort(&mut out);
    out
}

/// The order of [`waits`].
pub fn sort(w: &mut [Wait]) {
    w.sort_by(|a, b| (b.overdue, b.age, a.kind, &a.key).cmp(&(a.overdue, a.age, b.kind, &b.key)));
}

fn of_lane(l: &Lane, s: &States, now: i64) -> Option<Wait> {
    let (kind, on, r) = match &l.doing {
        Doing::Busy => return None,
        Doing::Asks(q) => (Kind::Answer, q.clone(), Resolver::Person),
        Doing::Limit(why) => (Kind::Account, why.clone(), Resolver::Lead),
        Doing::On(what) => (Kind::Run, what.clone(), Resolver::Named(what.clone())),
        _ if now - l.since > RECENT_SECS && !s.waiting.contains(&l.id) => return None,
        Doing::Dead { why, .. } => (Kind::Dead, why.clone(), Resolver::Session(l.id.clone())),
        Doing::Ended => {
            let own: Vec<&Node> = s
                .nodes
                .iter()
                .filter(|n| n.owner.as_ref().is_some_and(|o| *o == l.name || *o == l.id))
                .collect();
            // Every node it owns follows another: the graph planned this.
            if !own.is_empty() && own.iter().all(|n| !n.after.is_empty()) {
                let after: BTreeSet<&str> = own
                    .iter()
                    .flat_map(|n| n.after.iter().map(String::as_str))
                    .collect();
                let on = after.into_iter().collect::<Vec<_>>().join(", ");
                let first = own[0].after[0].clone();
                let mut w =
                    Wait::new(Kind::Turn, &l.machine, &l.name, on, Resolver::Named(first)).of(l);
                w.planned = true;
                // It can go on when the first of its nodes can.
                w.deadline = own.iter().filter_map(|n| n.deadline).min();
                w.since = Some(l.since);
                return Some(w);
            }
            if !l.holds && own.is_empty() {
                return None;
            }
            (Kind::Turn, "its next piece".into(), Resolver::Lead)
        }
    };
    let mut w = Wait::new(kind, &l.machine, &l.name, on, r)
        .of(l)
        .since(l.since);
    if let Doing::Dead { what, .. } = &l.doing {
        w.cause = Some(what.clone());
    }
    Some(w)
}

#[cfg(test)]
mod tests;
