//! Turning what the sources show into block starts, block ends and
//! exchanges (design 51.4). The caller reads the pull requests, the bus,
//! the lock history and the event feeds; this module matches them to the
//! edges of a [`Prediction`].
//!
//! Pull requests show a state, so a start or end is the difference from the
//! last pass. The bus, lock history and feeds show events.

use std::collections::{BTreeMap, BTreeSet};

use regex::Regex;
use serde::{Deserialize, Serialize};

use super::actual::{PrFacts, same_head};
use super::coupling::{Prediction, SubKind, Substrate};
use super::observe::{Event, Mark, Model, Score, chance_allows, pair_key, raise_bits};
use super::reconcile::{NodeStatus, Status};
use super::{Owner, PrRef, WorkGraph};

/// Pull requests: conflicts, the base branch, its queue and reviews.
pub const SOURCE_PR: &str = "pr";
/// Bus messages.
pub const SOURCE_BUS: &str = "bus";
/// Lock history.
pub const SOURCE_LOCK: &str = "lock";
/// `coupling.events` feeds.
pub const SOURCE_EVENTS: &str = "events";
/// Seconds without a message after which the next one is a new exchange.
pub const EXCHANGE_GAP: i64 = 600;

/// What the readers remember between passes, kept in `model.json`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Readers {
    /// Reviewer edges whose pull request is green with no verdict at its
    /// head: the head and when that was first seen.
    pub green_since: BTreeMap<String, (String, i64)>,
    /// The last message of each owner pair.
    pub last_talk: BTreeMap<String, i64>,
    /// Where to read the bus from next.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bus_next: Option<u64>,
    /// Bytes read of each event feed, by path.
    pub feeds: BTreeMap<String, u64>,
    /// The last commit read of each lock history.
    pub locks: BTreeMap<String, String>,
    /// Today's messages.
    pub tally: Tally,
}

/// One day's bus messages: those between owners of active nodes, and all.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tally {
    /// The day, in days since 1970.
    pub day: i64,
    /// Messages between owners of active nodes.
    pub between: u64,
    /// Every other message: noise.
    pub noise: u64,
}

/// What the sources are matched against: one pass's nodes and edges.
#[derive(Debug)]
pub struct View<'a> {
    nodes: BTreeMap<&'a str, &'a NodeStatus>,
    prs: BTreeMap<&'a str, PrRef>,
    p: &'a Prediction,
    /// When the status was read.
    at: i64,
    /// Each owner and the names its sessions go by.
    names: BTreeMap<String, BTreeSet<String>>,
}

/// Two open pull requests of one repository that change a file in common.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathPair {
    /// The edge of the later one waiting on the earlier.
    pub key: String,
    /// `owner/repo`.
    pub repo: String,
    /// The later pull request's number and head.
    pub later: (u64, String),
    /// The earlier one's.
    pub earlier: (u64, String),
}

/// A bus message, as the readers need it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Msg {
    /// Unix seconds.
    pub at: i64,
    /// Names its sender goes by: agent, session, track.
    pub from: Vec<String>,
    /// Names it is addressed to.
    pub to: Vec<String>,
    /// Its topic.
    pub topic: String,
    /// Its text.
    pub text: String,
}

/// A line of a `coupling.events` feed.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct FeedLine {
    /// RFC 3339.
    pub time: String,
    /// The waiting node.
    pub waiting: String,
    /// What it waits on, `<kind>:<name>`.
    #[serde(default)]
    pub substrate: Option<String>,
    /// The node it waits for.
    #[serde(default)]
    pub blocking: Option<String>,
    /// `start` or `end`.
    pub mark: Mark,
}

/// How the commits of a lock history are read. Each pattern is matched on
/// the commit subject and names `lock` and `holder`.
#[derive(Debug, Clone)]
pub struct LockRule {
    /// A holder refused, or asking while another holds it.
    pub wait: Regex,
    /// A holder taking it.
    pub take: Regex,
}

impl LockRule {
    /// Compile both patterns; each needs the groups `lock` and `holder`.
    pub fn new(wait: &str, take: &str) -> Result<LockRule, String> {
        let one = |what: &str, p: &str| {
            let r = Regex::new(p).map_err(|e| format!("{what}: {e}"))?;
            for g in ["lock", "holder"] {
                if !r.capture_names().flatten().any(|n| n == g) {
                    return Err(format!("{what}: {p:?} has no group (?P<{g}>...)"));
                }
            }
            Ok(r)
        };
        Ok(LockRule {
            wait: one("wait", wait)?,
            take: one("take", take)?,
        })
    }
}

/// A state one source shows for an edge: blocked since a time, not
/// blocked, or not known.
struct Level {
    key: String,
    kind: SubKind,
    since: Result<Option<i64>, ()>,
    detail: String,
}

impl<'a> View<'a> {
    /// Index a pass. `aliases` gives every name a session goes by, for one
    /// of its names.
    pub fn new(
        graph: &WorkGraph,
        status: &'a Status,
        p: &'a Prediction,
        aliases: &dyn Fn(&str) -> Vec<String>,
    ) -> View<'a> {
        let active: BTreeSet<&str> = p.nodes.iter().map(|n| n.id.as_str()).collect();
        let nodes: BTreeMap<&str, &NodeStatus> = status
            .nodes
            .iter()
            .filter(|n| active.contains(n.id.as_str()))
            .map(|n| (n.id.as_str(), n))
            .collect();
        let prs = nodes
            .iter()
            .filter_map(|(id, n)| Some((*id, PrRef::parse(&n.pr.as_ref()?.pr)?)))
            .collect();
        let mut names: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for n in nodes.values() {
            let Ok(o) = Owner::parse(&n.owner) else {
                continue;
            };
            if o == Owner::Unassigned {
                continue;
            }
            let set = names.entry(n.owner.clone()).or_default();
            set.insert(o.name().to_owned());
            if let Owner::Lane(_) = &o {
                // The lane's members, under whichever program names it.
                let lane = graph.lanes.get(o.name());
                for m in lane.into_iter().flatten() {
                    set.extend(m.strip_prefix("session:").map(str::to_owned));
                }
            }
            for x in set.clone() {
                set.extend(aliases(&x));
            }
        }
        View {
            nodes,
            prs,
            p,
            at: status.at,
            names,
        }
    }

    /// The owner one of these names belongs to, when only one has it.
    fn owner_of(&self, names: &[String]) -> Option<&str> {
        let mut hits = self
            .names
            .iter()
            .filter(|(_, set)| names.iter().any(|n| set.contains(n)));
        let one = hits.next()?;
        hits.next().is_none().then_some(one.0.as_str())
    }

    /// The active nodes of an owner.
    fn nodes_of(&self, owner: &str) -> Vec<&str> {
        self.nodes
            .iter()
            .filter(|(_, n)| n.owner == owner)
            .map(|(id, _)| *id)
            .collect()
    }

    /// The active node a word names: its id, with or without its program,
    /// or its pull request. A word that fits two names neither.
    pub fn node_named(&self, word: &str) -> Option<&str> {
        let w = word.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '#');
        if w.is_empty() {
            return None;
        }
        if let Some((id, _)) = self.nodes.get_key_value(w) {
            return Some(id);
        }
        let only = |mut it: Box<dyn Iterator<Item = &'a str> + '_>| {
            let one = it.next()?;
            it.next().is_none().then_some(one)
        };
        if let Some((repo, n)) = w.split_once('#') {
            let n: u64 = n.parse().ok()?;
            let fits = move |r: &PrRef| r.number == n && (repo.is_empty() || r.repo == repo);
            return only(Box::new(
                self.prs
                    .iter()
                    .filter(move |(_, r)| fits(r))
                    .map(|(id, _)| *id),
            ));
        }
        only(Box::new(self.nodes.keys().copied().filter(|id| {
            id.split_once('/').is_some_and(|(_, bare)| bare == w)
        })))
    }

    /// The edge of `waiting` on a queue substrate.
    fn on_queue(&self, waiting: &str, s: &Substrate) -> Option<(String, SubKind)> {
        self.p
            .queues
            .iter()
            .find(|q| q.node == waiting && q.substrate.meets(s))
            .map(|q| (q.key.clone(), q.substrate.kind))
    }

    /// The edge of `waiting` on another node: what the two change in
    /// common, else a lock, signer or record both use, else `none`.
    fn on_node(&self, waiting: &str, other: &str) -> Option<(String, SubKind)> {
        let pair = self
            .p
            .pairs
            .iter()
            .find(|e| (e.a == waiting && e.b == other) || (e.b == waiting && e.a == other));
        if let Some(e) = pair
            && let Some(part) = e.parts.first()
        {
            let way = if e.a == waiting { &part.ab } else { &part.ba };
            let found = (way.key.clone(), part.kind);
            if part.kind != SubKind::None {
                return Some(found);
            }
            return self.shared_queue(waiting, other).or(Some(found));
        }
        self.shared_queue(waiting, other)
    }

    fn shared_queue(&self, waiting: &str, other: &str) -> Option<(String, SubKind)> {
        self.p
            .queues
            .iter()
            .filter(|q| q.node == waiting && q.others.iter().any(|o| o == other))
            .max_by_key(|q| q.substrate.kind.is_exclusive())
            .map(|q| (q.key.clone(), q.substrate.kind))
    }

    /// The edge of `waiting` on what a word names: a substrate, a node or a
    /// pull request.
    fn on_word(&self, waiting: &str, word: &str) -> Option<(String, SubKind)> {
        let w = word.trim_matches(|c: char| matches!(c, ',' | '.' | ';' | ':' | '(' | ')'));
        if let Ok(s) = Substrate::parse(w) {
            return self.on_queue(waiting, &s);
        }
        let other = self.node_named(w)?;
        (other != waiting)
            .then(|| self.on_node(waiting, other))
            .flatten()
    }

    /// The pairs of open pull requests whose heads are to be merged to see
    /// whether they conflict. The later one waits: it is the one that will
    /// be brought up to date with the other.
    pub fn path_pairs(&self) -> Vec<PathPair> {
        let open = |id: &str| {
            let pr = self.nodes.get(id)?.pr.as_ref()?;
            (pr.state == "OPEN" && !pr.head.is_empty()).then(|| Some((pr, self.prs.get(id)?)))?
        };
        let mut out = Vec::new();
        for e in &self.p.pairs {
            let Some(part) = e.parts.iter().find(|p| p.kind == SubKind::Path) else {
                continue;
            };
            let (Some((pa, ra)), Some((pb, rb))) = (open(&e.a), open(&e.b)) else {
                continue;
            };
            // Two nodes may carry one pull request.
            if ra.repo != rb.repo || ra.number == rb.number {
                continue;
            }
            let of = |p: &PrFacts, r: &PrRef| (r.number, p.head.clone());
            let a_later = (pa.opened_at, ra.number) > (pb.opened_at, rb.number);
            let (way, later, earlier) = if a_later {
                (&part.ab, of(pa, ra), of(pb, rb))
            } else {
                (&part.ba, of(pb, rb), of(pa, ra))
            };
            out.push(PathPair {
                key: way.key.clone(),
                repo: ra.repo.clone(),
                later,
                earlier,
            });
        }
        out
    }

    /// Starts and ends on pull requests since the last pass, and the edges
    /// whose state could not be read. `conflicts` says, per [`PathPair`]
    /// key, whether the two heads conflict; a pair that is absent was not
    /// read. `quiet` is how long a green head may go without a verdict.
    pub fn pr_events(
        &self,
        conflicts: &BTreeMap<String, bool>,
        quiet: &dyn Fn(&str) -> i64,
        m: &mut Model,
        now: i64,
    ) -> (Vec<Event>, BTreeSet<String>) {
        let mut levels: Vec<Level> = self
            .path_pairs()
            .into_iter()
            .map(|p| Level {
                detail: format!(
                    "{}#{} and #{}: their heads do not merge",
                    p.repo, p.later.0, p.earlier.0
                ),
                since: conflicts.get(&p.key).map(|c| c.then_some(now)).ok_or(()),
                key: p.key,
                kind: SubKind::Path,
            })
            .collect();
        let mut green = BTreeMap::new();
        for q in &self.p.queues {
            let Some(pr) = self.nodes.get(q.node.as_str()).and_then(|n| n.pr.as_ref()) else {
                continue;
            };
            let Some(r) = self.prs.get(q.node.as_str()) else {
                continue;
            };
            let unread = !pr.error.is_empty();
            if !unread && pr.state != "OPEN" {
                continue;
            }
            let (since, detail) = match q.substrate.kind {
                _ if unread => (Err(()), String::new()),
                SubKind::Branch if q.substrate.name == format!("{}:{}", r.repo, pr.base) => {
                    on_base(pr, now)
                }
                SubKind::Reviewers if q.substrate.name == r.repo => {
                    let seen = m.readers.green_since.get(&q.key);
                    let (since, first) = on_review(pr, seen, quiet(&q.node), now);
                    if let Some(f) = first {
                        green.insert(q.key.clone(), (pr.head.clone(), f));
                    }
                    (since, "green, and no verdict at its head".to_owned())
                }
                _ => continue,
            };
            levels.push(Level {
                key: q.key.clone(),
                kind: q.substrate.kind,
                since,
                detail: format!("{}: {detail}", pr.pr),
            });
        }
        m.readers.green_since = green;
        diff(levels, m, now)
    }

    /// Block starts, block ends and exchanges in bus messages, oldest
    /// first. `HOLD <node> [<thing>]` holds the node it names, for the
    /// thing it names or else for the sender's node; `[<node>] WAITS ON
    /// <thing>` is the sender's own wait; `GO <node>` ends either.
    pub fn bus_events(&self, msgs: &[Msg], m: &mut Model) -> Vec<Event> {
        let mut out = Vec::new();
        for msg in msgs.iter().filter(|x| x.topic != "dag") {
            let sender = self.owner_of(&msg.from);
            self.exchange(msg, sender, m, &mut out);
            if msg.topic == "ack" {
                continue;
            }
            let line = body(msg.text.lines().next().unwrap_or(""));
            let words: Vec<&str> = line.split_whitespace().collect();
            let verb = words.first().map_or("", |w| w.trim_end_matches(':'));
            let mine = || {
                let ns = self.nodes_of(sender?);
                (ns.len() == 1).then(|| ns[0])
            };
            let start = |waiting: &str, things: &[&str]| {
                things.iter().find_map(|w| self.on_word(waiting, w))
            };
            let found = match (verb, words.get(1..3)) {
                ("HOLD", _) => words[1..]
                    .iter()
                    .enumerate()
                    .find_map(|(i, w)| Some((self.node_named(w)?, i + 2)))
                    .and_then(|(held, rest)| {
                        start(held, &words[rest..]).or_else(|| {
                            let by = mine().filter(|b| *b != held)?;
                            self.on_node(held, by)
                        })
                    }),
                ("WAITS", Some(["ON", _])) => mine().and_then(|n| start(n, &words[2..])),
                (_, Some(["WAITS", "ON"])) => {
                    self.node_named(verb).and_then(|n| start(n, &words[3..]))
                }
                ("GO", _) => {
                    let named = words[1..].iter().find_map(|w| self.node_named(w));
                    if let Some(n) = named {
                        let ends = ends_of(m, &out, n, msg.at, line);
                        out.extend(ends);
                    }
                    None
                }
                _ => None,
            };
            if let Some((edge, kind)) = found {
                out.push(block(
                    edge,
                    kind,
                    Mark::Start,
                    msg.at,
                    SOURCE_BUS,
                    clip(line),
                ));
            }
        }
        out.extend(self.worked_again(m));
        out
    }

    /// Ends of every wait still open, whatever source began it, whose
    /// waiting node is no longer active. `batch` is this pass's events so
    /// far: a wait they began is open, one they ended is not.
    pub fn left(&self, m: &Model, batch: &[Event]) -> Vec<Event> {
        let mut open: BTreeMap<&str, (SubKind, i64, &str)> = m
            .edges
            .iter()
            .filter_map(|(k, e)| {
                let o = e.open.as_ref()?;
                Some((k.as_str(), (e.kind, o.at, o.source.as_str())))
            })
            .collect();
        for e in batch {
            if let Event::Block {
                edge,
                kind,
                mark,
                at,
                source,
                ..
            } = e
            {
                match mark {
                    Mark::Start => open.insert(edge, (*kind, *at, source)),
                    Mark::End => open.remove(edge.as_str()),
                };
            }
        }
        open.into_iter()
            .filter(|(k, _)| !self.nodes.contains_key(waiting_in(k)))
            .map(|(k, (kind, at, source))| {
                let why = "the waiting node is no longer active".to_owned();
                block(
                    k.to_owned(),
                    kind,
                    Mark::End,
                    m.updated.max(at),
                    source,
                    why,
                )
            })
            .collect()
    }

    /// Blocks the bus began whose node has since left an artifact other
    /// than a bus message. One whose node is no longer active is ended by
    /// [`View::left`].
    fn worked_again(&self, m: &Model) -> Vec<Event> {
        let mut out = Vec::new();
        for (key, e) in &m.edges {
            let Some(open) = e.open.as_ref().filter(|o| o.source == SOURCE_BUS) else {
                continue;
            };
            let Some(n) = self.nodes.get(waiting_in(key)) else {
                continue;
            };
            let Some(last) = n.last.as_deref().filter(|l| !l.starts_with("bus: ")) else {
                continue;
            };
            let at = self.at - n.age;
            if at > open.at {
                out.push(block(
                    key.clone(),
                    e.kind,
                    Mark::End,
                    at,
                    SOURCE_BUS,
                    clip(last),
                ));
            }
        }
        out
    }

    fn exchange(&self, msg: &Msg, sender: Option<&str>, m: &mut Model, out: &mut Vec<Event>) {
        let r = &mut m.readers;
        let day = msg.at.div_euclid(86_400);
        if r.tally.day != day {
            r.tally = Tally {
                day,
                ..Tally::default()
            };
        }
        let mut pairs = BTreeSet::new();
        if let Some(from) = sender.filter(|_| msg.topic != "ack") {
            for t in &msg.to {
                if let Some(to) = self.owner_of(std::slice::from_ref(t))
                    && to != from
                {
                    pairs.insert(pair_key(from, to));
                }
            }
        }
        if pairs.is_empty() {
            r.tally.noise += 1;
            return;
        }
        r.tally.between += 1;
        for pair in pairs {
            let last = r.last_talk.insert(pair.clone(), msg.at);
            if last.is_none_or(|l| msg.at - l > EXCHANGE_GAP) {
                out.push(Event::Exchange {
                    at: msg.at,
                    pair,
                    source: SOURCE_BUS.into(),
                });
            }
        }
    }

    /// Starts and ends in a lock history's commits, oldest first, each a
    /// time and a subject.
    pub fn lock_events(&self, commits: &[(i64, String)], rule: &LockRule) -> Vec<Event> {
        let mut out = Vec::new();
        for (at, subject) in commits {
            for (re, mark) in [(&rule.wait, Mark::Start), (&rule.take, Mark::End)] {
                let Some(c) = re.captures(subject) else {
                    continue;
                };
                let lock = Substrate {
                    kind: SubKind::Lock,
                    name: c["lock"].to_owned(),
                };
                let Some(owner) = self.owner_of(&[c["holder"].to_owned()]) else {
                    continue;
                };
                for n in self.nodes_of(owner) {
                    if let Some((edge, kind)) = self.on_queue(n, &lock) {
                        out.push(block(edge, kind, mark, *at, SOURCE_LOCK, clip(subject)));
                    }
                }
            }
        }
        out
    }

    /// One feed line as an event; an error names what is wrong with it, and
    /// a line about nodes or substrates this pass does not have is `None`.
    pub fn feed_event(&self, line: &str) -> Result<Option<Event>, String> {
        let l: FeedLine = serde_json::from_str(line).map_err(|e| e.to_string())?;
        let at = foremain_core::time::Timestamp::parse(&l.time)
            .ok_or_else(|| format!("time {:?} is not RFC 3339", l.time))?
            .unix;
        let Some(waiting) = self.node_named(&l.waiting) else {
            return Ok(None);
        };
        let by_thing = match &l.substrate {
            Some(s) => self.on_queue(waiting, &Substrate::parse(s)?),
            None => None,
        };
        let edge = by_thing.or_else(|| {
            let other = self.node_named(l.blocking.as_deref()?)?;
            self.on_node(waiting, other)
        });
        Ok(edge.map(|(edge, kind)| block(edge, kind, l.mark, at, SOURCE_EVENTS, String::new())))
    }
}

/// Whether a pull request waits on its base branch: it conflicts with it,
/// is behind one that requires it up to date, or queues behind another.
fn on_base(pr: &PrFacts, now: i64) -> (Result<Option<i64>, ()>, String) {
    if let Some(q) = pr.queue.as_ref().filter(|q| q.position > 1) {
        return (
            Ok(Some(q.at)),
            format!("number {} in the merge queue", q.position),
        );
    }
    match pr.base_state.as_str() {
        "conflicting" => (Ok(Some(now)), format!("conflicts with {}", pr.base)),
        "behind" => (Ok(Some(now)), format!("behind {}", pr.base)),
        "clean" if pr.queue_error.is_empty() => (Ok(None), String::new()),
        _ => (Err(()), String::new()),
    }
}

/// Whether a pull request waits for review, and when its head was first
/// seen green without a verdict.
fn on_review(
    pr: &PrFacts,
    seen: Option<&(String, i64)>,
    quiet: i64,
    now: i64,
) -> (Result<Option<i64>, ()>, Option<i64>) {
    let judged = pr.verdicts.iter().any(|v| same_head(&pr.head, &v.sha));
    if judged || pr.draft || !pr.failed.is_empty() || !pr.pending.is_empty() {
        return (Ok(None), None);
    }
    if pr.required.is_none() || !pr.checks_error.is_empty() {
        return (Err(()), None);
    }
    let first = seen.filter(|(h, _)| *h == pr.head).map_or(now, |(_, t)| *t);
    let due = first + quiet;
    (Ok((now >= due).then_some(due)), Some(first))
}

/// The starts and ends that take the open blocks of [`SOURCE_PR`] to
/// `levels`, and the edges whose level is not known.
fn diff(levels: Vec<Level>, m: &Model, now: i64) -> (Vec<Event>, BTreeSet<String>) {
    let mut out = Vec::new();
    let mut blind = BTreeSet::new();
    let mut shown = BTreeSet::new();
    let ours = |key: &str| {
        m.edges
            .get(key)
            .and_then(|e| e.open.as_ref())
            .map(|o| o.source == SOURCE_PR)
    };
    for l in levels {
        shown.insert(l.key.clone());
        match (l.since, ours(&l.key)) {
            (Err(()), _) => {
                blind.insert(l.key);
            }
            (Ok(Some(at)), None) => {
                out.push(block(l.key, l.kind, Mark::Start, at, SOURCE_PR, l.detail));
            }
            (Ok(None), Some(true)) => out.push(block(
                l.key,
                l.kind,
                Mark::End,
                now,
                SOURCE_PR,
                String::new(),
            )),
            _ => {}
        }
    }
    // An edge no level speaks for: its pull request merged or closed, or
    // the two no longer share a file.
    for (key, e) in &m.edges {
        if !shown.contains(key) && ours(key) == Some(true) {
            let gone = "merged, closed or no longer shared".to_owned();
            out.push(block(key.clone(), e.kind, Mark::End, now, SOURCE_PR, gone));
        }
    }
    (out, blind)
}

/// Ends of every open block of a node that the bus began, those begun by
/// an earlier message of this batch included.
fn ends_of(m: &Model, batch: &[Event], node: &str, at: i64, why: &str) -> Vec<Event> {
    let mut open: BTreeMap<&str, SubKind> = m
        .edges
        .iter()
        .filter(|(_, e)| e.open.as_ref().is_some_and(|o| o.source == SOURCE_BUS))
        .map(|(k, e)| (k.as_str(), e.kind))
        .collect();
    for e in batch {
        if let Event::Block {
            edge, kind, mark, ..
        } = e
        {
            match mark {
                Mark::Start => open.insert(edge, *kind),
                Mark::End => open.remove(edge.as_str()),
            };
        }
    }
    open.into_iter()
        .filter(|(k, _)| waiting_in(k) == node)
        .map(|(k, kind)| block(k.to_owned(), kind, Mark::End, at, SOURCE_BUS, clip(why)))
        .collect()
}

/// The waiting node of an edge key.
pub fn waiting_in(key: &str) -> &str {
    key.split_once(" > ").map_or(key, |(w, _)| w)
}

fn block(edge: String, kind: SubKind, mark: Mark, at: i64, source: &str, detail: String) -> Event {
    Event::Block {
        at,
        edge,
        kind,
        mark,
        source: source.into(),
        detail,
    }
}

fn clip(s: &str) -> String {
    s.chars().take(120).collect()
}

/// A message's first line after its address: `TO <kind> <name>:`, `[...]`
/// and `<sender>:` or `<sender> -> <name>:`, any number of them.
fn body(line: &str) -> &str {
    let mut l = line.trim_start();
    loop {
        if let Some(rest) = l.strip_prefix('[').and_then(|r| r.split_once(']')) {
            l = rest.1.trim_start();
            continue;
        }
        let Some((head, rest)) = l.split_once(": ") else {
            return l;
        };
        let words: Vec<&str> = head.split_whitespace().collect();
        let address = match words.as_slice() {
            ["HOLD" | "GO" | "WAITS", ..] => false,
            ["TO", ..] => words.len() <= 3,
            [_] => true,
            [_, "->", ..] => words.len() <= 4,
            [_, id] => id.starts_with('(') && id.ends_with(')'),
            _ => false,
        };
        if !address {
            return l;
        }
        l = rest.trim_start();
    }
}

/// The windows scored lately and which of them a person should see (51.5).
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Surprises {
    /// Windows scored.
    pub scored: usize,
    /// Of those, outside their interval.
    pub outside: usize,
    /// How many chance alone puts outside.
    pub by_chance: usize,
    /// Those whose bits pass the threshold, most surprising first.
    pub raised: Vec<Score>,
}

impl Surprises {
    /// Judge the windows scored since `since`.
    pub fn since(events: &[Event], since: i64) -> Surprises {
        let recent: Vec<&Score> = events
            .iter()
            .filter_map(|e| match e {
                Event::Scored(s) if s.to >= since => Some(s),
                _ => None,
            })
            .collect();
        let bar = raise_bits(recent.len());
        let mut raised: Vec<Score> = recent
            .iter()
            .filter(|s| s.surprising() && s.bits >= bar)
            .map(|s| (*s).clone())
            .collect();
        raised.sort_by(|a, b| b.bits.total_cmp(&a.bits));
        Surprises {
            scored: recent.len(),
            outside: recent.iter().filter(|s| s.surprising()).count(),
            by_chance: chance_allows(recent.len()),
            raised,
        }
    }

    /// In lines; nothing when no window was scored.
    pub fn render(&self) -> String {
        if self.scored == 0 {
            return String::new();
        }
        let mut out = format!(
            "surprises in the last day: {} of {} scored windows outside their interval, {} expected by chance\n",
            self.outside, self.scored, self.by_chance
        );
        for l in self.lines() {
            out.push_str(&format!("  {l}\n"));
        }
        out
    }

    /// Each raised window in a line.
    pub fn lines(&self) -> Vec<String> {
        self.raised
            .iter()
            .map(|s| {
                format!(
                    "{}: {} {}, {} to {} predicted over {:.0} h, {:.1} bits{}",
                    s.key,
                    s.observed,
                    if s.kind.is_some() {
                        "blocks"
                    } else {
                        "exchanges"
                    },
                    s.interval.0,
                    s.interval.1,
                    s.hours,
                    s.bits,
                    if s.kind == Some(SubKind::None) && s.above() {
                        "; they share something the graph does not name: add it to `uses` of both"
                    } else {
                        ""
                    }
                )
            })
            .collect()
    }
}

#[cfg(test)]
mod tests;
