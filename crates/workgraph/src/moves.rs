//! Decoupling without harm (design 51.7): for each coupled edge the first
//! move that fits what is shared and passes the no-harm rule, with the
//! evidence for each condition, and the forecast with the move and without
//! it. Advice only: nothing here carries a move out.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use super::WorkGraph;
use super::coupling::{PairEdge, Prediction, QueueEdge, SubKind, Substrate};
use super::reconcile::{NodeStatus, Status};

mod sim;

pub use sim::{Length, SAMPLES};
use sim::{Sim, Variant};

/// Proposals worked out in one pass, the most critical first. Each runs
/// the forecast once per move tried.
pub const PROPOSALS: usize = 20;
/// An edge whose expected wait rounds to zero hours gets no proposal.
const WORTH_HOURS: f64 = 0.05;
/// Less than this is rounding in the sums, hours.
const ROUNDING_H: f64 = 1e-6;
/// Names written out in a line; the rest are counted.
const NAMED: usize = 5;

/// A move of the table in 51.7, in the order they are tried.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Move {
    /// One owner holds the lock and runs the waiting changes together.
    OneOwner,
    /// Merge through a queue; pin a commit where the tip is built from.
    QueueAndPin,
    /// Split the shared files between the nodes.
    Split,
    /// The second change builds on the first.
    Stack,
    /// The schema change merges first.
    SchemaFirst,
    /// Finished items are signed at set points.
    SignInBatches,
    /// One record covers a batch.
    OneRecord,
    /// The check runs at the point it protects.
    MoveTheCheck,
    /// The critical path is reviewed first.
    CriticalFirst,
    /// One owner, one node after the other.
    Serialize,
}

impl Move {
    /// The moves for a kind of substrate, without the fallback.
    fn of(k: SubKind) -> &'static [Move] {
        match k {
            SubKind::Lock => &[Move::OneOwner],
            SubKind::Branch => &[Move::QueueAndPin, Move::MoveTheCheck],
            SubKind::Path => &[Move::Split, Move::Stack],
            SubKind::Component => &[Move::Stack],
            SubKind::Schema => &[Move::SchemaFirst],
            SubKind::Signer => &[Move::SignInBatches],
            SubKind::Record => &[Move::OneRecord, Move::MoveTheCheck],
            SubKind::Reviewers => &[Move::CriticalFirst],
            SubKind::None => &[],
        }
    }

    /// The word shown for it.
    pub fn word(self) -> &'static str {
        match self {
            Move::OneOwner => "one owner",
            Move::QueueAndPin => "queue and pin",
            Move::Split => "split by path",
            Move::Stack => "stack",
            Move::SchemaFirst => "schema first",
            Move::SignInBatches => "sign in batches",
            Move::OneRecord => "one record per batch",
            Move::MoveTheCheck => "move the check",
            Move::CriticalFirst => "critical path first",
            Move::Serialize => "serialize",
        }
    }

    fn undo(self) -> &'static str {
        match self {
            Move::OneOwner => "give each node its own turn on the lock again",
            Move::QueueAndPin => "build from the tip again",
            Move::Split => "put the files back in one change",
            Move::Stack => "rebase the second change onto the base branch",
            Move::SchemaFirst => "revert the schema change; readers of the old form still work",
            Move::SignInBatches => "sign each item when it finishes again",
            Move::OneRecord => "ask for one record per change again",
            Move::MoveTheCheck => "run the check where it runs now",
            Move::CriticalFirst => "review in the order of asking again",
            Move::Serialize => "start the waiting nodes",
        }
    }
}

/// Whether a condition of the no-harm rule holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Holds {
    /// It does.
    Yes,
    /// It does not, so the move is not proposed.
    No,
    /// Code cannot tell: a question to a person.
    Ask,
}

/// One condition of the no-harm rule, with its evidence or question.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Condition {
    /// What must hold.
    pub what: &'static str,
    /// Whether it does.
    pub holds: Holds,
    /// The evidence, or the question.
    pub evidence: String,
}

/// A program's finish, hours from now, without the move and with it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Delivery {
    /// The program.
    pub program: String,
    /// P50 and P90 as it stands.
    pub now_h: (f64, f64),
    /// P50 and P90 with the move.
    pub with_h: (f64, f64),
    /// How much the move changes P50, hours: the 95% interval from the
    /// draws, which both runs share.
    pub p50_change_h: (f64, f64),
    /// The same for P90.
    pub p90_change_h: (f64, f64),
}

impl Delivery {
    /// Later at P50 or P90, by more than chance in the draws explains.
    fn later(&self) -> bool {
        self.p50_change_h.0 > ROUNDING_H || self.p90_change_h.0 > ROUNDING_H
    }
}

/// A move that was not proposed, and why.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RuledOut {
    /// The move.
    #[serde(rename = "move")]
    pub mv: Move,
    /// The condition that failed, or why it does not fit.
    pub why: String,
}

/// The move proposed for one queue substrate or one pair of nodes.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Proposal {
    /// The substrate, or the two nodes.
    pub on: String,
    /// The nodes it concerns, in the order the move gives them.
    pub nodes: Vec<String>,
    /// One of them is on its program's critical path.
    pub critical: bool,
    /// Expected wait on these edges, hours.
    pub wait_h: f64,
    /// The move.
    #[serde(rename = "move")]
    pub mv: Move,
    /// The move in words, with the nodes named.
    pub text: String,
    /// How to undo it.
    pub undo: &'static str,
    /// Each condition of the no-harm rule.
    pub conditions: Vec<Condition>,
    /// Every program with a node here.
    pub delivery: Vec<Delivery>,
    /// The moves tried before it.
    pub ruled_out: Vec<RuledOut>,
    /// What a person is asked.
    pub ask: Vec<String>,
}

/// What the proposals are made from.
#[derive(Debug, Clone, Copy)]
pub struct Input<'a> {
    /// The graph.
    pub graph: &'a WorkGraph,
    /// Its status.
    pub status: &'a Status,
    /// The prediction for it.
    pub prediction: &'a Prediction,
    /// The work left in each node not done, without waits.
    pub lengths: &'a BTreeMap<String, Length>,
    /// Each node's program.
    pub programs: &'a BTreeMap<String, String>,
    /// Each program's goal, when it names one.
    pub goals: &'a BTreeMap<String, String>,
    /// Schemas each node's own files change.
    pub changes: &'a BTreeMap<String, Vec<Substrate>>,
}

/// The proposals, and how many more edges were not worked out.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Proposals {
    /// The critical path first, then by expected wait.
    pub moves: Vec<Proposal>,
    /// Coupled edges past [`PROPOSALS`].
    pub not_tried: usize,
}

/// One coupled thing: a queue substrate with its users, or a pair.
#[derive(Debug)]
struct Knot<'a> {
    on: String,
    nodes: Vec<&'a str>,
    kinds: Vec<SubKind>,
    queue: Option<&'a Substrate>,
    pair: Option<&'a PairEdge>,
    wait_h: f64,
    /// Median length of one block, hours.
    median_h: f64,
    critical: bool,
}

/// One proposal per coupled thing (51.7). An error when the nodes have no
/// order to run in.
pub fn propose(input: &Input<'_>) -> Result<Proposals, String> {
    let at: BTreeMap<&str, &NodeStatus> = input
        .status
        .nodes
        .iter()
        .map(|n| (n.id.as_str(), n))
        .collect();
    let mut knots = queue_knots(input.prediction, &at);
    knots.extend(pair_knots(input.prediction, &at));
    knots.sort_by(|a, b| {
        b.critical
            .cmp(&a.critical)
            .then(b.wait_h.total_cmp(&a.wait_h))
            .then(a.on.cmp(&b.on))
    });
    if knots.is_empty() {
        return Ok(Proposals::default());
    }
    let t = Table {
        input,
        at,
        sim: Sim::new(input)?,
    };
    Ok(Proposals {
        not_tried: knots.len().saturating_sub(PROPOSALS),
        moves: knots
            .iter()
            .take(PROPOSALS)
            .map(|k| t.proposal(k))
            .collect::<Result<_, _>>()?,
    })
}

fn is_critical(at: &BTreeMap<&str, &NodeStatus>, id: &str) -> bool {
    at.get(id).is_some_and(|n| n.critical)
}

fn median(w: &super::coupling::Wait) -> f64 {
    (w.p10_h * w.p90_h).sqrt()
}

fn queue_knots<'a>(p: &'a Prediction, at: &BTreeMap<&str, &NodeStatus>) -> Vec<Knot<'a>> {
    let mut by: BTreeMap<&Substrate, Vec<&QueueEdge>> = BTreeMap::new();
    let shared = |q: &&QueueEdge| {
        if q.capacity.is_some() {
            q.is_full()
        } else {
            !q.others.is_empty()
        }
    };
    for q in p.queues.iter().filter(shared) {
        by.entry(&q.substrate).or_default().push(q);
    }
    by.into_iter()
        .map(|(s, edges)| Knot {
            on: s.to_string(),
            nodes: edges.iter().map(|q| q.node.as_str()).collect(),
            kinds: vec![s.kind],
            queue: Some(s),
            pair: None,
            wait_h: edges.iter().map(|q| q.wait.expected_h).sum(),
            median_h: edges.first().map_or(0.0, |q| median(&q.wait)),
            critical: edges.iter().any(|q| is_critical(at, &q.node)),
        })
        .filter(|k| k.wait_h >= WORTH_HOURS)
        .collect()
}

fn pair_knots<'a>(p: &'a Prediction, at: &BTreeMap<&str, &NodeStatus>) -> Vec<Knot<'a>> {
    p.pairs
        .iter()
        .map(|e| Knot {
            on: format!("{} <-> {}", e.a, e.b),
            nodes: vec![&e.a, &e.b],
            kinds: e
                .parts
                .iter()
                .map(|x| x.kind)
                .filter(|k| *k != SubKind::None)
                .collect(),
            queue: None,
            pair: Some(e),
            wait_h: (e.p_ab + e.p_ba) * e.wait.mean_h,
            median_h: median(&e.wait),
            critical: is_critical(at, &e.a) || is_critical(at, &e.b),
        })
        .filter(|k| !k.kinds.is_empty() && k.wait_h >= WORTH_HOURS)
        .collect()
}

/// What each move is judged with.
struct Table<'a> {
    input: &'a Input<'a>,
    at: BTreeMap<&'a str, &'a NodeStatus>,
    sim: Sim<'a>,
}

impl Table<'_> {
    fn proposal(&self, k: &Knot<'_>) -> Result<Proposal, String> {
        let mut ruled_out = Vec::new();
        let mut tried: Vec<Move> = k.kinds.iter().flat_map(|s| Move::of(*s)).copied().collect();
        tried.push(Move::Serialize);
        let mut seen = BTreeSet::new();
        for mv in tried.into_iter().filter(|m| seen.insert(*m)) {
            let order = match self.fits(mv, k) {
                Ok(o) => o,
                Err(why) => {
                    ruled_out.push(RuledOut { mv, why });
                    continue;
                }
            };
            let delivery = self.sim.compare(&self.variant(mv, k, &order), &k.nodes)?;
            let conditions = self.conditions(mv, k, &delivery);
            let failed = conditions.iter().find(|c| c.holds == Holds::No);
            // The fallback is proposed with its forecast, later or not.
            if let Some(c) = failed.filter(|_| mv != Move::Serialize) {
                ruled_out.push(RuledOut {
                    mv,
                    why: format!("{}: {}", c.what, c.evidence),
                });
                continue;
            }
            return Ok(Proposal {
                on: k.on.clone(),
                critical: k.critical,
                wait_h: k.wait_h,
                mv,
                text: text(mv, k, &order),
                nodes: order,
                undo: mv.undo(),
                ask: asks(mv, &conditions),
                conditions,
                delivery,
                ruled_out,
            });
        }
        Err(format!("{}: no move fits, not even to serialize", k.on))
    }

    /// The nodes in the order the move puts them, or why it does not fit.
    fn fits(&self, mv: Move, k: &Knot<'_>) -> Result<Vec<String>, String> {
        match mv {
            Move::Split => {
                let e = k.pair.ok_or("no shared files")?;
                let shared: Vec<&Substrate> = e
                    .parts
                    .iter()
                    .filter(|p| p.kind == SubKind::Path)
                    .flat_map(|p| &p.shared)
                    .collect();
                let files = shared.iter().filter(|s| !s.name.contains('*')).count();
                if files == 1 {
                    return Err("they meet in one file, which does not divide".into());
                }
                Ok(self.ranked(&k.nodes))
            }
            Move::OneOwner => {
                let of = |a: &str, b: &str| self.sim.is_before(a, b);
                let chain = k
                    .nodes
                    .iter()
                    .find_map(|a| k.nodes.iter().find(|b| of(a, b)).map(|b| (a, b)));
                match chain {
                    Some((a, b)) => Err(format!("{b} waits for {a}, so they cannot run together")),
                    None => Ok(self.ranked(&k.nodes)),
                }
            }
            Move::Stack => {
                let opened = |id: &str| {
                    let pr = self.at.get(id).and_then(|n| n.pr.as_ref());
                    pr.map_or(i64::MAX, |p| p.opened_at)
                };
                let mut v = self.ranked(&k.nodes);
                v.sort_by_key(|id| opened(id));
                Ok(self.sim.linear(&v))
            }
            Move::SchemaFirst => {
                let parts = k.pair.map_or(&[][..], |e| &e.parts);
                let shared = |id: &str| {
                    let own = self.input.changes.get(id);
                    let met = |s: &Substrate| parts.iter().any(|p| p.shared.contains(s));
                    own.is_some_and(|c| c.iter().any(|s| s.kind == SubKind::Schema && met(s)))
                };
                let mut v = self.ranked(&k.nodes);
                v.sort_by_key(|id| !shared(id));
                Ok(self.sim.linear(&v))
            }
            _ => Ok(self.ranked(&k.nodes)),
        }
    }

    /// The critical path first, then the shortest, never against a
    /// dependency.
    fn ranked(&self, ids: &[&str]) -> Vec<String> {
        let key = |id: &str| {
            let n = self.at.get(id);
            let p = n.map_or(0.0, |n| {
                n.p_critical.unwrap_or(f64::from(u8::from(n.critical)))
            });
            let left = self.input.lengths.get(id).map_or(0.0, |l| l.p50);
            (p, left)
        };
        let mut v: Vec<String> = ids.iter().map(ToString::to_string).collect();
        v.sort_by(|a, b| {
            let ((pa, la), (pb, lb)) = (key(a), key(b));
            pb.total_cmp(&pa).then(la.total_cmp(&lb)).then(a.cmp(b))
        });
        self.sim.linear(&v)
    }

    fn variant(&self, mv: Move, k: &Knot<'_>, order: &[String]) -> Variant {
        let ends = match (k.queue, k.pair) {
            (Some(s), _) => self.sim.waits_on(s),
            (_, Some(e)) => self.sim.waits_between(&e.a, &e.b),
            _ => BTreeSet::new(),
        };
        let mut v = Variant {
            ends,
            ..Variant::default()
        };
        match mv {
            Move::OneOwner => v.together = order.to_vec(),
            Move::Stack | Move::SchemaFirst => v.merge_in_order = order.to_vec(),
            Move::Serialize => v.one_by_one = order.to_vec(),
            Move::SignInBatches | Move::OneRecord => {
                v.batch = Some((order.to_vec(), k.median_h * 3600.0));
            }
            Move::CriticalFirst => {
                v.reorder = std::mem::take(&mut v.ends);
            }
            Move::QueueAndPin | Move::Split | Move::MoveTheCheck => {}
        }
        v
    }

    fn conditions(&self, mv: Move, k: &Knot<'_>, d: &[Delivery]) -> Vec<Condition> {
        let yes = |what, evidence: &str| Condition {
            what,
            holds: Holds::Yes,
            evidence: evidence.into(),
        };
        let tests = match mv {
            Move::MoveTheCheck => "the check moves; no test changes",
            _ => "the move changes no test",
        };
        vec![
            Self::harmless(mv, k),
            self.checks(mv, k),
            self.reviews(mv, k),
            yes("no test removed, skipped or weakened", tests),
            delivery(d),
            yes("it can be undone", mv.undo()),
        ]
    }

    /// The last column of the moves table.
    fn harmless(mv: Move, k: &Knot<'_>) -> Condition {
        let (holds, evidence) = match mv {
            Move::OneOwner => (
                Holds::Ask,
                "does the combined run include every node's checks, and can each change be reverted alone?".into(),
            ),
            Move::QueueAndPin => (
                Holds::Ask,
                format!("does every change to {} merge through a queue that tests the merged result?", k.on),
            ),
            Move::Split => (
                Holds::Ask,
                "does each part build and pass every check alone?".into(),
            ),
            Move::Stack => (
                Holds::Ask,
                "will the second be reviewed on its own difference, and checked again after the first merges?".into(),
            ),
            Move::SchemaFirst => (
                Holds::Ask,
                "does the schema change merge with its own tests, and do readers of the old form still work?".into(),
            ),
            Move::SignInBatches => (
                Holds::Yes,
                "each item is checked as before and the same signer signs it".into(),
            ),
            Move::OneRecord => (
                Holds::Ask,
                "will the authority judge every head the record names?".into(),
            ),
            Move::MoveTheCheck => (
                Holds::Ask,
                format!("can the check behind {} run at the point it protects, with the same inputs and the same refusals, and can nothing it guards against happen before it runs?", k.on),
            ),
            Move::CriticalFirst => (
                Holds::Yes,
                "only the order of reviews changes".into(),
            ),
            Move::Serialize => (
                Holds::Yes,
                "every check and review stays; only the order of work changes".into(),
            ),
        };
        Condition {
            what: "the move's own condition",
            holds,
            evidence,
        }
    }

    /// Whether each change is still judged by someone who did not make it.
    fn reviews(&self, mv: Move, k: &Knot<'_>) -> Condition {
        let owners: BTreeSet<&str> = k
            .nodes
            .iter()
            .map(|id| self.at.get(id).map_or("", |n| n.owner.as_str()))
            .collect();
        let one_already = owners.len() == 1 && !owners.contains("");
        let (holds, evidence) = match mv {
            Move::OneOwner | Move::Serialize if !one_already => (
                Holds::Ask,
                "one owner then makes every change: who else reviews each of them?",
            ),
            Move::OneOwner | Move::Serialize => {
                (Holds::Yes, "they have one owner already; no review changes")
            }
            Move::Split => (Holds::Yes, "each part is reviewed under the same rule"),
            Move::CriticalFirst => (
                Holds::Yes,
                "the same reviewers review every change, in another order",
            ),
            _ => (
                Holds::Yes,
                "each change keeps its own pull request and verdict",
            ),
        };
        Condition {
            what: "as many independent reviews",
            holds,
            evidence: evidence.into(),
        }
    }

    /// Required checks of the nodes' targets. Most moves do not touch
    /// them, so what must be known is which they are. A queue and a stack
    /// change what starts them, and that is not read.
    fn checks(&self, mv: Move, k: &Knot<'_>) -> Condition {
        let what = "every required check still runs";
        let prs = k
            .nodes
            .iter()
            .filter_map(|id| self.at.get(id).and_then(|n| n.pr.as_ref()));
        let (mut names, mut unread, mut any) = (BTreeSet::new(), Vec::new(), false);
        for p in prs {
            any = true;
            match &p.required {
                Some(r) => names.extend(r.iter().map(String::as_str)),
                None => unread.push(p.pr.as_str()),
            }
        }
        let list = || {
            if names.is_empty() {
                "none is required".to_owned()
            } else {
                names.iter().copied().collect::<Vec<_>>().join(", ")
            }
        };
        let now = || match (any, unread.is_empty()) {
            (false, _) => "no pull request yet".to_owned(),
            (true, true) => format!("required now: {}", list()),
            (true, false) => format!("not read for {}", named(&unread, ", ")),
        };
        let (holds, evidence) = if mv == Move::QueueAndPin {
            (
                Holds::Ask,
                format!(
                    "does the queue run every required check on the merged result? ({})",
                    now()
                ),
            )
        } else if mv == Move::Stack {
            (
                Holds::Ask,
                format!(
                    "do all the base branch's checks run on the second once it targets that branch? Some start only for a pull request opened against it ({})",
                    now()
                ),
            )
        } else if !unread.is_empty() {
            (
                Holds::Ask,
                format!(
                    "the required checks of {} were not read; do they all still run on what merges?",
                    named(&unread, ", ")
                ),
            )
        } else if mv == Move::MoveTheCheck {
            (
                Holds::Ask,
                format!("which check moves? Required now: {}", list()),
            )
        } else if any {
            (Holds::Yes, format!("unchanged by the move: {}", list()))
        } else {
            (
                Holds::Yes,
                "no pull request yet; the target's rules are not changed".into(),
            )
        };
        Condition {
            what,
            holds,
            evidence,
        }
    }
}

fn delivery(d: &[Delivery]) -> Condition {
    let later: Vec<&Delivery> = d.iter().filter(|x| x.later()).collect();
    let show = |v: &[&Delivery]| v.iter().map(|x| hours(x)).collect::<Vec<_>>().join("; ");
    Condition {
        what: "delivery no later",
        holds: if later.is_empty() {
            Holds::Yes
        } else {
            Holds::No
        },
        evidence: if later.is_empty() {
            show(&d.iter().collect::<Vec<_>>())
        } else {
            show(&later)
        },
    }
}

fn hours(d: &Delivery) -> String {
    format!(
        "{} P50 {:.1} h -> {:.1} h (change {:+.2} to {:+.2}), P90 {:.1} h -> {:.1} h (change {:+.2} to {:+.2})",
        d.program,
        d.now_h.0,
        d.with_h.0,
        d.p50_change_h.0,
        d.p50_change_h.1,
        d.now_h.1,
        d.with_h.1,
        d.p90_change_h.0,
        d.p90_change_h.1
    )
}

/// The questions: each condition code could not check, and those only a
/// person may decide.
fn asks(mv: Move, conditions: &[Condition]) -> Vec<String> {
    let mut out: Vec<String> = conditions
        .iter()
        .filter(|c| c.holds == Holds::Ask)
        .map(|c| c.evidence.clone())
        .collect();
    match mv {
        Move::SignInBatches => {
            out.push("would a second signer be right? Only a person decides who signs".into());
        }
        Move::OneRecord => out.push(
            "could the check behind the record run where it protects, such as at publication?"
                .into(),
        ),
        Move::Serialize => out.extend(
            conditions
                .iter()
                .filter(|c| c.holds == Holds::No)
                .map(|c| format!("serialize, or leave it as it stands? {}", c.evidence)),
        ),
        _ => {}
    }
    out
}

/// The first few of these, and how many more.
fn named(all: &[impl AsRef<str>], sep: &str) -> String {
    let mut out: Vec<String> = all
        .iter()
        .take(NAMED)
        .map(|s| s.as_ref().to_owned())
        .collect();
    if all.len() > NAMED {
        out.push(format!("{} more", all.len() - NAMED));
    }
    out.join(sep)
}

/// The move with its first nodes named, in the order it gives them;
/// `nodes` has them all.
fn text(mv: Move, k: &Knot<'_>, order: &[String]) -> String {
    let all = named(order, ", ");
    let (first, rest) = (
        order.first().map_or("", String::as_str),
        named(order.get(1..).unwrap_or_default(), ", "),
    );
    let on = &k.on;
    match mv {
        Move::OneOwner => format!("one owner holds {on} and runs {all} together"),
        Move::QueueAndPin => format!(
            "merge {all} through a queue that tests each result; work built from the tip pins a commit and moves it once per run"
        ),
        Move::Split => format!("split the shared files between {all}"),
        Move::Stack => format!("stack {rest} on {first}"),
        Move::SchemaFirst => format!("merge the schema change of {first} first, then {rest}"),
        Move::SignInBatches => format!("sign what is finished of {all} every {:.1} h", k.median_h),
        Move::OneRecord => format!(
            "one record every {:.1} h for what is finished of {all}, naming each exact head",
            k.median_h
        ),
        Move::MoveTheCheck => format!("move the check behind {on} to the point it protects"),
        Move::CriticalFirst => {
            format!("review in the order {all}; authors take their next node while they wait")
        }
        Move::Serialize => format!("one owner does {} in turn", named(order, ", then ")),
    }
}

/// Every proposal in lines, at most `top`.
pub fn render(p: &Proposals, top: usize) -> String {
    if p.moves.is_empty() {
        return String::new();
    }
    let mut out = String::from("moves, the critical path first, then by expected wait:\n");
    for m in p.moves.iter().take(top) {
        out.push_str(&format!(
            "  {} ({:.1} h{}): {}\n",
            m.on,
            m.wait_h,
            if m.critical { ", critical" } else { "" },
            m.text
        ));
        for q in &m.ask {
            out.push_str(&format!("    ask: {q}\n"));
        }
    }
    let more = p.moves.len().saturating_sub(top);
    if more > 0 {
        out.push_str(&format!("  ({more} more; --json for all)\n"));
    }
    if p.not_tried > 0 {
        out.push_str(&format!(
            "  ({} edges with less to gain were not worked out)\n",
            p.not_tried
        ));
    }
    out
}

/// The proposals that concern one node, with every condition.
pub fn render_node(p: &Proposals, id: &str) -> String {
    let mut out = String::new();
    for m in p.moves.iter().filter(|m| m.nodes.iter().any(|n| n == id)) {
        out.push_str(&format!("  move for {}: {}\n", m.on, m.text));
        for c in &m.conditions {
            let state = match c.holds {
                Holds::Yes => "yes",
                Holds::No => "NO",
                Holds::Ask => "ask",
            };
            out.push_str(&format!("    {state}  {}: {}\n", c.what, c.evidence));
        }
        for r in &m.ruled_out {
            out.push_str(&format!("    not {}: {}\n", r.mv.word(), r.why));
        }
    }
    out
}

#[cfg(test)]
mod tests;
