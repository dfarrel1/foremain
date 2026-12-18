//! What coordination does to hunger (design 51.8): which ready items to
//! hold because a second lane could not make progress on them, how long,
//! and whom to offer them to; and the `coupling` block of `status.json`
//! that the status surface and hunger read.

use std::collections::{BTreeMap, BTreeSet};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::WorkGraph;
use super::coupling::{Prediction, SubKind, Wait};
use super::goldilocks::{Card, Kind, Ready, Report};
use super::moves::{Length, Proposals};
use super::observe::Model;
use super::reconcile::Status;

/// `coupling.hold_above`: the share of an item's remaining hours its
/// expected wait must reach to hold it.
pub const HOLD_ABOVE: f64 = 0.5;
/// Edges a program's block keeps.
pub const EDGES_SHOWN: usize = 10;
/// An edge whose expected wait rounds to zero hours is left out of the
/// block.
const SHOWN_FROM_HOURS: f64 = 0.005;
const HOUR: f64 = 3600.0;

/// The `coupling` block of a program's `status.json` (51.8).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Block {
    /// The pass it was made from (Unix seconds).
    pub at: i64,
    /// `coupling.hold` is `on`: a held item gets no `start` card. Otherwise
    /// holds are shown and the item starts anyway.
    pub hold: bool,
    /// The edges with a node of this program, the largest expected wait
    /// first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub edges: Vec<EdgeLine>,
    /// The program's items held, or that would be in shadow mode.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub held: Vec<Held>,
    /// The program's separable nodes (51.6).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub separable: Vec<String>,
}

/// One edge as the status surface shows it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct EdgeLine {
    /// A queue substrate, or two nodes as `<a> <-> <b>`.
    pub on: String,
    /// Its kind; for a pair, the kind of its likeliest part.
    pub kind: SubKind,
    /// The nodes: the one taking turns, or the pair.
    pub nodes: Vec<String>,
    /// Chance of a block over the remaining hours or the overlap.
    pub p_block: f64,
    /// 5th to 95th percentile hourly chance.
    pub interval: (f64, f64),
    /// Expected wait, hours.
    pub expected_h: f64,
    /// P10 of one block's length, hours.
    pub p10_h: f64,
    /// P90 of one block's length, hours.
    pub p90_h: f64,
    /// Blocks observed on it.
    pub blocks: f64,
    /// Trial hours observed on it.
    pub hours: f64,
    /// Its kind is provisional (51.5).
    pub provisional: bool,
    /// The move proposed for it (51.7), in words.
    #[serde(default, rename = "move", skip_serializing_if = "Option::is_none")]
    pub mv: Option<String>,
}

/// An item held (51.8).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Held {
    /// The item, `<program>/<node>`.
    pub node: String,
    /// What it waits for: a substrate, or the node it shares files with.
    pub on: String,
    /// The kind of that edge.
    pub kind: SubKind,
    /// The nodes it would wait on.
    pub waits_on: Vec<String>,
    /// Expected wait, hours.
    pub expected_h: f64,
    /// The item's remaining hours, P50.
    pub remaining_h: f64,
    /// When the hold began.
    pub since: i64,
    /// When its expected wait has passed and it ends.
    pub until: i64,
    /// The owner the item is offered to as its next.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offer_to: Option<String>,
    /// The node of that owner it follows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offer_after: Option<String>,
}

/// What the hold test reads.
#[derive(Debug, Clone, Copy)]
pub struct Input<'a> {
    /// The predictions.
    pub prediction: &'a Prediction,
    /// The model, for which kinds are provisional and how long a path
    /// block lasts.
    pub model: &'a Model,
    /// Every program's graph as one, node ids `<program>/<node>`.
    pub graph: &'a WorkGraph,
    /// Its status.
    pub status: &'a Status,
    /// The work left in each node not done.
    pub lengths: &'a BTreeMap<String, Length>,
    /// The ready items hunger lists, in its order.
    pub ready: &'a [String],
    /// `coupling.hold_above`.
    pub hold_above: f64,
    /// The clock.
    pub now: i64,
}

/// A ready item that meets the hold test now, on its worst edge.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    /// What it waits for.
    pub on: String,
    /// The edge's kind.
    pub kind: SubKind,
    /// The nodes it would wait on.
    pub waits_on: Vec<String>,
    /// Expected wait, hours.
    pub expected_h: f64,
    /// Remaining hours.
    pub remaining_h: f64,
}

/// Each ready item that one edge would hold (the table of 51.8), on the
/// edge with the largest expected wait. The items are taken in hunger's
/// order: one that is not held is about to start, so those after it wait
/// on it, and two that nobody works on never hold each other.
pub fn candidates(i: &Input<'_>) -> BTreeMap<String, Candidate> {
    let done = |id: &str| {
        let n = i.status.nodes.iter().find(|s| s.id == id);
        n.is_none_or(|n| n.outcome == super::reconcile::Outcome::Done)
    };
    let depended: BTreeSet<&str> = i
        .graph
        .nodes
        .iter()
        .filter(|n| !done(&n.id))
        .flat_map(|n| n.depends_on.iter().map(String::as_str))
        .collect();
    let path_h = i.model.wait_fit(SubKind::Path, i.now).mean() / HOUR;
    let mut idle: BTreeSet<&str> = i.ready.iter().map(String::as_str).collect();
    let mut out = BTreeMap::new();
    for id in i.ready {
        let remaining_h = i.lengths.get(id).map_or(0.0, |l| l.p50 / HOUR);
        let worst = if depended.contains(id.as_str()) || remaining_h <= 0.0 {
            None
        } else {
            edges_of(i, id, remaining_h, path_h, &idle)
                .into_iter()
                .filter(|c| c.expected_h >= i.hold_above * remaining_h)
                .max_by(|a, b| a.expected_h.total_cmp(&b.expected_h))
        };
        match worst {
            Some(c) => {
                out.insert(id.clone(), c);
            }
            None => {
                idle.remove(id.as_str());
            }
        }
    }
    out
}

/// The edges of `id` of a kind that can hold it, with the nodes on them
/// that are not `idle`.
fn edges_of(
    i: &Input<'_>,
    id: &str,
    remaining_h: f64,
    path_h: f64,
    idle: &BTreeSet<&str>,
) -> Vec<Candidate> {
    let open = |k: SubKind| !i.model.is_provisional(k);
    let mut out = Vec::new();
    for q in i.prediction.queues.iter().filter(|q| q.node == id) {
        let kind = q.substrate.kind;
        let users: Vec<String> = q
            .others
            .iter()
            .filter(|o| !idle.contains(o.as_str()))
            .cloned()
            .collect();
        let full = q
            .capacity
            .is_some_and(|c| !users.is_empty() && users.len() >= c as usize);
        if kind.is_exclusive() && full && open(kind) {
            out.push(Candidate {
                on: q.substrate.to_string(),
                kind,
                waits_on: users,
                expected_h: q.wait.expected_h,
                remaining_h,
            });
        }
    }
    if !open(SubKind::Path) {
        return out;
    }
    for e in &i.prediction.pairs {
        let (other, first) = match (e.a == id, e.b == id) {
            (true, _) => (&e.b, true),
            (_, true) => (&e.a, false),
            _ => continue,
        };
        if idle.contains(other.as_str()) {
            continue;
        }
        for part in e.parts.iter().filter(|p| p.kind == SubKind::Path) {
            let way = if first { &part.ab } else { &part.ba };
            out.push(Candidate {
                on: part
                    .shared
                    .first()
                    .map_or_else(|| other.clone(), |s| format!("{s} with {other}")),
                kind: SubKind::Path,
                waits_on: vec![other.clone()],
                expected_h: way.p_block * path_h,
                remaining_h,
            });
        }
    }
    out
}

/// `dag/coupling/holds.json`: every hold begun, so an item is held once
/// and its expected wait is counted from the first pass that held it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Ledger {
    /// By item.
    pub holds: BTreeMap<String, Kept>,
}

/// One hold.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Kept {
    /// When it began.
    pub since: i64,
    /// When its expected wait has passed.
    pub until: i64,
    /// When it ended; it is not held again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<i64>,
}

impl Ledger {
    /// Hold what the test holds now, end what it no longer does or whose
    /// wait has passed, and forget items no longer active. Returns the
    /// items held, each with its hold.
    pub fn update(
        &mut self,
        found: &BTreeMap<String, Candidate>,
        active: &BTreeSet<String>,
        now: i64,
    ) -> BTreeMap<String, Kept> {
        self.holds.retain(|id, _| active.contains(id));
        for (id, k) in &mut self.holds {
            let free = !found.contains_key(id);
            if k.ended.is_none() && (free || now >= k.until) {
                k.ended = Some(now);
            }
        }
        for (id, c) in found {
            self.holds.entry(id.clone()).or_insert_with(|| Kept {
                since: now,
                // Whole seconds of the expected wait.
                #[allow(clippy::cast_possible_truncation)]
                until: now + (c.expected_h * HOUR).ceil() as i64,
                ended: None,
            });
        }
        self.holds
            .iter()
            .filter(|(_, k)| k.ended.is_none())
            .map(|(id, k)| (id.clone(), *k))
            .collect()
    }
}

/// The owner to offer a held item to, and the node of theirs it follows:
/// the first node it waits on that someone owns.
fn offer_of(status: &Status, waits_on: &[String]) -> Option<(String, String)> {
    waits_on.iter().find_map(|w| {
        status
            .nodes
            .iter()
            .find(|n| &n.id == w && n.owner != "unassigned" && !n.owner.is_empty())
            .map(|n| (n.owner.clone(), w.clone()))
    })
}

/// The items held, with whom each is offered to.
pub fn held(
    status: &Status,
    found: &BTreeMap<String, Candidate>,
    kept: &BTreeMap<String, Kept>,
) -> Vec<Held> {
    kept.iter()
        .filter_map(|(id, k)| {
            let c = found.get(id)?;
            let offer = offer_of(status, &c.waits_on);
            Some(Held {
                node: id.clone(),
                on: c.on.clone(),
                kind: c.kind,
                waits_on: c.waits_on.clone(),
                expected_h: c.expected_h,
                remaining_h: c.remaining_h,
                since: k.since,
                until: k.until,
                offer_to: offer.as_ref().map(|o| o.0.clone()),
                offer_after: offer.map(|o| o.1),
            })
        })
        .collect()
}

/// The edges of a prediction as the block shows them, the largest
/// expected wait first; `of` says whether a node is the program's.
pub fn edges(
    p: &Prediction,
    model: &Model,
    moves: &Proposals,
    of: &dyn Fn(&str) -> bool,
) -> Vec<EdgeLine> {
    let counts = |keys: &[&str]| {
        keys.iter().fold((0.0, 0.0), |(b, h), k| {
            model
                .edges
                .get(*k)
                .map_or((b, h), |e| (b + e.counts.blocks, h + e.counts.hours))
        })
    };
    let mv = |on: &str| {
        moves
            .moves
            .iter()
            .find(|m| m.on == on)
            .map(|m| m.text.clone())
    };
    let line = |on: String,
                kind: SubKind,
                nodes: Vec<String>,
                p_block: f64,
                interval: (f64, f64),
                w: &Wait,
                keys: &[&str]| {
        let (blocks, hours) = counts(keys);
        EdgeLine {
            mv: mv(&on),
            on,
            kind,
            nodes,
            p_block,
            interval,
            expected_h: w.expected_h,
            p10_h: w.p10_h,
            p90_h: w.p90_h,
            blocks,
            hours,
            provisional: model.is_provisional(kind),
        }
    };
    let mut out: Vec<EdgeLine> = Vec::new();
    for q in p.queues.iter().filter(|q| of(&q.node)) {
        out.push(line(
            q.substrate.to_string(),
            q.substrate.kind,
            vec![q.node.clone()],
            q.p_block,
            q.interval,
            &q.wait,
            &[&q.key],
        ));
    }
    for e in p.pairs.iter().filter(|e| of(&e.a) || of(&e.b)) {
        let Some(top) = e.parts.iter().max_by(|x, y| {
            x.ab.p_block
                .max(x.ba.p_block)
                .total_cmp(&y.ab.p_block.max(y.ba.p_block))
        }) else {
            continue;
        };
        let way = if top.ab.p_block >= top.ba.p_block {
            &top.ab
        } else {
            &top.ba
        };
        let keys: Vec<&str> = e
            .parts
            .iter()
            .flat_map(|x| [x.ab.key.as_str(), x.ba.key.as_str()])
            .collect();
        out.push(line(
            format!("{} <-> {}", e.a, e.b),
            top.kind,
            vec![e.a.clone(), e.b.clone()],
            e.p_either,
            way.interval,
            &e.wait,
            &keys,
        ));
    }
    out.retain(|l| l.expected_h >= SHOWN_FROM_HOURS);
    out.sort_by(|a, b| b.expected_h.total_cmp(&a.expected_h).then(a.on.cmp(&b.on)));
    out.truncate(EDGES_SHOWN);
    out
}

/// Hunger's cards for the items the blocks hold, and the ready work left
/// to start: with `hold` on, a held item is taken off it; in shadow mode it
/// stays, and its cards say `would`. An item no longer ready, such as one
/// whose lane started since, gets no card, and neither does one of
/// `released` ([`unstarted`]).
pub fn cards(
    blocks: &[&Block],
    ready: Vec<Ready>,
    released: &BTreeSet<String>,
    now: i64,
) -> (Vec<Ready>, Vec<Card>) {
    let ids: BTreeSet<&str> = ready
        .iter()
        .map(|r| r.id.as_str())
        .filter(|id| !released.contains(*id))
        .collect();
    let mut cards = Vec::new();
    let mut taken = BTreeSet::new();
    for b in blocks {
        let would = if b.hold { "" } else { "would " };
        for h in b.held.iter().filter(|h| ids.contains(h.node.as_str())) {
            #[allow(clippy::cast_precision_loss)]
            let left = (h.until - now).max(0) as f64 / HOUR;
            cards.push(Card {
                kind: Kind::Hold,
                subject: h.node.clone(),
                machine: None,
                account: None,
                why: format!(
                    "{would}hold: waits for {} ({}), expected {:.1} h of its {:.1} h left; ends within {left:.1} h{}",
                    h.on,
                    h.kind,
                    h.expected_h,
                    h.remaining_h,
                    if b.hold {
                        ""
                    } else {
                        " · coupling.hold is shadow, so it starts"
                    },
                ),
            });
            if let (Some(to), Some(after)) = (&h.offer_to, &h.offer_after) {
                cards.push(Card {
                    kind: Kind::Offer,
                    subject: h.node.clone(),
                    machine: None,
                    account: None,
                    why: format!("{would}offer to {to} as its next, after {after}"),
                });
            }
            if b.hold {
                taken.insert(h.node.clone());
            }
        }
    }
    let left = ready
        .into_iter()
        .filter(|r| !taken.contains(&r.id))
        .collect();
    (left, cards)
}

/// The held items that wait on a ready item `report` does not start: its
/// program does not grant `start`, the level is off, or nothing has room.
/// Nobody uses what they wait for, so hunger releases them and runs its
/// pass again (51.8).
pub fn unstarted(
    blocks: &[&Block],
    ready: &[Ready],
    released: &BTreeSet<String>,
    report: &Report,
) -> BTreeSet<String> {
    let starts = |r: &Ready| {
        let card = |c: &Card| c.kind == Kind::Start && c.subject == r.id;
        r.granted && report.cards.iter().any(card)
    };
    let idle: BTreeSet<&str> = ready
        .iter()
        .filter(|r| !starts(r))
        .map(|r| r.id.as_str())
        .collect();
    blocks
        .iter()
        .flat_map(|b| &b.held)
        .filter(|h| ready.iter().any(|r| r.id == h.node))
        .filter(|h| !released.contains(&h.node))
        .filter(|h| h.waits_on.iter().any(|w| idle.contains(w.as_str())))
        .map(|h| h.node.clone())
        .collect()
}

#[cfg(test)]
mod tests;
