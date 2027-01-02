//! One reconciler pass (design 43.3 to 43.8), as a pure function: the graph,
//! the last state, predicate answers, observed artifacts, live workers and
//! the clock in; the new state, actions, audit lines and status out.

use std::collections::{BTreeMap, BTreeSet};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::actual::{Finding, Fix, Order, PrFacts, StageClaim, Take};
use super::dist::Fit;
use super::forecast::{Range, SEED, Span, forecast, forecast_spans};
use super::plan::{Plan, plan_with};
use super::resources::nodes::NodeUse;
use super::surprise::{self, Calibration, Class, Drift, Surprise};
use super::{ArtifactKind, Grant, Node, Owner, Predicate, WorkGraph};
use foremain_core::time::utc_seconds;

/// `schema_version` of the state and of the status.
pub const STATE_SCHEMA_VERSION: u32 = 1;

/// A predicate's answer this pass.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Check {
    /// Done, not done, or not known this pass.
    pub verdict: Verdict,
    /// What was read: `acme/app#12 merged 2026-12-05T21:00:00Z`.
    pub evidence: String,
    /// When it became done, when the source says.
    pub at: Option<i64>,
    /// A pull request that is green and approved and not merged: ready to
    /// queue.
    pub mergeable: bool,
    /// Relay jobs for the node waiting in the queue.
    pub queued: Vec<String>,
}

/// A predicate's verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Verdict {
    /// It holds.
    Done,
    /// It does not hold.
    NotDone,
    /// Not checked or not readable this pass.
    #[default]
    Unknown,
}

/// Something a node's work produced (design 43.5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Artifact {
    /// When (Unix seconds).
    pub at: i64,
    /// What kind.
    pub kind: ArtifactKind,
    /// Who made it, when known: a session name or a forge login.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub by: String,
    /// One line.
    pub what: String,
    /// Pull requests (`owner/repo#n`) it names.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refs: Vec<String>,
}

/// A worker the claim rule may pick: one live session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Worker {
    /// Names it answers to: its name, tab name and session id.
    pub names: Vec<String>,
    /// Its state.
    pub state: WorkerState,
}

/// A session's state, from the session view's groups (27).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum WorkerState {
    /// Nothing pending.
    Idle,
    /// Waiting on something alive.
    Waiting,
    /// The model is working.
    Working,
    /// Waiting on a person.
    NeedsYou,
    /// Stalled or stopped: not live for the claim rule.
    Down,
}

impl WorkerState {
    /// The word in status lines.
    pub fn word(self) -> &'static str {
        match self {
            WorkerState::Idle => "idle",
            WorkerState::Waiting => "waiting",
            WorkerState::Working => "working",
            WorkerState::NeedsYou => "needs you",
            WorkerState::Down => "down",
        }
    }
}

/// Inputs of one pass besides the graph and the state.
#[derive(Debug, Clone, Default)]
pub struct Inputs {
    /// Now (Unix seconds).
    pub now: i64,
    /// Predicate answers by node. A node missing is not known this pass.
    pub checks: BTreeMap<String, Check>,
    /// Artifacts by node, any age; the pass keeps the ones it has not seen.
    pub artifacts: BTreeMap<String, Vec<Artifact>>,
    /// Live sessions.
    pub workers: Vec<Worker>,
    /// Manual approvals recorded: node to (who, when).
    pub approvals: BTreeMap<String, (String, i64)>,
    /// Duration samples (seconds) by kind, from the kind's history sources.
    /// The graph's own finished nodes are added by the pass.
    pub history: BTreeMap<String, Vec<f64>>,
    /// Probes evaluated this pass, by node: when the probe last passed, or
    /// `None` when it has not. A node missing was not evaluated.
    pub probes: BTreeMap<String, Option<i64>>,
    /// The pull request each node's predicate names, as read this pass
    /// (docs/drift.md). A node missing was not read.
    pub prs: BTreeMap<String, PrFacts>,
    /// The latest order per node, from `claims.jsonl`.
    pub orders: BTreeMap<String, Order>,
    /// The latest stage claim per node, from `claims.jsonl`.
    pub claims: BTreeMap<String, StageClaim>,
    /// The latest take per node, from `claims.jsonl`.
    pub takes: BTreeMap<String, Take>,
    /// The latest fix per class word, from `claims.jsonl`.
    pub fixes: BTreeMap<String, Fix>,
    /// For a node whose latest claim is `released` or `deployed`: its
    /// `release` or `deploy` predicate as read this pass. A node missing
    /// has no such predicate or was not read.
    pub stage_checks: BTreeMap<String, Check>,
}

/// How a node stands.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// A dependency is not done.
    #[default]
    Waiting,
    /// Ready, and producing what was expected.
    OnTrack,
    /// Ready, and producing something the graph did not expect.
    Diverged,
    /// Ready, and nothing produced past `next_artifact_by`.
    Silent,
    /// The predicate holds.
    Done,
}

impl Outcome {
    /// The word in status lines.
    pub fn word(self) -> &'static str {
        match self {
            Outcome::Waiting => "waiting",
            Outcome::OnTrack => "on track",
            Outcome::Diverged => "diverged",
            Outcome::Silent => "silent",
            Outcome::Done => "done",
        }
    }
}

/// The reconciler's memory of one node.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct NodeRun {
    /// Last outcome.
    #[serde(default)]
    pub outcome: Outcome,
    /// When the predicate was first seen to hold.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done_at: Option<i64>,
    /// What showed it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub evidence: String,
    /// When every dependency was done (or the graph was first seen).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ready_since: Option<i64>,
    /// The newest artifact seen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<Artifact>,
    /// The kind now expected, after a divergence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected: Option<ArtifactKind>,
    /// The owner after a reassignment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    /// Ladder rung: 0 none, 1 woken, 2 reassigned (or skipped), 3 raised.
    #[serde(default)]
    pub rung: u8,
    /// When the rung was reached.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rung_at: Option<i64>,
    /// When the node's probe last passed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe_passed: Option<i64>,
    /// When the owner was asked to run the probe before the stage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe_asked: Option<i64>,
    /// When the node overran: its survival fell below `staleness.wake`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overrun_at: Option<i64>,
    /// The owner was asked to run the probe again after the overrun.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub overrun_asked: bool,
    /// The last remedy order given, `<classes>@<red head sha>`: one order
    /// per red head.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remedy: Option<String>,
    /// When the unacknowledged order last acted on was delivered: it was
    /// re-delivered, or, a re-delivery itself, raised.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ack_remedy: Option<i64>,
}

/// A node added because an artifact named a pull request no node names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Discovered {
    /// `<from>~<owner/repo#n>`.
    pub id: String,
    /// The pull request.
    pub pr: String,
    /// The node whose artifact named it.
    pub from: String,
    /// Its owner, as the source node's.
    pub owner: String,
    /// When it was found.
    pub at: i64,
}

/// The reconciler's state for one program (`state.json`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct State {
    /// Always [`STATE_SCHEMA_VERSION`].
    #[serde(default)]
    pub schema_version: u32,
    /// When the graph was first reconciled.
    #[serde(default)]
    pub started: i64,
    /// Per node.
    #[serde(default)]
    pub nodes: BTreeMap<String, NodeRun>,
    /// Discovered nodes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub discovered: Vec<Discovered>,
    /// When a worker was last handed a node, by worker name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub assigned: BTreeMap<String, i64>,
    /// When the lead session was first seen down, while it stays down.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lead_down_since: Option<i64>,
    /// A card was raised for this time the lead is down.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub lead_raised: bool,
    /// The class of each difference listed last pass, by id.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub listed: BTreeMap<String, Class>,
    /// Differences opened in the last [`ROOT_CAUSE_WINDOW`] seconds.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub opened: Vec<Opened>,
    /// Root-cause items, one per class.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub rootcause: BTreeMap<Class, RootCause>,
}

/// A difference that opened: an id listed under a class it was not listed
/// under the pass before.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Opened {
    /// The class.
    pub class: Class,
    /// The node, `lead:<name>` or `untracked:<id>`.
    pub id: String,
    /// When (Unix seconds).
    pub at: i64,
}

/// A root-cause item (docs/drift.md): a class that keeps opening
/// differences, for a durable fix to the mechanism.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RootCause {
    /// The class.
    pub class: Class,
    /// The ids whose differences filed it, oldest first.
    pub nodes: Vec<String>,
    /// When it was filed or last reopened (Unix seconds).
    pub opened_at: i64,
    /// It was raised to `escalate_to`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub raised: bool,
    /// The fix it was closed with; absent while open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fix: Option<Fix>,
}

impl RootCause {
    /// Its id in actions and the audit log: `rootcause:<class>`.
    pub fn id(&self) -> String {
        format!("rootcause:{}", self.class.word())
    }
}

/// The window root-cause items count openings over: 7 days.
pub const ROOT_CAUSE_WINDOW: i64 = 7 * 86_400;
/// Openings in the window that file a root-cause item.
pub const ROOT_CAUSE_OPENINGS: usize = 3;

/// What the reconciler does, or suggests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Action {
    /// Message the owner with the next step.
    Wake {
        /// Node.
        node: String,
        /// `session:<name>` or `person:<handle>`.
        to: String,
        /// The message.
        text: String,
    },
    /// Hand the node to another worker.
    Reassign {
        /// Node.
        node: String,
        /// Previous owner.
        from: String,
        /// New owner, `session:<name>`.
        to: String,
        /// The message to the new owner.
        text: String,
    },
    /// Raise an ask to a person.
    Raise {
        /// Node.
        node: String,
        /// Ask route.
        route: String,
        /// The question.
        title: String,
        /// Why it needs a person.
        why: String,
        /// Offered answers.
        options: Vec<String>,
    },
    /// Give the owner an order, by the wake path, and record it in
    /// `claims.jsonl` so its acknowledgement is measured.
    Order {
        /// Node.
        node: String,
        /// The owner: `session:<name>`, `lane:<name>` or `person:<handle>`.
        to: String,
        /// The order.
        text: String,
        /// The classes and red head it answers.
        remedy: String,
    },
    /// Shown, never executed.
    Suggest {
        /// Node.
        node: String,
        /// What to do.
        text: String,
    },
}

impl Action {
    /// The node it is about.
    pub fn node(&self) -> &str {
        match self {
            Action::Wake { node, .. }
            | Action::Reassign { node, .. }
            | Action::Raise { node, .. }
            | Action::Order { node, .. }
            | Action::Suggest { node, .. } => node,
        }
    }
}

/// One audit line (`audit.jsonl`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AuditLine {
    /// RFC 3339.
    pub at: String,
    /// Program.
    pub program: String,
    /// Node.
    pub node: String,
    /// `outcome`, `done`, `wake`, `reassign`, `raise`, `suggest`, `discover`, `rung`.
    pub what: String,
    /// The change or the action, in words.
    pub detail: String,
    /// Who decided: filled by the caller (`foremain dag@<machine> <file> <hash>`).
    #[serde(default)]
    pub by: String,
}

/// One node in the status.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct NodeStatus {
    /// Node id.
    pub id: String,
    /// Title.
    pub title: String,
    /// Outcome.
    pub outcome: Outcome,
    /// Owner now.
    pub owner: String,
    /// The owner session's state, when the owner is a session that is live.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_state: Option<String>,
    /// Seconds since the outcome's reference time: done time, ready time or
    /// last artifact.
    pub age: i64,
    /// The newest artifact, in words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<String>,
    /// When the next artifact is due (ready nodes).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_artifact_by: Option<i64>,
    /// Earliest finish.
    pub finish: i64,
    /// Slack, seconds.
    pub slack: i64,
    /// On the critical path.
    pub critical: bool,
    /// Ladder rung.
    pub rung: u8,
    /// Predicate not read this pass.
    #[serde(default)]
    pub unchecked: bool,
    /// What showed it done, or what was read.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub evidence: String,
    /// The node's kind of work.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// The probability that healthy work of its kind is still not done
    /// after this much silence (ready nodes with a kind).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub p_silent: Option<f64>,
    /// Forecast finish (Unix seconds).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forecast: Option<Range>,
    /// Share of forecast passes in which it was on the critical path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub p_critical: Option<f64>,
    /// The probe: `none`, `needed` or `passed <time>` (nodes with a kind).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe: Option<String>,
    /// How unlikely its state is under the forecast (docs/drift.md).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surprise: Option<Surprise>,
    /// Its pull request as read this pass.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr: Option<PrFacts>,
    /// The latest order given for it, and whether it was acknowledged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<OrderStatus>,
    /// The latest stage claim made for it, and whether the artifacts bear
    /// it out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claim: Option<ClaimStatus>,
    /// Who took it over, and when: the automatic remedies are stopped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub taken: Option<Take>,
    /// What it was planned to take from its machine and what it was
    /// measured to take (design 53.3).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub uses: Vec<NodeUse>,
}

/// One kind of work in the status.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct KindStatus {
    /// Duration samples behind the fit.
    pub n: usize,
    /// Predictive 10th percentile, seconds.
    pub p10: i64,
    /// Predictive median, seconds.
    pub p50: i64,
    /// Predictive 90th percentile, seconds.
    pub p90: i64,
    /// How well the kind's forecasts held on its own samples.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calibration: Option<Calibration>,
}

/// `work-graph-status.v1`: one pass's status of a program.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Status {
    /// Always [`STATE_SCHEMA_VERSION`].
    pub schema_version: u32,
    /// Program.
    pub program: String,
    /// Title.
    pub title: String,
    /// When (Unix seconds).
    pub at: i64,
    /// The program's earliest finish.
    pub finish: i64,
    /// Critical path, dependencies first.
    pub critical: Vec<String>,
    /// Every node in topological order.
    pub nodes: Vec<NodeStatus>,
    /// Discovered nodes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub discovered: Vec<Discovered>,
    /// Suggestions, most critical first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub suggestions: Vec<String>,
    /// Forecast finish of the goal, or of the latest sink (Unix seconds).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forecast: Option<Range>,
    /// Each kind of work's fitted durations.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub kinds: BTreeMap<String, KindStatus>,
    /// Mean surprise above what calibrated forecasts give (docs/drift.md).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drift: Option<Drift>,
    /// The graph's lead session, when it names one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lead: Option<LeadStatus>,
    /// Orders and claims in `claims.jsonl` that name a node id the graph
    /// does not have.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub untracked: Vec<UntrackedStatus>,
    /// Root-cause items, open and closed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rootcause: Vec<RootCause>,
    /// Coordination (design 51.8): written by the keeper's coupling step
    /// after the pass.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coupling: Option<crate::hold::Block>,
}

/// The lead session as the session view shows it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct LeadStatus {
    /// `session:<name>`, from the graph.
    pub session: String,
    /// Its state in this host's session view; `None` when it is not in the
    /// view (it may run on another host) and is not counted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    /// When it was first seen down, while it stays down.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub down_since: Option<i64>,
    /// A card was raised for this time it is down.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub raised: bool,
    /// `lead_down` at the raise threshold, when it is down.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surprise: Option<Surprise>,
}

impl LeadStatus {
    /// Its id in the differences: `lead:<name>`, which no node id can be.
    pub fn id(&self) -> String {
        format!(
            "lead:{}",
            self.session
                .strip_prefix("session:")
                .unwrap_or(&self.session)
        )
    }
}

/// An order or claim naming a node id the graph does not have.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct UntrackedStatus {
    /// The node id it names.
    pub node: String,
    /// `order` or `claim`: the latest line for the id.
    pub what: String,
    /// Who gave or made it.
    pub by: String,
    /// When (Unix seconds).
    pub at: i64,
    /// `untracked_order` at the wake threshold.
    pub surprise: Surprise,
}

impl UntrackedStatus {
    /// Its id in the differences: `untracked:<node>`, which no node id can
    /// be.
    pub fn id(&self) -> String {
        format!("untracked:{}", self.node)
    }
}

/// The orders and claims whose node id is neither in the graph nor
/// discovered, the latest line per id.
fn untracked(g: &WorkGraph, st: &State, inp: &Inputs, wake: f64) -> Vec<UntrackedStatus> {
    let known = |id: &str| g.node(id).is_some() || st.discovered.iter().any(|d| d.id == id);
    let mut out: BTreeMap<String, UntrackedStatus> = BTreeMap::new();
    let lines = inp
        .orders
        .values()
        .map(|o| (o.node.as_str(), "order", o.by.as_str(), o.at))
        .chain(
            inp.claims
                .values()
                .map(|c| (c.node.as_str(), "claim", c.by.as_str(), c.at)),
        )
        .chain(
            inp.takes
                .values()
                .map(|t| (t.node.as_str(), "take", t.by.as_str(), t.at)),
        );
    for (node, what, by, at) in lines.filter(|l| !known(l.0)) {
        if out.get(node).is_none_or(|u| u.at <= at) {
            out.insert(
                node.to_owned(),
                UntrackedStatus {
                    node: node.to_owned(),
                    what: what.to_owned(),
                    by: by.to_owned(),
                    at,
                    surprise: Surprise::open(Class::UntrackedOrder, wake, false),
                },
            );
        }
    }
    out.into_values().collect()
}

/// The result of one pass.
#[derive(Debug, Clone)]
pub struct Pass {
    /// The new state.
    pub state: State,
    /// Granted actions to execute, then suggestions.
    pub actions: Vec<Action>,
    /// Audit lines (without `by`).
    pub audit: Vec<AuditLine>,
    /// The status.
    pub status: Status,
    /// The plan.
    pub plan: Plan,
}

/// The fitted kinds of one pass and the thresholds they are judged by.
#[derive(Debug, Clone)]
struct Model {
    fits: BTreeMap<String, Fit>,
    /// Each kind's calibration on its own samples.
    calib: BTreeMap<String, Calibration>,
    /// `[wake, reassign, raise]`.
    odds: [f64; 3],
    long_after: i64,
}

#[allow(clippy::cast_precision_loss)]
fn fl(s: i64) -> f64 {
    s as f64
}

#[allow(clippy::cast_possible_truncation)]
fn secs_of(x: f64) -> i64 {
    if x.is_finite() {
        x.round().clamp(-9e15, 9e15) as i64
    } else {
        i64::MAX / 4
    }
}

impl Model {
    /// Each kind's prior, updated by its history and by the graph's own
    /// finished nodes of that kind (ready to done; a node ready since the
    /// graph was first seen is left out, its true start being unknown).
    fn new(g: &WorkGraph, st: &State, history: &BTreeMap<String, Vec<f64>>) -> Model {
        let mut fits = BTreeMap::new();
        let mut calib = BTreeMap::new();
        for (name, k) in &g.kinds {
            let Some(prior) = WorkGraph::prior_fit(k) else {
                continue;
            };
            let mut xs: Vec<f64> = history.get(name).cloned().unwrap_or_default();
            for n in g.nodes.iter().filter(|n| n.kind.as_ref() == Some(name)) {
                if let Some(r) = st.nodes.get(&n.id)
                    && let (Some(done), Some(since)) = (r.done_at, r.ready_since)
                    && since > st.started
                    && done > since
                {
                    xs.push(fl(done - since));
                }
            }
            fits.insert(name.clone(), prior.update(&xs));
            calib.insert(name.clone(), surprise::calibrate(&prior, &xs));
        }
        Model {
            fits,
            calib,
            odds: g.staleness(),
            long_after: g.long_after(),
        }
    }

    fn fit(&self, n: &Node) -> Option<&Fit> {
        n.kind.as_ref().and_then(|k| self.fits.get(k))
    }

    /// Whether a node is of a long run kind (judged on the fit's median).
    fn long(&self, g: &WorkGraph, n: &Node) -> bool {
        n.kind
            .as_ref()
            .and_then(|k| g.kinds.get(k))
            .is_some_and(super::Kind::is_run)
            && self
                .fit(n)
                .is_some_and(|f| f.quantile(0.5) >= fl(self.long_after))
    }
}

/// `survival(elapsed) / survival(elapsed - quiet)`: the probability that
/// healthy work is still not done after this silence, given it was alive at
/// `base`.
fn p_silent(fit: &Fit, since: i64, base: i64, now: i64) -> f64 {
    let den = fit.survival(fl((base - since).max(0)));
    if den <= 0.0 {
        return 0.0;
    }
    (fit.survival(fl((now - since).max(0))) / den).min(1.0)
}

/// When `p_silent` reaches `odds` with no artifact after `base`.
fn p_reaches(fit: &Fit, since: i64, base: i64, odds: f64) -> i64 {
    let s = odds * fit.survival(fl((base - since).max(0)));
    since.saturating_add(secs_of(fit.quantile(1.0 - s)))
}

/// What moves the ladder: section 43's timers, or the staleness
/// probability of a node with a kind.
#[derive(Debug, Clone, Copy)]
enum Clock {
    Timer(super::Timing),
    Odds { p: f64, reassign: f64, raise: f64 },
}

impl Clock {
    fn reassign_due(self, rung_at: i64, now: i64) -> bool {
        match self {
            Clock::Timer(t) => now >= rung_at + t.reassign_after,
            Clock::Odds { p, reassign, .. } => p < reassign,
        }
    }
    fn raise_due(self, rung_at: i64, now: i64) -> bool {
        match self {
            Clock::Timer(t) => now >= rung_at + t.raise_after,
            Clock::Odds { p, raise, .. } => p < raise,
        }
    }
}

/// Run one pass over a validated graph.
#[allow(clippy::too_many_lines)]
pub fn reconcile(g: &WorkGraph, prev: &State, inp: &Inputs) -> Pass {
    let now = inp.now;
    let mut st = prev.clone();
    st.schema_version = STATE_SCHEMA_VERSION;
    if st.started == 0 {
        st.started = now;
    }
    let ids: BTreeSet<&str> = g.nodes.iter().map(|n| n.id.as_str()).collect();
    st.nodes.retain(|k, _| ids.contains(k.as_str()));
    let mut audit = Vec::new();
    let mut actions = Vec::new();
    let mut log = |node: &str, what: &str, detail: String| {
        audit.push(AuditLine {
            at: utc_seconds(now),
            program: g.program.clone(),
            node: node.to_owned(),
            what: what.to_owned(),
            detail,
            by: String::new(),
        });
    };

    // Done: sticky once seen.
    for n in &g.nodes {
        let run = st.nodes.entry(n.id.clone()).or_default();
        if run.done_at.is_some() {
            continue;
        }
        let manual = matches!(n.done, Some(Predicate::Manual { .. }));
        let hit = if manual {
            inp.approvals
                .get(&n.id)
                .map(|(who, at)| (format!("approved by {who}"), *at))
        } else {
            inp.checks
                .get(&n.id)
                .filter(|c| c.verdict == Verdict::Done)
                .map(|c| (c.evidence.clone(), c.at.unwrap_or(now).min(now)))
        };
        if let Some((evidence, at)) = hit {
            run.done_at = Some(at);
            run.evidence.clone_from(&evidence);
            log(&n.id, "done", evidence);
        }
    }

    // Ready since: the latest dependency done time, never before the graph
    // was first seen.
    let done: BTreeMap<String, i64> = st
        .nodes
        .iter()
        .filter_map(|(k, r)| r.done_at.map(|t| (k.clone(), t)))
        .collect();
    for n in &g.nodes {
        let run = st.nodes.get_mut(&n.id).expect("entered above");
        if run.done_at.is_some() {
            continue;
        }
        let deps_done: Option<i64> = n
            .depends_on
            .iter()
            .map(|d| done.get(d).copied())
            .try_fold(st.started, |acc, t| t.map(|t| acc.max(t)));
        match deps_done {
            Some(t) => {
                if run.ready_since.is_none() {
                    run.ready_since = Some(t.min(now));
                }
            }
            None => run.ready_since = None,
        }
    }
    let ready: BTreeMap<String, i64> = st
        .nodes
        .iter()
        .filter(|(_, r)| r.done_at.is_none())
        .filter_map(|(k, r)| r.ready_since.map(|t| (k.clone(), t)))
        .collect();
    let model = Model::new(g, &st, &inp.history);
    let pl = plan_with(
        g,
        &done,
        &ready,
        now,
        &remaining(g, &model, &done, &ready, now),
    );

    // A node a person took over is theirs.
    for (id, t) in &inp.takes {
        if let Some(r) = st.nodes.get_mut(id)
            && r.owner.as_deref() != Some(t.by.as_str())
        {
            r.owner = Some(t.by.clone());
            r.rung = 0;
            r.rung_at = None;
            log(id, "take", format!("{} took it over", t.by));
        }
    }

    // Nodes held by an owner this pass, for the claim rule.
    let mut holding: BTreeSet<String> = BTreeSet::new();
    for n in &g.nodes {
        let r = &st.nodes[&n.id];
        if r.done_at.is_none() && r.ready_since.is_some() {
            holding.insert(owner_of(n, r).name().to_owned());
        }
    }

    let named: BTreeSet<String> = g
        .named_prs()
        .into_iter()
        .chain(st.discovered.iter().map(|d| d.pr.clone()))
        .collect();
    let mut found: Vec<Discovered> = Vec::new();

    // Decide, most critical first so actions come out in priority order.
    let mut order: Vec<&Node> = g.nodes.iter().collect();
    order.sort_by_key(|n| {
        let p = &pl.nodes[&n.id];
        (p.slack(), p.finish, n.id.clone())
    });
    for n in order {
        let t = g.timing(n);
        let run = st.nodes.get_mut(&n.id).expect("entered above");
        let before = run.outcome;
        if run.done_at.is_some() {
            run.outcome = Outcome::Done;
            run.rung = 0;
            run.rung_at = None;
            if before != Outcome::Done {
                log(&n.id, "outcome", format!("{} -> done", before.word()));
            }
            continue;
        }
        let Some(since) = run.ready_since else {
            run.outcome = Outcome::Waiting;
            continue;
        };
        let owner = owner_of(n, run);
        let expected = run.expected.unwrap_or_else(|| WorkGraph::expected_kind(n));
        // No automatic remedy for a node a person took over.
        let taken = inp.takes.contains_key(&n.id);
        if !taken {
            probe_step(g, n, run, &owner, &model, inp, &mut actions, &mut log);
            remedy_step(g, n, run, &owner, inp, &mut actions, &mut log);
        }

        // New artifacts: newer than the newest seen.
        let seen = run.last.as_ref().map_or(i64::MIN, |a| a.at);
        let mut fresh: Vec<&Artifact> = inp.artifacts.get(&n.id).map_or_else(Vec::new, |v| {
            v.iter().filter(|a| a.at > seen && a.at <= now).collect()
        });
        fresh.sort_by_key(|a| a.at);

        if let Some(newest) = fresh.last() {
            let by_owner = |a: &Artifact| a.by.is_empty() || matches_owner(&owner, &a.by, g);
            let met = fresh
                .iter()
                .any(|a| (expected == ArtifactKind::Any || a.kind == expected) && by_owner(a));
            if run.rung > 0 {
                log(
                    &n.id,
                    "rung",
                    format!(
                        "rung {} -> 0: {} {}",
                        run.rung,
                        newest.kind.word(),
                        newest.what
                    ),
                );
            }
            run.rung = 0;
            run.rung_at = None;
            if met {
                run.outcome = Outcome::OnTrack;
            } else {
                run.outcome = Outcome::Diverged;
                run.expected = Some(newest.kind);
                log(
                    &n.id,
                    "diverged",
                    format!(
                        "expected {} by {}, saw {} by {}: {}; now expecting {}",
                        expected.word(),
                        owner_word(&owner),
                        newest.kind.word(),
                        if newest.by.is_empty() {
                            "unknown"
                        } else {
                            &newest.by
                        },
                        newest.what,
                        newest.kind.word()
                    ),
                );
            }
            if g.defaults.discover {
                for a in &fresh {
                    for r in &a.refs {
                        if !named.contains(r) && !found.iter().any(|d| &d.pr == r) {
                            let d = Discovered {
                                id: format!("{}~{r}", n.id),
                                pr: r.clone(),
                                from: n.id.clone(),
                                owner: owner_word(&owner),
                                at: now,
                            };
                            log(&n.id, "discover", format!("{} from {}", d.pr, a.what));
                            found.push(d);
                        }
                    }
                }
            }
            run.last = Some((*newest).clone());
        } else {
            let base = since.max(run.last.as_ref().map_or(i64::MIN, |a| a.at));
            let clock = match model.fit(n) {
                Some(fit) => Clock::Odds {
                    p: p_silent(fit, since, base, now),
                    reassign: model.odds[1],
                    raise: model.odds[2],
                },
                None => Clock::Timer(t),
            };
            let quiet = match clock {
                Clock::Timer(t) => now <= base + t.quiet,
                Clock::Odds { p, .. } => p >= model.odds[0],
            };
            if quiet {
                if !matches!(run.outcome, Outcome::OnTrack | Outcome::Diverged) {
                    run.outcome = Outcome::OnTrack;
                }
            } else if taken {
                run.outcome = Outcome::Silent;
            } else {
                run.outcome = Outcome::Silent;
                ladder(
                    g,
                    n,
                    run,
                    &owner,
                    clock,
                    inp,
                    &holding,
                    &mut st.assigned,
                    now,
                    &mut actions,
                    &mut log,
                );
            }
        }
        // After this pass's artifacts, so one that acknowledges the order
        // is seen.
        if !taken {
            ack_step(g, n, run, inp, &mut actions, &mut log);
        }
        if run.outcome != before {
            log(
                &n.id,
                "outcome",
                format!("{} -> {}", before.word(), run.outcome.word()),
            );
        }
    }
    st.discovered.extend(found);
    lead_step(g, &mut st, inp, &mut actions, &mut log);
    for u in untracked(g, &st, inp, g.staleness()[0]) {
        actions.push(Action::Suggest {
            node: u.id(),
            text: format!(
                "the {} from {} names {}, which {} does not have: add the node with an owner and a done-test, or drop the {}",
                u.what, u.by, u.node, g.program, u.what
            ),
        });
    }

    // Suggestions from the critical path.
    let mut suggestions: Vec<(i64, i64, Action)> = Vec::new();
    for n in &g.nodes {
        let r = &st.nodes[&n.id];
        if r.done_at.is_some() || r.ready_since.is_none() {
            continue;
        }
        let p = &pl.nodes[&n.id];
        if let Some(c) = inp.checks.get(&n.id) {
            if c.mergeable
                && let Some(pr) = n.done.as_ref().and_then(Predicate::pr)
            {
                suggestions.push((
                    p.slack(),
                    p.finish,
                    Action::Suggest {
                        node: n.id.clone(),
                        text: format!("queue {pr} for merge: green and approved"),
                    },
                ));
            }
            for j in &c.queued {
                suggestions.push((
                    p.slack(),
                    p.finish,
                    Action::Suggest {
                        node: n.id.clone(),
                        text: format!("give the next relay slot to {j}"),
                    },
                ));
            }
        }
    }
    suggestions.sort_by(|a, b| (a.0, a.1, a.2.node()).cmp(&(b.0, b.1, b.2.node())));
    actions.extend(suggestions.into_iter().map(|s| s.2));

    let mut status = status(g, &st, &pl, inp, &actions, &model);
    rootcause_step(g, &mut st, &mut status, inp, &mut actions, &mut log);
    Pass {
        state: st,
        actions,
        audit,
        status,
        plan: pl,
    }
}

/// Root-cause items (docs/drift.md): record the differences that opened
/// this pass, file an item for a class that opened
/// [`ROOT_CAUSE_OPENINGS`] in [`ROOT_CAUSE_WINDOW`] (counting only those
/// after its fix when it was closed), raise it once to `escalate_to`, and
/// close it on a fix recorded after it was filed.
fn rootcause_step(
    g: &WorkGraph,
    st: &mut State,
    status: &mut Status,
    inp: &Inputs,
    actions: &mut Vec<Action>,
    log: &mut dyn FnMut(&str, &str, String),
) {
    let now = inp.now;
    let listed: BTreeMap<String, Class> = status.drift.as_ref().map_or_default(|d| {
        surprise::differences(status, d)
            .into_iter()
            .map(|x| (x.id, x.surprise.class))
            .collect()
    });
    for (id, c) in &listed {
        if st.listed.get(id) != Some(c) {
            st.opened.push(Opened {
                class: *c,
                id: id.clone(),
                at: now,
            });
        }
    }
    st.listed = listed;
    st.opened.retain(|o| now - o.at < ROOT_CAUSE_WINDOW);

    for item in st.rootcause.values_mut() {
        if item.fix.is_none()
            && let Some(f) = inp.fixes.get(item.class.word())
            && f.at >= item.opened_at
        {
            log(
                &item.id(),
                "rootcause",
                format!("closed by {}: {}", f.by, f.fix),
            );
            item.fix = Some(f.clone());
        }
    }
    for class in Class::ALL {
        let item = st.rootcause.get(&class);
        if item.is_some_and(|i| i.fix.is_none()) {
            continue;
        }
        let after = item.and_then(|i| i.fix.as_ref()).map_or(i64::MIN, |f| f.at);
        let ids: Vec<String> = st
            .opened
            .iter()
            .filter(|o| o.class == class && o.at > after)
            .map(|o| o.id.clone())
            .collect();
        // A merge over a BLOCK files its item at once (docs/drift.md): one
        // is already a broken gate.
        let need = if class == Class::MergedOverBlock {
            1
        } else {
            ROOT_CAUSE_OPENINGS
        };
        if ids.len() < need {
            continue;
        }
        let reopen = item.is_some();
        let new = RootCause {
            class,
            nodes: ids,
            opened_at: now,
            raised: false,
            fix: None,
        };
        log(
            &new.id(),
            "rootcause",
            format!(
                "{} {}: {} opened {} in 7 days ({})",
                if reopen { "reopened" } else { "filed" },
                class.word(),
                class.word(),
                new.nodes.len(),
                new.nodes.join(", ")
            ),
        );
        st.rootcause.insert(class, new);
    }
    rootcause_raise(g, st, status, actions);
    status.rootcause = st.rootcause.values().cloned().collect();
}

/// Raise each open root-cause item once to `escalate_to`; without the
/// raise grant, suggest it on every pass.
fn rootcause_raise(g: &WorkGraph, st: &mut State, status: &mut Status, actions: &mut Vec<Action>) {
    for item in st.rootcause.values_mut().filter(|i| i.fix.is_none()) {
        let why = format!(
            "{} opened {} differences in 7 days ({}). Fix the mechanism, not the instances; close it with `foremain dag rootcause close <file> {} --fix <ref>`.",
            item.class.word(),
            item.nodes.len(),
            item.nodes.join(", "),
            item.class.word()
        );
        if item.raised {
            continue;
        }
        if g.granted(Grant::Raise) {
            actions.push(Action::Raise {
                node: item.id(),
                route: if g.escalate_to.is_empty() {
                    "self".to_owned()
                } else {
                    g.escalate_to.clone()
                },
                title: format!("{}: root cause of {}", g.program, item.class.word()),
                why,
                options: vec![
                    "*I will fix the mechanism".into(),
                    "Someone else owns it".into(),
                ],
            });
            item.raised = true;
        } else {
            let text = format!("{why} Raising it needs the raise grant.");
            status.suggestions.push(format!("{}: {text}", item.id()));
            actions.push(Action::Suggest {
                node: item.id(),
                text,
            });
        }
    }
}

/// The order `red_twice` and `refresh_unprobed` carry as their remedy
/// (docs/drift.md): given to the owner once per latest red head, by the wake
/// path, and recorded as an order so `order_unacked` measures the
/// acknowledgement. Without the wake grant it is a suggestion.
fn remedy_step(
    g: &WorkGraph,
    n: &Node,
    run: &mut NodeRun,
    owner: &Owner,
    inp: &Inputs,
    actions: &mut Vec<Action>,
    log: &mut dyn FnMut(&str, &str, String),
) {
    let Some(p) = inp.prs.get(&n.id) else {
        return;
    };
    let found: Vec<Finding> = p
        .findings()
        .into_iter()
        .filter(|f| matches!(f, Finding::RedTwice(_) | Finding::RefreshUnprobed(_)))
        .collect();
    let (Some(red), false, false) = (
        p.heads.last(),
        found.is_empty(),
        *owner == Owner::Unassigned,
    ) else {
        return;
    };
    let classes: Vec<&str> = found
        .iter()
        .map(|f| match f {
            Finding::RedTwice(_) => "red_twice",
            _ => "refresh_unprobed",
        })
        .collect();
    let key = format!("{}@{}", classes.join("+"), red.sha);
    if run.remedy.as_deref() == Some(key.as_str()) {
        return;
    }
    let to = owner_word(owner);
    let mut text = format!("[dag {}] Order for {} ({}):", g.program, n.id, p.pr);
    for f in &found {
        match f {
            Finding::RedTwice(t) => text.push_str(&format!(
                " it is {t}. No push until every required check has run locally, together, \
                 on a merge with {}.",
                p.base
            )),
            _ => text.push_str(&format!(
                " it {}. Before the next commit, assemble, render and run the security checks \
                 at the target ref.",
                f.text()
            )),
        }
    }
    text.push_str(&format!(" Acknowledge by naming {} on the bus.", n.id));
    if g.granted(Grant::Wake) {
        run.remedy = Some(key.clone());
        log(&n.id, "order", format!("{key} to {to}"));
        actions.push(Action::Order {
            node: n.id.clone(),
            to,
            text,
            remedy: key,
        });
    } else {
        actions.push(Action::Suggest {
            node: n.id.clone(),
            text: format!("order {to} ({key}): needs the wake grant"),
        });
    }
}

/// The remedy of `order_unacked` (docs/drift.md): an order not
/// acknowledged within `ack_within` is re-delivered once by the wake path
/// and recorded as an order whose `remedy` is `redeliver@<first delivery>`;
/// a re-delivery not acknowledged either is raised once to `escalate_to`.
/// Without the grant, a suggestion.
fn ack_step(
    g: &WorkGraph,
    n: &Node,
    run: &mut NodeRun,
    inp: &Inputs,
    actions: &mut Vec<Action>,
    log: &mut dyn FnMut(&str, &str, String),
) {
    let Some(o) = inp.orders.get(&n.id) else {
        return;
    };
    if !o.delivered() {
        undelivered_step(g, n, run, o, actions, log);
        return;
    }
    if !unacked(g, n, run, Some(o), inp.now)
        || run.ack_remedy == Some(o.at)
        || actions
            .iter()
            .any(|a| matches!(a, Action::Order { node, .. } if *node == n.id))
    {
        return;
    }
    let first = o
        .remedy
        .as_deref()
        .and_then(|r| r.strip_prefix("redeliver@"))
        .and_then(|t| t.parse::<i64>().ok());
    match first {
        None if g.granted(Grant::Wake) => {
            run.ack_remedy = Some(o.at);
            log(&n.id, "order", format!("redeliver to {}", o.to));
            actions.push(Action::Order {
                node: n.id.clone(),
                to: o.to.clone(),
                text: format!(
                    "[dag {}] Not acknowledged since {}, delivered again: {}",
                    g.program,
                    utc_seconds(o.at),
                    o.text
                ),
                remedy: format!("redeliver@{}", o.at),
            });
        }
        None => actions.push(Action::Suggest {
            node: n.id.clone(),
            text: format!("re-deliver the order to {}: needs the wake grant", o.to),
        }),
        Some(first) if g.granted(Grant::Raise) => {
            run.ack_remedy = Some(o.at);
            log(&n.id, "raise", format!("order to {} not acknowledged", o.to));
            actions.push(Action::Raise {
                node: n.id.clone(),
                route: if g.escalate_to.is_empty() {
                    "self".to_owned()
                } else {
                    g.escalate_to.clone()
                },
                title: format!("{}: {} order not acknowledged", g.program, n.id),
                why: format!(
                    "An order for {} went to {} at {} and again at {}; nothing for {} followed either time.",
                    n.id,
                    o.to,
                    utc_seconds(first),
                    utc_seconds(o.at),
                    n.id
                ),
                options: vec![
                    "*I will reach the owner".into(),
                    "Reassign the node".into(),
                    "Drop the order".into(),
                ],
            });
        }
        Some(_) => actions.push(Action::Suggest {
            node: n.id.clone(),
            text: format!(
                "the order to {} is not acknowledged after re-delivery: raising it needs the raise grant",
                o.to
            ),
        }),
    }
}

/// An order whose delivery failed reached nobody, so neither its
/// acknowledgement nor a re-delivery can be waited for: the remedy did not
/// take, and it moves to a card to `escalate_to` (docs/drift.md), raised
/// once per order. Without the raise grant, a suggestion on every pass.
fn undelivered_step(
    g: &WorkGraph,
    n: &Node,
    run: &mut NodeRun,
    o: &Order,
    actions: &mut Vec<Action>,
    log: &mut dyn FnMut(&str, &str, String),
) {
    if run.ack_remedy == Some(o.at) || matches!(run.outcome, Outcome::Done | Outcome::Waiting) {
        return;
    }
    if !g.granted(Grant::Raise) {
        actions.push(Action::Suggest {
            node: n.id.clone(),
            text: format!(
                "the order to {} was not delivered ({}): raising it needs the raise grant",
                o.to, o.delivery
            ),
        });
        return;
    }
    run.ack_remedy = Some(o.at);
    log(&n.id, "raise", format!("order to {} not delivered", o.to));
    actions.push(Action::Raise {
        node: n.id.clone(),
        route: if g.escalate_to.is_empty() {
            "self".to_owned()
        } else {
            g.escalate_to.clone()
        },
        title: format!("{}: {} order not delivered", g.program, n.id),
        why: format!(
            "An order for {} to {} at {} could not be delivered: {}.",
            n.id,
            o.to,
            utc_seconds(o.at),
            o.delivery
        ),
        options: vec![
            "*I will reach the owner".into(),
            "Reassign the node".into(),
            "Drop the order".into(),
        ],
    });
}

/// The lead session: down starts the clock and raises one card to
/// `escalate_to` (granted) or suggests it (not); live again clears both. A
/// lead missing from this host's view changes nothing.
fn lead_step(
    g: &WorkGraph,
    st: &mut State,
    inp: &Inputs,
    actions: &mut Vec<Action>,
    log: &mut dyn FnMut(&str, &str, String),
) {
    let Some(name) = g.lead_session() else {
        st.lead_down_since = None;
        st.lead_raised = false;
        return;
    };
    let id = format!("lead:{name}");
    match worker_named(&inp.workers, name).map(|w| w.state) {
        None => {}
        Some(WorkerState::Down) => {
            let since = *st.lead_down_since.get_or_insert_with(|| {
                log(
                    &id,
                    "lead_down",
                    format!("session {name} is stalled or stopped"),
                );
                inp.now
            });
            let route = if g.escalate_to.is_empty() {
                "self".to_owned()
            } else {
                g.escalate_to.clone()
            };
            let raise = Action::Raise {
                node: id.clone(),
                route: route.clone(),
                title: format!("{}: the lead session {name} is down", g.program),
                why: format!(
                    "The session view shows {name}, the lead of {}, stalled or stopped since {}. \
                     Orders, merges and escalations from the lanes wait on it.",
                    g.program,
                    utc_seconds(since)
                ),
                options: vec![
                    "*I will restart it".into(),
                    "I will take the lead".into(),
                    "Name another lead in the graph".into(),
                ],
            };
            if !g.granted(Grant::Raise) {
                actions.insert(
                    0,
                    Action::Suggest {
                        node: id,
                        text: format!("raise an ask to {route}: needs the raise grant"),
                    },
                );
            } else if !st.lead_raised {
                st.lead_raised = true;
                log(&id, "raise", format!("raise an ask to {route}"));
                actions.insert(0, raise);
            }
        }
        Some(s) => {
            if st.lead_down_since.take().is_some() {
                log(&id, "lead_up", format!("session {name} is {}", s.word()));
            }
            st.lead_raised = false;
        }
    }
}

/// The node's owner now: a reassignment, else the graph's.
fn owner_of(n: &Node, r: &NodeRun) -> Owner {
    r.owner
        .as_deref()
        .and_then(|o| Owner::parse(o).ok())
        .or_else(|| Owner::parse(&n.owner).ok())
        .unwrap_or(Owner::Unassigned)
}

fn owner_word(o: &Owner) -> String {
    match o {
        Owner::Person(h) => format!("person:{h}"),
        Owner::Session(s) => format!("session:{s}"),
        Owner::Lane(l) => format!("lane:{l}"),
        Owner::Unassigned => "unassigned".into(),
    }
}

fn matches_owner(o: &Owner, by: &str, g: &WorkGraph) -> bool {
    match o {
        Owner::Person(n) | Owner::Session(n) => n == by,
        Owner::Lane(l) => g
            .lanes
            .get(l)
            .is_some_and(|m| m.iter().any(|s| s.strip_prefix("session:") == Some(by))),
        Owner::Unassigned => false,
    }
}

/// The worker a session owner names, if live.
fn worker_named<'a>(workers: &'a [Worker], name: &str) -> Option<&'a Worker> {
    workers.iter().find(|w| {
        w.names
            .iter()
            .any(|n| n == name || (name.len() >= 8 && n.starts_with(name)))
    })
}

/// The claim rule (43.6): a live lane member, not the current owner, not
/// holding another ready node; idle before waiting; least recently handed
/// a node; then by name.
fn claim<'a>(
    g: &WorkGraph,
    n: &Node,
    current: &Owner,
    workers: &'a [Worker],
    holding: &BTreeSet<String>,
    assigned: &BTreeMap<String, i64>,
) -> Option<(String, &'a Worker)> {
    let lane = match current {
        Owner::Lane(l) => Some(l.clone()),
        _ => n.lane.clone(),
    }
    .or_else(|| match Owner::parse(&n.owner) {
        Ok(Owner::Lane(l)) => Some(l),
        _ => None,
    })?;
    let mut best: Option<((WorkerState, i64, String), String, &Worker)> = None;
    for m in g.lanes.get(&lane)? {
        let Some(name) = m.strip_prefix("session:") else {
            continue;
        };
        if current.name() == name || holding.contains(name) {
            continue;
        }
        let Some(w) = worker_named(workers, name) else {
            continue;
        };
        if !matches!(w.state, WorkerState::Idle | WorkerState::Waiting) {
            continue;
        }
        let key = (
            w.state,
            assigned.get(name).copied().unwrap_or(i64::MIN),
            name.to_owned(),
        );
        if best.as_ref().is_none_or(|b| key < b.0) {
            best = Some((key, name.to_owned(), w));
        }
    }
    best.map(|(_, name, w)| (name, w))
}

fn step(n: &Node) -> String {
    n.step
        .clone()
        .or_else(|| n.done.as_ref().map(Predicate::words))
        .unwrap_or_default()
}

fn grant_word(g: Grant) -> &'static str {
    match g {
        Grant::Wake => "wake",
        Grant::Reassign => "reassign",
        Grant::Raise => "raise",
        Grant::Start => "start",
    }
}

fn mins(s: i64) -> String {
    let m = s.max(0) / 60;
    if m >= 120 {
        format!("{}h{:02}m", m / 60, m % 60)
    } else {
        format!("{m}m")
    }
}

#[allow(clippy::too_many_arguments)]
#[allow(clippy::too_many_lines)]
fn ladder(
    g: &WorkGraph,
    n: &Node,
    run: &mut NodeRun,
    owner: &Owner,
    clock: Clock,
    inp: &Inputs,
    holding: &BTreeSet<String>,
    assigned: &mut BTreeMap<String, i64>,
    now: i64,
    actions: &mut Vec<Action>,
    log: &mut impl FnMut(&str, &str, String),
) {
    let base = run
        .ready_since
        .unwrap_or(now)
        .max(run.last.as_ref().map_or(i64::MIN, |a| a.at));
    let silent_for = mins(now - base);
    let next = step(n);
    let wake_text = |who: &str| {
        format!(
            "[dag {}] {} ({}) has produced nothing for {silent_for}. Next step: {next}. {who}",
            g.program, n.id, n.title
        )
    };
    let granted = |grant: Grant,
                   a: Action,
                   actions: &mut Vec<Action>,
                   log: &mut dyn FnMut(&str, &str, String)| {
        let (what, verb) = match &a {
            Action::Wake { to, .. } => ("wake", format!("wake {to}")),
            Action::Reassign { from, to, .. } => ("reassign", format!("reassign {from} -> {to}")),
            Action::Raise { route, .. } => ("raise", format!("raise an ask to {route}")),
            Action::Order { to, .. } => ("order", format!("order {to}")),
            Action::Suggest { text, .. } => ("suggest", text.clone()),
        };
        if g.granted(grant) {
            log(&n.id, what, verb);
            actions.push(a);
        } else {
            let text = format!("{verb}: needs the {} grant", grant_word(grant));
            log(&n.id, "suggest", text.clone());
            actions.push(Action::Suggest {
                node: n.id.clone(),
                text,
            });
        }
    };
    let raise = |how: &str| Action::Raise {
        node: n.id.clone(),
        route: if g.escalate_to.is_empty() {
            "self".into()
        } else {
            g.escalate_to.clone()
        },
        title: format!("{}: {} is silent for {silent_for}", g.program, n.id),
        why: format!(
            "{} ({}) owned by {} has produced no artifact since {}; next step: {next}. Ladder: {how}",
            n.id,
            n.title,
            owner_word(owner),
            utc_seconds(base),
        ),
        options: vec![
            "*I will take it".into(),
            "Hand it to another session".into(),
            "Drop it from the graph".into(),
        ],
    };
    let rung_at = run.rung_at.unwrap_or(now);
    let try_reassign = |run: &mut NodeRun,
                        assigned: &mut BTreeMap<String, i64>,
                        actions: &mut Vec<Action>,
                        log: &mut dyn FnMut(&str, &str, String)|
     -> bool {
        if !n.reassign {
            return false;
        }
        let Some((name, _)) = claim(g, n, owner, &inp.workers, holding, assigned) else {
            log(
                &n.id,
                "rung",
                "reassign skipped: no live worker in the lane".into(),
            );
            return false;
        };
        let to = format!("session:{name}");
        let a = Action::Reassign {
            node: n.id.clone(),
            from: owner_word(owner),
            to: to.clone(),
            text: wake_text(&format!(
                "It is yours now, handed over from {}.",
                owner_word(owner)
            )),
        };
        if g.granted(Grant::Reassign) {
            run.owner = Some(to);
            assigned.insert(name, now);
        }
        granted(Grant::Reassign, a, actions, log);
        true
    };
    match run.rung {
        0 => {
            // A wake cannot reach an owner that is not there: an unassigned
            // node, or one whose session the view shows stalled or stopped,
            // goes straight to the claim rule.
            let down = matches!(owner, Owner::Session(name)
                if worker_named(&inp.workers, name).is_some_and(|w| w.state == WorkerState::Down));
            if *owner == Owner::Unassigned || down {
                run.rung = 2;
                run.rung_at = Some(now);
                if down {
                    log(
                        &n.id,
                        "rung",
                        format!("wake skipped: {} is down", owner_word(owner)),
                    );
                }
                if !try_reassign(run, assigned, actions, log) {
                    run.rung = 3;
                    granted(
                        Grant::Raise,
                        raise(if down {
                            "its owner's session is down, and no live worker to hand it to"
                        } else {
                            "unassigned, and no live worker to hand it to"
                        }),
                        actions,
                        log,
                    );
                }
            } else {
                run.rung = 1;
                run.rung_at = Some(now);
                let to = owner_word(owner);
                let a = Action::Wake {
                    node: n.id.clone(),
                    to,
                    text: wake_text(
                        "Reply on the bus or push the artifact; the reconciler checks again on its next pass.",
                    ),
                };
                granted(Grant::Wake, a, actions, log);
            }
        }
        1 => {
            if n.reassign && clock.reassign_due(rung_at, now) {
                run.rung = 2;
                run.rung_at = Some(now);
                if !try_reassign(run, assigned, actions, log) {
                    // Nobody to hand it to: the raise waits from the wake.
                    run.rung_at = Some(rung_at);
                }
            } else if !n.reassign && clock.raise_due(rung_at, now) {
                run.rung = 3;
                run.rung_at = Some(now);
                granted(
                    Grant::Raise,
                    raise("woken; the node does not allow reassignment"),
                    actions,
                    log,
                );
            }
        }
        2 if clock.raise_due(rung_at, now) => {
            let how = if run.owner.is_some() {
                "woken, then reassigned"
            } else {
                "woken; no live worker to reassign to"
            };
            run.rung = 3;
            run.rung_at = Some(now);
            granted(Grant::Raise, raise(how), actions, log);
        }
        _ => {}
    }
}

/// Why a long node's probe is needed now, if it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProbeNeed {
    /// Not passed since the node became ready.
    Start,
    /// Not passed since the node overran.
    Overrun,
}

fn probe_need(r: &NodeRun) -> Option<ProbeNeed> {
    let since = r.ready_since?;
    let passed = r.probe_passed.unwrap_or(i64::MIN);
    match r.overrun_at {
        Some(o) if passed < o => Some(ProbeNeed::Overrun),
        _ if passed < since => Some(ProbeNeed::Start),
        _ => None,
    }
}

/// The probe rule for one ready node: record a pass, note an overrun, and
/// ask the owner once before the stage and once after an overrun.
#[allow(clippy::too_many_arguments)]
fn probe_step(
    g: &WorkGraph,
    n: &Node,
    run: &mut NodeRun,
    owner: &Owner,
    model: &Model,
    inp: &Inputs,
    actions: &mut Vec<Action>,
    log: &mut impl FnMut(&str, &str, String),
) {
    let now = inp.now;
    if let Some(Some(at)) = inp.probes.get(&n.id) {
        let at = (*at).min(now);
        if run.probe_passed.is_none_or(|p| at > p) {
            run.probe_passed = Some(at);
            log(&n.id, "probe", format!("passed {}", utc_seconds(at)));
        }
    }
    let (Some(probe), Some(fit), Some(since)) = (&n.probe, model.fit(n), run.ready_since) else {
        return;
    };
    if !model.long(g, n) {
        return;
    }
    let wake = model.odds[0];
    if run.overrun_at.is_none() && fit.survival(fl((now - since).max(0))) < wake {
        let at = since
            .saturating_add(secs_of(fit.quantile(1.0 - wake)))
            .min(now);
        run.overrun_at = Some(at);
        log(
            &n.id,
            "overrun",
            format!(
                "past its P{:.0} since {}",
                (1.0 - wake) * 100.0,
                utc_seconds(at)
            ),
        );
    }
    let kind = n.kind.clone().unwrap_or_default();
    let text = match probe_need(run) {
        Some(ProbeNeed::Overrun) if !run.overrun_asked => {
            run.overrun_asked = true;
            run.probe_asked.get_or_insert(now);
            format!(
                "[dag {}] {} ({}) has run {}, past what {kind} work usually takes ({} at P90). Run its probe again before going on: {}.",
                g.program,
                n.id,
                n.title,
                mins(now - since),
                mins(secs_of(fit.quantile(0.9))),
                probe.words()
            )
        }
        Some(ProbeNeed::Start) if run.probe_asked.is_none() => {
            run.probe_asked = Some(now);
            format!(
                "[dag {}] {} ({}) is a long run ({kind}, median {}). Run its probe first, before the stage: {}.",
                g.program,
                n.id,
                n.title,
                mins(secs_of(fit.quantile(0.5))),
                probe.words()
            )
        }
        _ => return,
    };
    if *owner == Owner::Unassigned || !g.granted(Grant::Wake) {
        let why = if *owner == Owner::Unassigned {
            "unassigned, nobody to wake"
        } else {
            "needs the wake grant"
        };
        let text = format!("run the probe ({}): {why}", probe.words());
        log(&n.id, "suggest", text.clone());
        actions.push(Action::Suggest {
            node: n.id.clone(),
            text,
        });
        return;
    }
    let to = owner_word(owner);
    log(&n.id, "wake", format!("wake {to}: probe {}", probe.words()));
    actions.push(Action::Wake {
        node: n.id.clone(),
        to,
        text,
    });
}

/// The probe state in status: `none`, `needed` or `passed <time>`.
fn probe_word(g: &WorkGraph, n: &Node, r: &NodeRun, model: &Model) -> String {
    let ready = r.done_at.is_none() && r.ready_since.is_some();
    if n.probe.is_none() || !model.long(g, n) {
        return "none".into();
    }
    if ready && probe_need(r).is_some() {
        return "needed".into();
    }
    match r.probe_passed {
        Some(t) => format!("passed {}", utc_seconds(t)),
        None => "none".into(),
    }
}

/// Two significant digits.
fn sig2(p: f64) -> String {
    if p <= 0.0 || !p.is_finite() {
        return "0".into();
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let d = (1.0 - p.log10().floor()).max(1.0) as usize;
    format!("{p:.d$}")
}

/// Nodes with a kind: their kind's median, or the median of what is left
/// given the time already spent.
fn remaining(
    g: &WorkGraph,
    model: &Model,
    done: &BTreeMap<String, i64>,
    ready: &BTreeMap<String, i64>,
    now: i64,
) -> BTreeMap<String, i64> {
    g.nodes
        .iter()
        .filter(|n| !done.contains_key(&n.id))
        .filter_map(|n| {
            let fit = model.fit(n)?;
            let r = match ready.get(&n.id) {
                Some(&since) => {
                    let e = fl((now - since).max(0));
                    fit.quantile(1.0 - fit.survival(e) / 2.0) - e
                }
                None => fit.quantile(0.5),
            };
            Some((n.id.clone(), secs_of(r).max(60)))
        })
        .collect()
}

/// When each node of `g` was done, and its start and finish in every pass
/// of the forecast, from the state a pass wrote, for the curve of free room
/// (design 53.2). Durations are the kinds' priors and the graph's own
/// finished runs: the history sources of a pass are not read again.
pub fn draws(
    g: &WorkGraph,
    st: &State,
    now: i64,
) -> (BTreeMap<String, i64>, BTreeMap<String, Vec<Span>>) {
    let done: BTreeMap<String, i64> = st
        .nodes
        .iter()
        .filter_map(|(k, r)| r.done_at.map(|t| (k.clone(), t)))
        .collect();
    let ready: BTreeMap<String, i64> = st
        .nodes
        .iter()
        .filter(|(_, r)| r.done_at.is_none())
        .filter_map(|(k, r)| r.ready_since.map(|t| (k.clone(), t)))
        .collect();
    let model = Model::new(g, st, &BTreeMap::new());
    let pl = plan_with(
        g,
        &done,
        &ready,
        now,
        &remaining(g, &model, &done, &ready, now),
    );
    let (_, spans) = forecast_spans(g, &model.fits, &pl, &done, &ready, now, g.samples(), SEED);
    (done, spans)
}

#[allow(clippy::many_single_char_names, clippy::too_many_lines)]
fn status(
    g: &WorkGraph,
    st: &State,
    pl: &Plan,
    inp: &Inputs,
    actions: &[Action],
    model: &Model,
) -> Status {
    let now = inp.now;
    let fc = (!g.kinds.is_empty()).then(|| {
        let done: BTreeMap<String, i64> = st
            .nodes
            .iter()
            .filter_map(|(k, r)| r.done_at.map(|t| (k.clone(), t)))
            .collect();
        let ready: BTreeMap<String, i64> = st
            .nodes
            .iter()
            .filter(|(_, r)| r.done_at.is_none())
            .filter_map(|(k, r)| r.ready_since.map(|t| (k.clone(), t)))
            .collect();
        forecast(g, &model.fits, pl, &done, &ready, now, g.samples(), SEED)
    });
    let critical: BTreeSet<&String> = pl.critical.iter().collect();
    let nodes = g
        .topo_order()
        .iter()
        .map(|id| {
            let n = g.node(id).expect("topo_order yields nodes");
            let r = &st.nodes[id];
            let p = &pl.nodes[id];
            let owner = owner_of(n, r);
            let owner_state = match &owner {
                Owner::Session(s) => {
                    worker_named(&inp.workers, s).map(|w| w.state.word().to_owned())
                }
                _ => None,
            };
            let reference = match r.outcome {
                Outcome::Done => r.done_at,
                Outcome::Waiting => None,
                _ => Some(
                    r.ready_since
                        .unwrap_or(now)
                        .max(r.last.as_ref().map_or(i64::MIN, |a| a.at)),
                ),
            };
            let fit = model.fit(n);
            let ready_base = match r.outcome {
                Outcome::Done | Outcome::Waiting => None,
                _ => r.ready_since.zip(reference),
            };
            let next_artifact_by = match (fit, ready_base) {
                (_, None) => None,
                (Some(fit), Some((since, base))) => {
                    let [wake, reassign, raise] = model.odds;
                    let odds = match r.rung {
                        0 => wake,
                        1 if n.reassign => reassign,
                        _ => raise,
                    };
                    Some(p_reaches(fit, since, base, odds))
                }
                (None, Some((_, b))) => {
                    Some(b.max(r.rung_at.unwrap_or(i64::MIN)) + g.timing(n).quiet)
                }
            };
            let node_fc = fc.as_ref().and_then(|f| f.nodes.get(id));
            NodeStatus {
                id: id.clone(),
                title: n.title.clone(),
                outcome: r.outcome,
                owner: owner_word(&owner),
                owner_state,
                age: reference.map_or(0, |t| (now - t).max(0)),
                last: r
                    .last
                    .as_ref()
                    .map(|a| format!("{} {} {}", utc_seconds(a.at), a.kind.word(), a.what)),
                next_artifact_by,
                finish: p.finish,
                slack: p.slack(),
                critical: critical.contains(id),
                rung: r.rung,
                unchecked: r.done_at.is_none()
                    && !matches!(n.done, Some(Predicate::Manual { .. }))
                    && inp
                        .checks
                        .get(id)
                        .is_none_or(|c| c.verdict == Verdict::Unknown),
                evidence: if r.done_at.is_some() {
                    r.evidence.clone()
                } else {
                    inp.checks
                        .get(id)
                        .map_or_else(String::new, |c| c.evidence.clone())
                },
                kind: n.kind.clone(),
                p_silent: fit
                    .zip(ready_base)
                    .map(|(fit, (since, base))| p_silent(fit, since, base, now)),
                forecast: node_fc.map(|f| f.finish),
                p_critical: node_fc.map(|f| f.p_critical),
                probe: fit.map(|_| probe_word(g, n, r, model)),
                surprise: node_surprise(
                    st,
                    n,
                    r,
                    model,
                    now,
                    ready_base,
                    inp.prs.get(id),
                    unacked(g, n, r, inp.orders.get(id), now),
                    claim_false(r, inp.claims.get(id), inp, id).then(|| {
                        if inp.claims.get(id).is_some_and(|c| c.stage == "green") {
                            Class::ReadyButRed
                        } else {
                            Class::ClaimedNotVerified
                        }
                    }),
                    matches!(&owner, Owner::Session(s)
                        if worker_named(&inp.workers, s).is_some_and(|w| w.state == WorkerState::Down)),
                ),
                pr: inp.prs.get(id).cloned(),
                order: inp.orders.get(id).map(|o| OrderStatus {
                    order: o.clone(),
                    acked_at: acked_at(r, o),
                    unacked: unacked(g, n, r, Some(o), now),
                }),
                taken: inp.takes.get(id).cloned(),
                uses: Vec::new(),
                claim: inp.claims.get(id).map(|c| ClaimStatus {
                    claim: c.clone(),
                    verified: claim_verified(r, c, inp, id),
                }),
            }
        })
        .collect::<Vec<NodeStatus>>();
    let mut drift = surprise::drift(&nodes, surprise::WINDOW_SECS, model.odds[0]);
    let lead = g.lead.clone().map(|session| {
        let state = g
            .lead_session()
            .and_then(|n| worker_named(&inp.workers, n))
            .map(|w| w.state);
        let surprise = (state == Some(WorkerState::Down))
            .then(|| Surprise::open(Class::LeadDown, model.odds[2], false));
        let l = LeadStatus {
            session,
            state: state.map(|s| s.word().to_owned()),
            down_since: st.lead_down_since,
            raised: st.lead_raised,
            surprise,
        };
        if let Some(x) = &l.surprise {
            drift.count_lead(&l.id(), x);
        }
        l
    });
    let untracked = untracked(g, st, inp, model.odds[0]);
    for u in &untracked {
        drift.count_untracked(&u.id(), &u.surprise);
    }
    Status {
        schema_version: STATE_SCHEMA_VERSION,
        program: g.program.clone(),
        title: g.title.clone(),
        at: now,
        finish: pl.finish,
        critical: pl.critical.clone(),
        nodes,
        discovered: st.discovered.clone(),
        suggestions: actions
            .iter()
            .filter_map(|a| match a {
                Action::Suggest { node, text } => Some(format!("{node}: {text}")),
                _ => None,
            })
            .collect(),
        forecast: fc.map(|f| f.program),
        kinds: model
            .fits
            .iter()
            .map(|(k, f)| {
                (
                    k.clone(),
                    KindStatus {
                        n: f.n,
                        p10: secs_of(f.quantile(0.1)),
                        p50: secs_of(f.quantile(0.5)),
                        p90: secs_of(f.quantile(0.9)),
                        calibration: model.calib.get(k).cloned(),
                    },
                )
            })
            .collect(),
        drift: Some(drift),
        lead,
        untracked,
        rootcause: Vec::new(),
        coupling: None,
    }
}

/// A node's surprise: a finished node's duration, or an open node's age,
/// silence or missing owner, or a reviewer's claim its pull request does
/// not bear out, whichever is least likely under the plan. A start first
/// seen when the graph was is replaced by the pull request's opening time
/// when that is earlier.
#[allow(clippy::too_many_arguments)]
fn node_surprise(
    st: &State,
    n: &Node,
    r: &NodeRun,
    model: &Model,
    now: i64,
    ready_base: Option<(i64, i64)>,
    pr: Option<&PrFacts>,
    order_unacked: bool,
    claim_false: Option<Class>,
    owner_down: bool,
) -> Option<Surprise> {
    let fit = model.fit(n);
    let provisional = n
        .kind
        .as_ref()
        .is_none_or(|k| model.calib.get(k).is_none_or(|c| !c.calibrated));
    let [wake, reassign, raise] = model.odds;
    let opened = pr.map(|p| p.opened_at).filter(|t| *t > 0);
    let start = |since: i64| match opened {
        Some(o) if since <= st.started && o < since => Some(o),
        _ if since > st.started => Some(since),
        _ => None,
    };
    let mut best: Option<Surprise> = None;
    let mut take = |s: Surprise| {
        best = Some(match best.take() {
            Some(b) => b.max(s),
            None => s,
        });
    };
    for f in pr.map_or_default(PrFacts::findings) {
        match f {
            Finding::ReadyButRed(_) => take(Surprise::open(Class::ReadyButRed, reassign, false)),
            Finding::MergedOverBlock(_) => {
                take(Surprise::open(Class::MergedOverBlock, raise, false));
            }
            Finding::RedTwice(_) => take(Surprise::open(Class::RedTwice, reassign, false)),
            Finding::RefreshUnprobed(_) => {
                take(Surprise::open(Class::RefreshUnprobed, wake, false));
            }
        }
    }
    match r.outcome {
        Outcome::Waiting => return None,
        Outcome::Done => {
            // A `released` or `deployed` claim is checked after done too.
            if let Some(c) = claim_false {
                take(Surprise::open(c, reassign, false));
            }
            // A node done when first seen has no ready time: its start is
            // the first sighting, and the pull request may say more.
            let since = r.ready_since.unwrap_or(st.started);
            if let (Some(fit), Some(done)) = (fit, r.done_at)
                && let Some(from) = start(since)
                && done > from
            {
                take(Surprise::finished(
                    fit.survival(fl(done - from)),
                    provisional,
                ));
            }
        }
        Outcome::OnTrack | Outcome::Diverged | Outcome::Silent => {
            match (fit, ready_base) {
                (Some(fit), Some((since, base))) => {
                    let from = start(since).unwrap_or(since);
                    take(Surprise::open(
                        Class::Overdue,
                        fit.survival(fl((now - from).max(0))),
                        provisional,
                    ));
                    take(Surprise::open(
                        Class::Silent,
                        p_silent(fit, from, base, now),
                        provisional,
                    ));
                }
                _ if r.rung > 0 => {
                    let p = [wake, reassign, raise][usize::from(r.rung.min(3)) - 1];
                    take(Surprise::open(Class::Silent, p, false));
                }
                _ => {}
            }
            if owner_of(n, r) == Owner::Unassigned {
                take(Surprise::open(Class::Unowned, reassign, false));
            }
            if order_unacked {
                take(Surprise::open(Class::OrderUnacked, wake, false));
            }
            if let Some(c) = claim_false {
                take(Surprise::open(c, reassign, false));
            }
            if owner_down {
                take(Surprise::open(Class::OwnerDown, reassign, false));
            }
        }
    }
    best
}

/// An order and what followed it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct OrderStatus {
    /// The order.
    pub order: Order,
    /// The first artifact for the node after delivery: the acknowledgement.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acked_at: Option<i64>,
    /// Delivered, `ack_within` has passed and no artifact followed.
    pub unacked: bool,
}

/// A stage claim and whether the artifacts bear it out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ClaimStatus {
    /// The claim.
    pub claim: StageClaim,
    /// `true` or `false` as the artifacts show; absent for a stage the pass
    /// does not check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified: Option<bool>,
}

/// A stage claim the artifacts read this pass contradict.
fn claim_false(r: &NodeRun, c: Option<&StageClaim>, inp: &Inputs, id: &str) -> bool {
    c.and_then(|c| claim_verified(r, c, inp, id)) == Some(false)
}

/// Whether the artifacts bear a stage claim out: `released` and `deployed`
/// by the node's `release` or `deploy` predicate, the rest by
/// [`StageClaim::verified`].
fn claim_verified(r: &NodeRun, c: &StageClaim, inp: &Inputs, id: &str) -> Option<bool> {
    match c.stage.as_str() {
        "released" | "deployed" => inp.stage_checks.get(id).and_then(|k| match k.verdict {
            Verdict::Done => Some(true),
            Verdict::NotDone => Some(false),
            Verdict::Unknown => None,
        }),
        _ => {
            // The done-predicate as read: done, read as not done, or not
            // known (a failed read, or no answer this pass) and then never
            // a fact.
            let done = if r.outcome == Outcome::Done {
                Some(true)
            } else {
                inp.checks
                    .get(id)
                    .and_then(|k| (k.verdict == Verdict::NotDone).then_some(false))
            };
            c.verified(done, inp.prs.get(id))
        }
    }
}

/// When an order was acknowledged: the node's latest artifact, when it is
/// later than the delivery.
fn acked_at(r: &NodeRun, o: &Order) -> Option<i64> {
    r.last.as_ref().map(|a| a.at).filter(|t| *t > o.at)
}

/// A delivered order to an open node, with no artifact for the node within
/// `ack_within` of delivery.
fn unacked(g: &WorkGraph, n: &Node, r: &NodeRun, o: Option<&Order>, now: i64) -> bool {
    o.is_some_and(|o| {
        o.delivered()
            && !matches!(r.outcome, Outcome::Done | Outcome::Waiting)
            && now - o.at > g.timing(n).ack_within
            && acked_at(r, o).is_none()
    })
}

/// The status as text: a summary line, silent nodes first, then the rest
/// in plan order, the critical path and the suggestions.
pub fn render(s: &Status) -> String {
    let count = |o: Outcome| s.nodes.iter().filter(|n| n.outcome == o).count();
    let mut out = format!(
        "{} ({}): {} done, {} on track, {} diverged, {} silent, {} waiting; finish {}\n",
        s.program,
        utc_seconds(s.at),
        count(Outcome::Done),
        count(Outcome::OnTrack),
        count(Outcome::Diverged),
        count(Outcome::Silent),
        count(Outcome::Waiting),
        utc_seconds(s.finish),
    );
    if let Some(f) = &s.forecast {
        out.push_str(&format!("forecast: finish {}\n", span(f)));
    }
    if let Some(d) = &s.drift {
        out.push_str(&drift_lines(s, d));
    }
    let mut rows: Vec<&NodeStatus> = s.nodes.iter().collect();
    rows.sort_by_key(|n| (n.outcome != Outcome::Silent, n.outcome == Outcome::Done));
    for n in rows {
        let mark = if n.critical { "*" } else { " " };
        let age = match n.outcome {
            Outcome::Waiting => String::new(),
            _ => format!(" {}", mins(n.age)),
        };
        let mut line = format!(
            "{mark} {:<9} {:<24} {:<28}{age}",
            n.outcome.word(),
            n.id,
            n.owner
        );
        if let Some(w) = &n.owner_state {
            line.push_str(&format!(" ({w})"));
        }
        if n.rung > 0 {
            line.push_str(&format!(
                " rung {}",
                ["", "woken", "reassigned", "raised"][usize::from(n.rung.min(3))]
            ));
        }
        if n.unchecked {
            line.push_str(" [not checked this pass]");
        }
        if let Some(p) = n.p_silent {
            line.push_str(&format!(" p {}", sig2(p)));
        }
        if let Some(pr) = n.probe.as_deref().filter(|p| *p != "none") {
            line.push_str(&format!(" probe {pr}"));
        }
        let eta = match (&n.kind, &n.forecast) {
            (Some(_), Some(f)) => format!("finish {}", span(f)),
            _ => format!("eta {}", utc_seconds(n.finish)),
        };
        match n.outcome {
            Outcome::Done => line.push_str(&format!(" · {}", n.evidence)),
            Outcome::Waiting if n.kind.is_some() && n.forecast.is_some() => {
                line.push_str(&format!(" · {eta}"));
            }
            Outcome::Waiting => {}
            _ => {
                line.push_str(&format!(" · {eta}"));
                if let Some(l) = &n.last {
                    line.push_str(&format!(" · last {l}"));
                }
            }
        }
        out.push_str(line.trim_end());
        out.push('\n');
    }
    if !s.critical.is_empty() {
        out.push_str(&format!("critical path: {}\n", s.critical.join(" -> ")));
    }
    for d in &s.discovered {
        out.push_str(&format!(
            "discovered: {} (from {}, {})\n",
            d.pr, d.from, d.owner
        ));
    }
    for x in &s.suggestions {
        out.push_str(&format!("suggest: {x}\n"));
    }
    out
}

/// Drift and its parts, then the differences worst first.
fn drift_lines(s: &Status, d: &Drift) -> String {
    let mut out = surprise::headline(d);
    for x in surprise::differences(s, d) {
        out.push_str(&format!(
            "  {:>5.1} bits {:<8} {:<24} {}{}\n",
            x.surprise.bits,
            x.surprise.class.word(),
            x.id,
            x.in_words,
            if x.surprise.provisional {
                " [provisional]"
            } else {
                ""
            },
        ));
    }
    out
}

/// A forecast range in words: `p10 … p50 … p90`, UTC.
fn span(r: &Range) -> String {
    format!(
        "{} … {} … {}",
        utc_seconds(r.p10),
        utc_seconds(r.p50),
        utc_seconds(r.p90)
    )
}

/// The lens panel's lines for one program: a summary, each silent node,
/// and the critical path.
pub fn lens_lines(s: &Status, now: i64) -> Vec<String> {
    let count = |o: Outcome| s.nodes.iter().filter(|n| n.outcome == o).count();
    let mut out = vec![format!(
        "{}: {} silent, {} diverged, {} on track, {} waiting, {} done · finish {} · read {} ago",
        s.program,
        count(Outcome::Silent),
        count(Outcome::Diverged),
        count(Outcome::OnTrack),
        count(Outcome::Waiting),
        count(Outcome::Done),
        &utc_seconds(s.finish)[11..16],
        mins(now - s.at),
    )];
    for n in s.nodes.iter().filter(|n| n.outcome == Outcome::Silent) {
        out.push(format!(
            "  silent {} ({}) {}{}",
            n.id,
            n.owner,
            mins(n.age),
            ["", ", woken", ", reassigned", ", raised"][usize::from(n.rung.min(3))]
        ));
    }
    if !s.critical.is_empty() {
        out.push(format!("  critical: {}", s.critical.join(" -> ")));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const M: i64 = 60;
    const T0: i64 = 1_800_000_000;

    fn graph(extra: &str) -> WorkGraph {
        WorkGraph::parse(&format!(
            "schema_version: 1\nprogram: rel\ngoal: ship\nescalate_to: person:ana\ngrants: [wake, reassign, raise]\nlanes: {{fixers: [\"session:w1\", \"session:w2\"]}}\ndefaults: {{quiet: 30m, reassign_after: 20m, raise_after: 20m}}\n{extra}nodes:\n  - {{id: fix, title: fix the bug, owner: \"session:w0\", lane: fixers, reassign: true, expect: 2h, done: {{kind: pr_merged, pr: \"acme/app#7\"}}}}\n  - {{id: soak, title: soak it, owner: \"lane:fixers\", depends_on: [fix], expect: 1h, done: {{kind: relay_job_exit0, job: \"soak-*\"}}}}\n  - {{id: ship, title: ship, owner: \"person:ana\", depends_on: [soak], expect: 30m, done: {{kind: manual, approver: \"person:ana\"}}}}\n"
        ))
        .unwrap()
    }

    fn workers() -> Vec<Worker> {
        vec![
            Worker {
                names: vec!["w0".into()],
                state: WorkerState::Working,
            },
            Worker {
                names: vec!["w1".into()],
                state: WorkerState::Waiting,
            },
            Worker {
                names: vec!["w2".into()],
                state: WorkerState::Idle,
            },
        ]
    }

    fn at(now: i64) -> Inputs {
        Inputs {
            now,
            workers: workers(),
            ..Inputs::default()
        }
    }

    fn art(node: &str, at: i64, kind: ArtifactKind, by: &str) -> (String, Vec<Artifact>) {
        (
            node.into(),
            vec![Artifact {
                at,
                kind,
                by: by.into(),
                what: format!("{} at {at}", kind.word()),
                refs: vec![],
            }],
        )
    }

    fn kinds(p: &Pass) -> Vec<&'static str> {
        p.actions
            .iter()
            .map(|a| match a {
                Action::Wake { .. } => "wake",
                Action::Reassign { .. } => "reassign",
                Action::Raise { .. } => "raise",
                Action::Order { .. } => "order",
                Action::Suggest { .. } => "suggest",
            })
            .collect()
    }

    #[test]
    fn met_an_expected_artifact_by_the_owner_keeps_the_node_on_track() {
        let g = graph("");
        let p0 = reconcile(&g, &State::default(), &at(T0));
        assert_eq!(p0.state.nodes["fix"].outcome, Outcome::OnTrack);
        assert_eq!(p0.state.nodes["soak"].outcome, Outcome::Waiting);
        let mut i = at(T0 + 40 * M);
        i.artifacts
            .extend([art("fix", T0 + 25 * M, ArtifactKind::Pr, "w0")]);
        let p1 = reconcile(&g, &p0.state, &i);
        assert_eq!(p1.state.nodes["fix"].outcome, Outcome::OnTrack);
        assert_eq!(p1.actions, Vec::<Action>::new());
        // 30m quiet from the artifact at 25m: due at 55m, not yet silent.
        assert_eq!(p1.status.nodes[0].next_artifact_by, Some(T0 + 55 * M));
    }

    #[test]
    fn diverged_progress_is_recorded_and_moves_the_expectation_never_flagged() {
        let g = graph("");
        let p0 = reconcile(&g, &State::default(), &at(T0));
        let mut i = at(T0 + 35 * M);
        // A relay job, not a PR, by somebody else.
        i.artifacts
            .extend([art("fix", T0 + 20 * M, ArtifactKind::RelayJob, "w9")]);
        let p1 = reconcile(&g, &p0.state, &i);
        let r = &p1.state.nodes["fix"];
        assert_eq!(r.outcome, Outcome::Diverged);
        assert_eq!(r.expected, Some(ArtifactKind::RelayJob));
        assert!(p1.actions.is_empty(), "{:?}", p1.actions);
        assert!(
            p1.audit
                .iter()
                .any(|a| a.what == "diverged" && a.detail.contains("now expecting relay_job"))
        );
        // The next relay job by anyone now counts as met.
        let mut i = at(T0 + 45 * M);
        i.artifacts
            .extend([art("fix", T0 + 44 * M, ArtifactKind::RelayJob, "")]);
        assert_eq!(
            reconcile(&g, &p1.state, &i).state.nodes["fix"].outcome,
            Outcome::OnTrack
        );
    }

    #[test]
    fn silent_climbs_wake_then_reassign_then_raise_and_activity_resets() {
        let g = graph("");
        let p0 = reconcile(&g, &State::default(), &at(T0));
        // 31m with nothing: silent, wake the owner.
        let p1 = reconcile(&g, &p0.state, &at(T0 + 31 * M));
        assert_eq!(p1.state.nodes["fix"].outcome, Outcome::Silent);
        assert_eq!(kinds(&p1), ["wake"]);
        match &p1.actions[0] {
            Action::Wake { to, text, .. } => {
                assert_eq!(to, "session:w0");
                assert!(text.contains("Next step: get acme/app#7 merged"), "{text}");
            }
            a => panic!("{a:?}"),
        }
        // 10m later: still inside reassign_after, nothing new.
        let p2 = reconcile(&g, &p1.state, &at(T0 + 41 * M));
        assert_eq!(p2.actions, Vec::<Action>::new());
        // 20m after the wake: reassign to the idle lane member w2 (idle
        // before waiting).
        let p3 = reconcile(&g, &p2.state, &at(T0 + 51 * M));
        assert_eq!(kinds(&p3), ["reassign"]);
        assert_eq!(p3.state.nodes["fix"].owner.as_deref(), Some("session:w2"));
        // 20m after the reassignment: raise to the person.
        let p4 = reconcile(&g, &p3.state, &at(T0 + 71 * M));
        assert_eq!(kinds(&p4), ["raise"]);
        match &p4.actions[0] {
            Action::Raise { route, why, .. } => {
                assert_eq!(route, "person:ana");
                assert!(why.contains("woken, then reassigned"), "{why}");
            }
            a => panic!("{a:?}"),
        }
        // Raised once.
        assert_eq!(
            reconcile(&g, &p4.state, &at(T0 + 120 * M)).actions,
            Vec::<Action>::new()
        );
        // An artifact resets the ladder.
        let mut i = at(T0 + 125 * M);
        i.artifacts
            .extend([art("fix", T0 + 124 * M, ArtifactKind::Pr, "w2")]);
        let p5 = reconcile(&g, &p4.state, &i);
        assert_eq!(p5.state.nodes["fix"].rung, 0);
        assert_eq!(p5.state.nodes["fix"].outcome, Outcome::OnTrack);
    }

    #[test]
    fn a_node_taken_over_by_a_person_gets_no_automatic_remedy() {
        use crate::actual::Take;
        let g = graph("");
        let p0 = reconcile(&g, &State::default(), &at(T0));
        let take = |i: &mut Inputs| {
            i.takes.insert(
                "fix".into(),
                Take {
                    node: "fix".into(),
                    claim: "take".into(),
                    by: "person:bo".into(),
                    at: T0 + M,
                },
            );
        };
        let mut i = at(T0 + 31 * M);
        take(&mut i);
        let p1 = reconcile(&g, &p0.state, &i);
        // Silent, as without the take, but nothing is done about it.
        assert_eq!(p1.state.nodes["fix"].outcome, Outcome::Silent);
        assert_eq!(p1.state.nodes["fix"].owner.as_deref(), Some("person:bo"));
        assert!(
            kinds(&p1).iter().all(|k| *k == "suggest"),
            "{:?}",
            p1.actions
        );
        assert!(
            p1.audit
                .iter()
                .any(|a| a.what == "take" && a.detail == "person:bo took it over")
        );
        let row = p1.status.nodes.iter().find(|n| n.id == "fix").unwrap();
        assert_eq!(row.owner, "person:bo");
        assert_eq!(row.taken.as_ref().unwrap().by, "person:bo");
        let text = surprise::explain(&p1.status, "fix").unwrap();
        assert!(text.contains("taken:  by person:bo"), "{text}");
        // Past every rung: still nothing, and the take is logged once.
        let mut i = at(T0 + 120 * M);
        take(&mut i);
        let p2 = reconcile(&g, &p1.state, &i);
        assert!(
            kinds(&p2).iter().all(|k| *k == "suggest"),
            "{:?}",
            p2.actions
        );
        assert!(!p2.audit.iter().any(|a| a.what == "take"));
    }

    #[test]
    fn three_differences_of_one_class_file_a_root_cause_item_raised_once() {
        use crate::actual::Fix;
        let g = WorkGraph::parse(
            "schema_version: 1\nprogram: k\nescalate_to: person:ana\ngrants: [wake, raise]\ndefaults: {quiet: 30m}\nnodes:\n  - {id: a, owner: \"session:w0\", done: {kind: manual, approver: \"person:p\"}}\n  - {id: b, owner: \"session:w1\", done: {kind: manual, approver: \"person:p\"}}\n  - {id: c, owner: \"session:w2\", done: {kind: manual, approver: \"person:p\"}}\n",
        )
        .unwrap();
        let p0 = reconcile(&g, &State::default(), &at(T0));
        assert!(p0.state.rootcause.is_empty());
        // All three go silent: three openings of `silent`, one item.
        let p1 = reconcile(&g, &p0.state, &at(T0 + 31 * M));
        let item = &p1.state.rootcause[&Class::Silent];
        assert_eq!(item.nodes, ["a", "b", "c"]);
        assert!(item.raised && item.fix.is_none());
        let raises: Vec<&Action> = p1
            .actions
            .iter()
            .filter(|a| matches!(a, Action::Raise { node, .. } if node == "rootcause:silent"))
            .collect();
        assert_eq!(raises.len(), 1, "{:?}", p1.actions);
        assert!(
            p1.audit
                .iter()
                .any(|a| a.what == "rootcause" && a.detail.starts_with("filed silent"))
        );
        assert_eq!(p1.status.rootcause.len(), 1);
        // Still silent: no new opening, no second raise.
        let p2 = reconcile(&g, &p1.state, &at(T0 + 35 * M));
        assert!(!p2.actions.iter().any(|a| a.node() == "rootcause:silent"));
        // A fix closes it.
        let mut i = at(T0 + 40 * M);
        i.fixes.insert(
            "silent".into(),
            Fix {
                claim: "fix".into(),
                class: "silent".into(),
                fix: "acme/app#9".into(),
                by: "person:ana".into(),
                at: T0 + 39 * M,
            },
        );
        let p3 = reconcile(&g, &p2.state, &i);
        let item = &p3.state.rootcause[&Class::Silent];
        assert_eq!(item.fix.as_ref().unwrap().fix, "acme/app#9");
        // Openings before the fix do not reopen it; three after it do.
        let p4 = reconcile(&g, &p3.state, &i);
        assert!(p4.state.rootcause[&Class::Silent].fix.is_some());
        let mut again = p4.state.clone();
        again.listed.clear();
        i.now = T0 + 50 * M;
        let p5 = reconcile(&g, &again, &i);
        let item = &p5.state.rootcause[&Class::Silent];
        assert!(item.fix.is_none() && item.raised, "{item:?}");
        assert!(
            p5.audit
                .iter()
                .any(|a| a.detail.starts_with("reopened silent"))
        );
        // Without the raise grant: a suggestion, not raised.
        let g = WorkGraph {
            grants: vec![Grant::Wake],
            ..g
        };
        let q = reconcile(&g, &p0.state, &at(T0 + 31 * M));
        assert!(!q.state.rootcause[&Class::Silent].raised);
        assert!(
            q.status
                .suggestions
                .iter()
                .any(|s| s.starts_with("rootcause:silent: silent opened 3")),
            "{:?}",
            q.status.suggestions
        );
    }

    #[test]
    fn a_root_cause_fix_worked_when_its_class_stays_below_the_old_lower_limit() {
        use crate::actual::Fix;
        use crate::surprise::{DriftLine, Part, RootCauseView, TABLE_VERSION};
        const D: i64 = 86_400;
        let line = |at: i64, excess: f64| DriftLine {
            at,
            bits: excess,
            by_class: [(Class::Silent, Part { n: 1, excess })].into(),
            counted: 1,
            not_verified: 0,
            provisional: 0,
            table_version: TABLE_VERSION,
        };
        let filed = 20 * D;
        // Baseline days 13..19: 3, 4, 3, 4, 3, 4, 3.
        let mut lines: Vec<DriftLine> = (13..20)
            .map(|d| line(d * D + 3600, if d % 2 == 0 { 4.0 } else { 3.0 }))
            .collect();
        // After the fix at day 21: 0.5 a day.
        lines.extend((21..25).map(|d| line(d * D + 3600, 0.5)));
        let mut item = RootCause {
            class: Class::Silent,
            nodes: vec!["a".into(), "b".into(), "c".into()],
            opened_at: filed,
            raised: true,
            fix: None,
        };
        let open = RootCauseView::of(&item, &lines, 25 * D);
        assert_eq!(open.baseline.days.len(), 7);
        assert!(open.since_fix.is_none() && open.worked.is_none());
        item.fix = Some(Fix {
            claim: "fix".into(),
            class: "silent".into(),
            fix: "acme/app#9".into(),
            by: "person:ana".into(),
            at: 21 * D,
        });
        let v = RootCauseView::of(&item, &lines, 25 * D);
        assert_eq!(v.since_fix.as_ref().unwrap().days.len(), 4);
        assert_eq!(v.worked, Some(true), "{v:?}");
        // A day back at the old level: not worked.
        lines.push(line(25 * D + 3600, 4.0));
        let v = RootCauseView::of(&item, &lines, 26 * D);
        assert_eq!(v.worked, Some(false));
    }

    #[test]
    fn a_silent_node_whose_owner_is_down_is_reassigned_without_a_wake() {
        let g = graph("");
        let down = |now: i64| {
            let mut i = at(now);
            i.workers[0].state = WorkerState::Down;
            i
        };
        let p0 = reconcile(&g, &State::default(), &down(T0));
        let p1 = reconcile(&g, &p0.state, &down(T0 + 31 * M));
        assert_eq!(kinds(&p1), ["reassign"]);
        assert_eq!(p1.state.nodes["fix"].owner.as_deref(), Some("session:w2"));
        assert!(
            p1.audit
                .iter()
                .any(|a| a.detail == "wake skipped: session:w0 is down"),
            "{:?}",
            p1.audit
        );
        // No live worker to hand it to: the card, still no wake.
        let mut i = down(T0 + 31 * M);
        i.workers.truncate(1);
        let p = reconcile(&g, &p0.state, &i);
        assert_eq!(kinds(&p), ["raise"]);
        match &p.actions[0] {
            Action::Raise { why, .. } => {
                assert!(why.contains("its owner's session is down"), "{why}");
            }
            a => panic!("{a:?}"),
        }
    }

    #[test]
    fn without_a_worker_reassignment_is_skipped_and_the_raise_follows_the_wake() {
        let g = graph("");
        let mut base = at(T0);
        base.workers.truncate(1);
        let p0 = reconcile(&g, &State::default(), &base);
        let mut i = at(T0 + 31 * M);
        i.workers.truncate(1);
        let p1 = reconcile(&g, &p0.state, &i);
        assert_eq!(kinds(&p1), ["wake"]);
        let mut i = at(T0 + 51 * M);
        i.workers.truncate(1);
        let p2 = reconcile(&g, &p1.state, &i);
        assert_eq!(p2.actions, Vec::<Action>::new());
        assert!(p2.audit.iter().any(|a| a.detail.contains("no live worker")));
        // raise_after (20m) counts from the wake at 31m.
        let mut i = at(T0 + 52 * M);
        i.workers.truncate(1);
        assert_eq!(kinds(&reconcile(&g, &p2.state, &i)), ["raise"]);
    }

    #[test]
    fn an_ungranted_action_becomes_a_suggestion_and_the_ladder_still_climbs() {
        let g = WorkGraph {
            grants: vec![],
            ..graph("")
        };
        let p0 = reconcile(&g, &State::default(), &at(T0));
        let p1 = reconcile(&g, &p0.state, &at(T0 + 31 * M));
        assert_eq!(kinds(&p1), ["suggest"]);
        assert_eq!(p1.state.nodes["fix"].rung, 1);
        assert!(p1.status.suggestions[0].contains("needs the wake grant"));
    }

    #[test]
    fn done_is_sticky_and_readies_the_next_node_from_the_done_time() {
        let g = graph("");
        let p0 = reconcile(&g, &State::default(), &at(T0));
        let mut i = at(T0 + 60 * M);
        i.checks.insert(
            "fix".into(),
            Check {
                verdict: Verdict::Done,
                evidence: "acme/app#7 merged".into(),
                at: Some(T0 + 50 * M),
                ..Check::default()
            },
        );
        let p1 = reconcile(&g, &p0.state, &i);
        assert_eq!(p1.state.nodes["fix"].done_at, Some(T0 + 50 * M));
        assert_eq!(p1.state.nodes["soak"].ready_since, Some(T0 + 50 * M));
        // Not re-read next pass and still done.
        let p2 = reconcile(&g, &p1.state, &at(T0 + 61 * M));
        assert_eq!(p2.state.nodes["fix"].outcome, Outcome::Done);
        assert_eq!(p2.plan.critical, ["soak", "ship"]);
    }

    #[test]
    fn an_unassigned_node_is_claimed_by_the_rule_or_raised() {
        let g = WorkGraph::parse(
            "schema_version: 1\nprogram: p\ngrants: [wake, reassign, raise]\nlanes: {l: [\"session:b\", \"session:a\"]}\ndefaults: {quiet: 10m}\nnodes:\n  - {id: x, owner: unassigned, lane: l, reassign: true, done: {kind: relay_job_exit0, job: \"x-*\"}}\n  - {id: y, owner: unassigned, depends_on: [x], done: {kind: manual, approver: \"person:p\"}}\n",
        )
        .unwrap();
        let idle = |n: &str| Worker {
            names: vec![n.into()],
            state: WorkerState::Idle,
        };
        let mut i = at(T0);
        i.workers = vec![idle("b"), idle("a")];
        let p0 = reconcile(&g, &State::default(), &i);
        i.now = T0 + 11 * M;
        let p1 = reconcile(&g, &p0.state, &i);
        // Both idle and never handed anything: by name.
        assert_eq!(p1.state.nodes["x"].owner.as_deref(), Some("session:a"));
        assert_eq!(kinds(&p1), ["reassign"]);
        // Nobody live: raised at once.
        let mut j = at(T0 + 11 * M);
        j.workers.clear();
        assert_eq!(kinds(&reconcile(&g, &p0.state, &j)), ["raise"]);
    }

    #[test]
    fn suggestions_follow_the_critical_path() {
        let g = WorkGraph::parse(
            "schema_version: 1\nprogram: p\nnodes:\n  - {id: short, owner: \"session:s\", expect: 30m, done: {kind: pr_merged, pr: \"acme/app#1\"}}\n  - {id: long, owner: \"session:s\", expect: 5h, done: {kind: pr_merged, pr: \"acme/app#2\"}}\n  - {id: end, owner: unassigned, depends_on: [short, long], done: {kind: manual, approver: \"person:p\"}}\n",
        )
        .unwrap();
        let mut i = at(T0);
        for id in ["short", "long"] {
            i.checks.insert(
                id.into(),
                Check {
                    verdict: Verdict::NotDone,
                    mergeable: true,
                    ..Check::default()
                },
            );
        }
        let p = reconcile(&g, &State::default(), &i);
        assert_eq!(
            p.status.suggestions,
            [
                "long: queue acme/app#2 for merge: green and approved",
                "short: queue acme/app#1 for merge: green and approved"
            ]
        );
    }

    #[test]
    fn discovery_adds_a_marked_node_for_an_unnamed_pr() {
        let g = graph("");
        let g = WorkGraph {
            defaults: super::super::Defaults {
                discover: true,
                ..g.defaults.clone()
            },
            ..g
        };
        let p0 = reconcile(&g, &State::default(), &at(T0));
        let mut i = at(T0 + 5 * M);
        let mut a = art("fix", T0 + 4 * M, ArtifactKind::Pr, "w0");
        a.1[0].refs = vec!["acme/app#7".into(), "acme/lib#3".into()];
        i.artifacts.extend([a]);
        let p1 = reconcile(&g, &p0.state, &i);
        assert_eq!(p1.state.discovered.len(), 1);
        assert_eq!(p1.state.discovered[0].id, "fix~acme/lib#3");
        assert!(render(&p1.status).contains("discovered: acme/lib#3 (from fix, session:w0)"));
    }

    #[test]
    fn manual_nodes_are_done_only_by_an_approval() {
        let g = graph("");
        let mut st = reconcile(&g, &State::default(), &at(T0)).state;
        for id in ["fix", "soak"] {
            st.nodes.get_mut(id).unwrap().done_at = Some(T0);
        }
        let mut i = at(T0 + M);
        i.checks.insert(
            "ship".into(),
            Check {
                verdict: Verdict::Done,
                ..Check::default()
            },
        );
        assert_eq!(reconcile(&g, &st, &i).state.nodes["ship"].done_at, None);
        i.approvals.insert("ship".into(), ("ana".into(), T0 + M));
        let p = reconcile(&g, &st, &i);
        assert_eq!(p.state.nodes["ship"].evidence, "approved by ana");
    }

    #[test]
    fn render_puts_silent_first_and_marks_the_critical_path() {
        let g = graph("");
        let p0 = reconcile(&g, &State::default(), &at(T0));
        let p1 = reconcile(&g, &p0.state, &at(T0 + 31 * M));
        let text = render(&p1.status);
        let lines: Vec<&str> = text.lines().collect();
        assert!(
            lines[0].starts_with("rel (") && lines[0].contains("1 silent, 2 waiting"),
            "{text}"
        );
        assert!(
            lines[1].starts_with("drift: nothing to count; 2 waiting, 1 not verified"),
            "{text}"
        );
        assert!(lines[2].starts_with("* silent    fix"), "{text}");
        assert!(lines[2].contains("(working) rung woken"), "{text}");
        assert!(
            text.contains("critical path: fix -> soak -> ship"),
            "{text}"
        );
    }

    /// A graph with kinds: `w` a merge wait (no history, not a run), `hw` a
    /// long run whose history is the relay.
    fn kgraph(node: &str) -> WorkGraph {
        WorkGraph::parse(&format!(
            "schema_version: 1\nprogram: k\ngrants: [wake, reassign, raise]\nescalate_to: person:ana\nlanes: {{fixers: [\"session:w1\", \"session:w2\"]}}\nkinds:\n  w: {{prior: {{median: 1h, p90: 2h}}}}\n  hw: {{prior: {{median: 3h, p90: 6h}}, history: {{relay: \"hw-*\"}}}}\n  review: {{prior: {{median: 8h, p90: 2d}}, history: {{prs: {{repo: acme/app}}}}}}\nnodes:\n  - {{id: a, title: the work, owner: \"session:w0\", {node}}}\n"
        ))
        .unwrap()
    }

    fn row<'a>(p: &'a Pass, id: &str) -> &'a NodeStatus {
        p.status.nodes.iter().find(|n| n.id == id).unwrap()
    }

    #[test]
    fn staleness_is_one_after_an_artifact_and_falls_faster_late_in_a_stage() {
        let g = kgraph("kind: w, done: {kind: pr_merged, pr: \"acme/app#1\"}");
        let p0 = reconcile(&g, &State::default(), &at(T0));
        let mut i = at(T0 + 60 * M);
        i.artifacts
            .extend([art("a", T0 + 60 * M, ArtifactKind::Pr, "w0")]);
        let p1 = reconcile(&g, &p0.state, &i);
        assert_eq!(row(&p1, "a").p_silent, Some(1.0));
        assert_eq!(row(&p1, "a").kind.as_deref(), Some("w"));
        // The same hour of silence, early and late in a 4h-median stage.
        let fit = Fit::prior(4.0 * 3600.0, 8.0 * 3600.0, 2.0);
        let early = p_silent(&fit, T0, T0 + 10 * M, T0 + 70 * M);
        let late = p_silent(&fit, T0, T0 + 300 * M, T0 + 360 * M);
        assert!(early > late, "{early} vs {late}");
        assert!(early > 0.8, "{early}");
    }

    #[test]
    fn the_ladder_climbs_on_staleness_one_rung_per_pass_and_activity_resets() {
        let g = kgraph(
            "kind: w, lane: fixers, reassign: true, done: {kind: pr_merged, pr: \"acme/app#1\"}",
        );
        let p0 = reconcile(&g, &State::default(), &at(T0));
        // The wake falls due when p drops below 0.10: at the kind's P90, 2h.
        let due = row(&p0, "a").next_artifact_by.unwrap();
        assert!((due - (T0 + 120 * M)).abs() < 2 * M, "{}", due - T0);
        // 100 minutes: p is above 0.10, on track.
        let p1 = reconcile(&g, &p0.state, &at(T0 + 100 * M));
        assert_eq!(p1.actions, Vec::<Action>::new());
        assert_eq!(p1.state.nodes["a"].outcome, Outcome::OnTrack);
        assert!(row(&p1, "a").p_silent.unwrap() > 0.1);
        // 200 hours (the prior's tails are heavy): p is below every
        // threshold, but the ladder climbs one rung per pass.
        let p2 = reconcile(&g, &p1.state, &at(T0 + 12_000 * M));
        assert!(row(&p2, "a").p_silent.unwrap() < 0.005);
        assert_eq!(p2.state.nodes["a"].outcome, Outcome::Silent);
        assert_eq!(kinds(&p2), ["wake"]);
        let p3 = reconcile(&g, &p2.state, &at(T0 + 12_001 * M));
        assert_eq!(kinds(&p3), ["reassign"]);
        let p4 = reconcile(&g, &p3.state, &at(T0 + 12_002 * M));
        assert_eq!(kinds(&p4), ["raise"]);
        assert_eq!(
            reconcile(&g, &p4.state, &at(T0 + 12_003 * M)).actions,
            Vec::<Action>::new()
        );
        let mut i = at(T0 + 12_004 * M);
        i.artifacts
            .extend([art("a", T0 + 12_004 * M, ArtifactKind::Pr, "w2")]);
        let p5 = reconcile(&g, &p4.state, &i);
        assert_eq!(p5.state.nodes["a"].rung, 0);
        assert_eq!(p5.state.nodes["a"].outcome, Outcome::OnTrack);
        assert_eq!(row(&p5, "a").p_silent, Some(1.0));
    }

    #[test]
    fn the_ladder_steps_on_the_thresholds_not_on_the_timers() {
        let g = kgraph("kind: w, done: {kind: pr_merged, pr: \"acme/app#1\"}");
        let fit = WorkGraph::prior_fit(&g.kinds["w"]).unwrap();
        let t = |odds: f64| T0 + secs_of(fit.quantile(1.0 - odds));
        let p0 = reconcile(&g, &State::default(), &at(T0));
        let p1 = reconcile(&g, &p0.state, &at(t(0.10) - 60));
        assert_eq!(p1.actions, Vec::<Action>::new());
        let p2 = reconcile(&g, &p1.state, &at(t(0.10) + 60));
        assert_eq!(kinds(&p2), ["wake"]);
        // No reassignment on this node: the raise waits for 0.005.
        let p3 = reconcile(&g, &p2.state, &at(t(0.005) - 60));
        assert_eq!(p3.actions, Vec::<Action>::new());
        assert_eq!(row(&p3, "a").next_artifact_by, Some(t(0.005)));
        let p4 = reconcile(&g, &p3.state, &at(t(0.005) + 60));
        assert_eq!(kinds(&p4), ["raise"]);
    }

    #[test]
    fn a_long_run_asks_for_its_probe_before_the_stage_and_again_on_overrun() {
        let g = kgraph(
            "kind: hw, probe: {kind: relay_job_exit0, job: \"hw-probe-*\"}, done: {kind: relay_job_exit0, job: \"hw-run-*\"}",
        );
        let with = |now: i64, probe: Option<i64>, active: bool| {
            let mut i = at(now);
            i.probes.insert("a".into(), probe);
            if active {
                i.artifacts
                    .extend([art("a", now, ArtifactKind::RelayJob, "")]);
            }
            i
        };
        let p0 = reconcile(&g, &State::default(), &with(T0, None, false));
        assert_eq!(kinds(&p0), ["wake"]);
        match &p0.actions[0] {
            Action::Wake { to, text, .. } => {
                assert_eq!(to, "session:w0");
                assert!(
                    text.contains("a relay run of hw-probe-* that exits 0"),
                    "{text}"
                );
                assert!(text.contains("probe first"), "{text}");
            }
            a => panic!("{a:?}"),
        }
        assert_eq!(row(&p0, "a").probe.as_deref(), Some("needed"));
        assert!(render(&p0.status).contains(" probe needed"));
        // Asked once.
        let p1 = reconcile(&g, &p0.state, &with(T0 + 5 * M, None, false));
        assert_eq!(p1.actions, Vec::<Action>::new());
        // The probe passes.
        let p2 = reconcile(&g, &p1.state, &with(T0 + 10 * M, Some(T0 + 8 * M), false));
        assert_eq!(p2.actions, Vec::<Action>::new());
        let passed = format!("passed {}", utc_seconds(T0 + 8 * M));
        assert_eq!(row(&p2, "a").probe.as_deref(), Some(passed.as_str()));
        // Seven hours, past the P90 of 6h, still producing: ask once more.
        let p3 = reconcile(&g, &p2.state, &with(T0 + 420 * M, Some(T0 + 8 * M), true));
        assert_eq!(kinds(&p3), ["wake"]);
        match &p3.actions[0] {
            Action::Wake { text, .. } => assert!(text.contains("probe again"), "{text}"),
            a => panic!("{a:?}"),
        }
        assert_eq!(row(&p3, "a").probe.as_deref(), Some("needed"));
        let p4 = reconcile(&g, &p3.state, &with(T0 + 425 * M, Some(T0 + 8 * M), true));
        assert_eq!(p4.actions, Vec::<Action>::new());
        assert_eq!(row(&p4, "a").probe.as_deref(), Some("needed"));
        // A pass after the overrun began clears it.
        let p5 = reconcile(&g, &p4.state, &with(T0 + 430 * M, Some(T0 + 428 * M), true));
        assert_eq!(p5.actions, Vec::<Action>::new());
        let passed = format!("passed {}", utc_seconds(T0 + 428 * M));
        assert_eq!(row(&p5, "a").probe.as_deref(), Some(passed.as_str()));
    }

    #[test]
    fn a_long_wait_that_is_not_a_run_needs_no_probe() {
        let g = kgraph("kind: review, done: {kind: pr_merged, pr: \"acme/app#1\"}");
        assert_eq!(
            super::super::validate::problems(&g, ""),
            Vec::<String>::new()
        );
        let mut i = at(T0);
        i.probes.insert("a".into(), None);
        let p = reconcile(&g, &State::default(), &i);
        assert_eq!(p.actions, Vec::<Action>::new());
        assert_eq!(row(&p, "a").probe.as_deref(), Some("none"));
    }

    #[test]
    fn status_carries_the_forecast_and_render_shows_it() {
        let g = kgraph("kind: w, done: {kind: pr_merged, pr: \"acme/app#1\"}");
        let p = reconcile(&g, &State::default(), &at(T0));
        let f = p.status.forecast.expect("a program forecast");
        assert!(f.p10 < f.p50 && f.p50 < f.p90);
        assert_eq!(row(&p, "a").forecast, Some(f));
        assert_eq!(row(&p, "a").p_critical, Some(1.0));
        assert_eq!(p.status.kinds["w"].n, 0);
        assert!((p.status.kinds["w"].p50 - 3600).abs() < 36);
        let text = render(&p.status);
        assert!(
            text.lines()
                .nth(1)
                .unwrap()
                .starts_with("forecast: finish "),
            "{text}"
        );
        assert!(text.contains(" p 1.0 "), "{text}");
        assert!(
            text.contains(&format!("finish {} … ", utc_seconds(f.p10))),
            "{text}"
        );
        assert!(!text.contains(" eta "), "{text}");
        // Without kinds, no forecast.
        assert_eq!(
            reconcile(&graph(""), &State::default(), &at(T0))
                .status
                .forecast,
            None
        );
    }

    #[test]
    fn the_graphs_own_finished_nodes_are_history() {
        let g = WorkGraph::parse(
            "schema_version: 1\nprogram: k\nkinds:\n  w: {prior: {median: 1h, p90: 2h}}\nnodes:\n  - {id: a, owner: unassigned, done: {kind: manual, approver: \"person:p\"}}\n  - {id: b, owner: unassigned, kind: w, depends_on: [a], done: {kind: manual, approver: \"person:p\"}}\n",
        )
        .unwrap();
        let mut st = reconcile(&g, &State::default(), &at(T0)).state;
        st.nodes.get_mut("a").unwrap().done_at = Some(T0 + M);
        st.nodes.get_mut("b").unwrap().ready_since = Some(T0 + M);
        st.nodes.get_mut("b").unwrap().done_at = Some(T0 + 301 * M);
        let p = reconcile(&g, &st, &at(T0 + 302 * M));
        assert_eq!(p.status.kinds["w"].n, 1);
        assert!(p.status.kinds["w"].p50 > 3600);
        let mut i = at(T0 + 302 * M);
        i.history.insert("w".into(), vec![3600.0; 5]);
        assert_eq!(reconcile(&g, &st, &i).status.kinds["w"].n, 6);
    }

    #[test]
    fn an_open_node_grows_surprise_and_a_finished_one_is_scored_by_its_duration() {
        // Manual predicates are always read, so the node counts.
        let g = WorkGraph::parse(
            "schema_version: 1\nprogram: k\nkinds:\n  w: {prior: {median: 1h, p90: 2h}}\nnodes:\n  - {id: a, owner: \"person:p\", kind: w, done: {kind: manual, approver: \"person:p\"}}\n",
        )
        .unwrap();
        let st = reconcile(&g, &State::default(), &at(T0)).state;
        let early = reconcile(&g, &st, &at(T0 + 10 * M));
        let late = reconcile(&g, &st, &at(T0 + 600 * M));
        let (soon, long) = (
            row(&early, "a").surprise.clone().unwrap(),
            row(&late, "a").surprise.clone().unwrap(),
        );
        assert!(soon.bits < 1.0 && long.bits > 6.0, "{soon:?} {long:?}");
        // No samples yet: the kind is not calibrated.
        assert!(long.provisional);
        let d = late.status.drift.clone().unwrap();
        assert_eq!(d.ledger.counted, 1);
        assert!(d.ledger.balances());
        assert!((d.bits - long.bits).abs() < 1e-9);
        assert_eq!(d.top, vec!["a"]);
        let text = render(&late.status);
        assert!(
            text.contains("bits per node over 1 counted (1 provisional)"),
            "{text}"
        );
        assert!(text.contains(" a "), "{text}");
        assert!(text.contains("[provisional]"), "{text}");
        assert!(!render(&early.status).contains("[provisional]"));

        // Finished well past its P90: scored by the duration, less the
        // calibrated expectation.
        let mut done = late.state.clone();
        let run = done.nodes.get_mut("a").unwrap();
        run.ready_since = Some(T0 + M);
        run.done_at = Some(T0 + 301 * M);
        run.outcome = Outcome::Done;
        let fin = reconcile(&g, &done, &at(T0 + 302 * M));
        let slow = row(&fin, "a").surprise.clone().unwrap();
        assert_eq!(slow.class, Class::Slow);
        assert!((slow.excess - (slow.bits - surprise::calibrated_bits())).abs() < 1e-12);
        // Past the window it is no longer counted.
        let gone = reconcile(&g, &done, &at(T0 + 301 * M + surprise::WINDOW_SECS + 1));
        let d = gone.status.drift.unwrap();
        assert_eq!((d.ledger.counted, d.ledger.done_before_window), (0, 1));
    }

    #[test]
    fn an_unowned_open_node_scores_the_reassign_threshold() {
        let g = WorkGraph::parse(
            "schema_version: 1\nprogram: k\nescalate_to: person:ana\nnodes:\n  - {id: a, owner: unassigned, done: {kind: manual, approver: \"person:p\"}}\n",
        )
        .unwrap();
        let p = reconcile(&g, &State::default(), &at(T0));
        let s = row(&p, "a").surprise.clone().unwrap();
        assert_eq!(s.class, Class::Unowned);
        assert!((s.bits - surprise::bits(0.02)).abs() < 1e-12);
        assert!(!s.provisional);
    }

    #[test]
    fn an_open_node_whose_owner_is_down_scores_the_reassign_threshold() {
        let g = WorkGraph::parse(
            "schema_version: 1\nprogram: k\nescalate_to: person:ana\nnodes:\n  - {id: a, owner: \"session:w1\", done: {kind: manual, approver: \"person:p\"}}\n",
        )
        .unwrap();
        let mut i = at(T0);
        i.workers = vec![Worker {
            names: vec!["w1".into()],
            state: WorkerState::Down,
        }];
        let p = reconcile(&g, &State::default(), &i);
        let s = row(&p, "a").surprise.clone().unwrap();
        assert_eq!(s.class, Class::OwnerDown);
        assert!((s.bits - surprise::bits(0.02)).abs() < 1e-12);
        i.workers[0].state = WorkerState::Idle;
        let p = reconcile(&g, &State::default(), &i);
        assert!(row(&p, "a").surprise.is_none());
    }

    #[test]
    fn a_down_lead_counts_once_at_the_raise_bits_and_raises_one_card() {
        let g = WorkGraph::parse(
            "schema_version: 1\nprogram: k\nescalate_to: person:ana\nlead: \"session:boss\"\ngrants: [wake, reassign, raise]\nnodes:\n  - {id: a, owner: \"session:w1\", done: {kind: manual, approver: \"person:p\"}}\n",
        )
        .unwrap();
        assert!(
            !crate::validate::problems(&g, "")
                .iter()
                .any(|e| e.contains("lead"))
        );
        let worker = |name: &str, state| Worker {
            names: vec![name.into()],
            state,
        };
        let mut i = at(T0);
        i.workers = vec![
            worker("w1", WorkerState::Working),
            worker("boss", WorkerState::Down),
        ];
        let p0 = reconcile(&g, &State::default(), &i);
        let raises: Vec<&Action> = p0
            .actions
            .iter()
            .filter(|a| matches!(a, Action::Raise { .. }))
            .collect();
        assert_eq!(raises.len(), 1);
        assert!(matches!(raises[0], Action::Raise { node, route, .. }
            if node == "lead:boss" && route == "person:ana"));
        assert_eq!(p0.state.lead_down_since, Some(T0));
        let d = p0.status.drift.clone().unwrap();
        assert_eq!(d.ledger.lead, 1);
        assert!(d.ledger.balances(), "{:?}", d.ledger);
        assert_eq!(d.by_class[&Class::LeadDown].n, 1);
        assert_eq!(d.top[0], "lead:boss");
        let diffs = surprise::differences(&p0.status, &d);
        assert_eq!(diffs[0].id, "lead:boss");
        assert!((diffs[0].surprise.bits - surprise::bits(0.005)).abs() < 1e-12);
        let text = surprise::explain(&p0.status, "lead:boss").unwrap();
        assert!(text.contains("never typed into a shell"), "{text}");
        // Still down: no second card.
        i.now = T0 + 10 * M;
        let p1 = reconcile(&g, &p0.state, &i);
        assert!(!p1.actions.iter().any(|a| matches!(a, Action::Raise { .. })));
        assert_eq!(p1.status.lead.as_ref().unwrap().down_since, Some(T0));
        // Live again: cleared, nothing counted.
        i.workers[1].state = WorkerState::Working;
        let p2 = reconcile(&g, &p1.state, &i);
        assert_eq!(p2.state.lead_down_since, None);
        assert!(!p2.state.lead_raised);
        assert_eq!(p2.status.drift.as_ref().unwrap().ledger.lead, 0);
        // Missing from this host's view: not counted.
        i.workers.truncate(1);
        let p3 = reconcile(&g, &p2.state, &i);
        let l = p3.status.lead.clone().unwrap();
        assert!(l.state.is_none() && l.surprise.is_none());
    }

    #[test]
    fn red_twice_and_an_unprobed_pin_order_the_owner_once_per_red_head() {
        use crate::actual::{HeadRun, PinMove};
        let h1 = "7594ff2cedbab75f8b223a8945f0b89898f61cfc";
        let h2 = "88209b2ea5a1aa039a4025e765faceb7c429006b";
        let h3 = "c633d1f68d5fc5bdd42168afb61453fb9fddeb9f";
        let hr = |sha: &str| HeadRun {
            sha: sha.into(),
            at: 0,
            failed: vec!["ci".into()],
        };
        let orders = |p: &Pass| -> Vec<(String, String, String)> {
            p.actions
                .iter()
                .filter_map(|a| match a {
                    Action::Order {
                        to, text, remedy, ..
                    } => Some((to.clone(), text.clone(), remedy.clone())),
                    _ => None,
                })
                .collect()
        };
        let g = kgraph("done: {kind: pr_merged, pr: \"acme/app#1\"}");
        let mut i = at(T0);
        i.checks.insert(
            "a".into(),
            Check {
                verdict: Verdict::NotDone,
                ..Check::default()
            },
        );
        i.prs.insert(
            "a".into(),
            PrFacts {
                pr: "acme/app#1".into(),
                state: "OPEN".into(),
                head: h2.into(),
                base: "main".into(),
                heads: vec![hr(h1), hr(h2)],
                pins: vec![PinMove {
                    path: "goatcore.ref".into(),
                    to: h1.into(),
                }],
                ..PrFacts::default()
            },
        );
        let p0 = reconcile(&g, &State::default(), &i);
        let o = orders(&p0);
        assert_eq!(o.len(), 1, "{:?}", p0.actions);
        assert_eq!(o[0].0, "session:w0");
        assert_eq!(o[0].2, format!("red_twice+refresh_unprobed@{h2}"));
        assert!(
            o[0].1.contains(
                "No push until every required check has run locally, together, on a merge with main"
            ),
            "{}",
            o[0].1
        );
        assert!(
            o[0].1.contains("security checks at the target ref"),
            "{}",
            o[0].1
        );
        // The same red head: no second order.
        i.now = T0 + M;
        let p1 = reconcile(&g, &p0.state, &i);
        assert!(orders(&p1).is_empty(), "{:?}", p1.actions);
        // A new red head: a new order.
        let pr = i.prs.get_mut("a").unwrap();
        pr.heads.push(hr(h3));
        pr.head = h3.into();
        let p2 = reconcile(&g, &p1.state, &i);
        assert_eq!(orders(&p2)[0].2, format!("red_twice+refresh_unprobed@{h3}"));
        // Without the wake grant: a suggestion, and nothing remembered.
        let g = WorkGraph {
            grants: vec![],
            ..g
        };
        let p3 = reconcile(&g, &State::default(), &i);
        assert!(orders(&p3).is_empty(), "{:?}", p3.actions);
        assert!(p3.state.nodes["a"].remedy.is_none());
        assert!(
            p3.status
                .suggestions
                .iter()
                .any(|s| s.contains("needs the wake grant")),
            "{:?}",
            p3.status.suggestions
        );
    }

    #[test]
    fn a_done_claim_the_predicate_does_not_bear_out_is_claimed_not_verified() {
        use crate::actual::StageClaim;
        let graph = WorkGraph::parse(
            "schema_version: 1\nprogram: k\nnodes:\n  - {id: a, owner: \"session:w1\", done: {kind: manual, approver: \"person:p\"}}\n",
        )
        .unwrap();
        let claim = |stage: &str| StageClaim {
            node: "a".into(),
            claim: "stage".into(),
            stage: stage.into(),
            at: T0,
            by: "session:w1".into(),
            read: "foremain dag claim".into(),
            head: String::new(),
        };
        let mut inputs = at(T0 + M);
        // A stage the pass does not check: shown, not scored.
        inputs.claims.insert("a".into(), claim("review"));
        let plan = reconcile(&graph, &State::default(), &inputs);
        assert_eq!(row(&plan, "a").claim.clone().unwrap().verified, None);
        assert!(row(&plan, "a").surprise.is_none());
        // `done` while the predicate is read as not holding: the reassign
        // bits.
        inputs.claims.insert("a".into(), claim("done"));
        inputs.checks.insert(
            "a".into(),
            Check {
                verdict: Verdict::NotDone,
                ..Check::default()
            },
        );
        let plan = reconcile(&graph, &State::default(), &inputs);
        assert_eq!(row(&plan, "a").claim.clone().unwrap().verified, Some(false));
        let sur = row(&plan, "a").surprise.clone().unwrap();
        assert_eq!(sur.class, Class::ClaimedNotVerified);
        assert!((sur.bits - surprise::bits(0.02)).abs() < 1e-12);
        let text = surprise::explain(&plan.status, "a").unwrap();
        assert!(
            text.contains("claim:  stage done") && text.contains("card to the claimant"),
            "{text}"
        );
        // Once the predicate holds the claim is borne out and nothing is
        // counted.
        inputs.approvals.insert("a".into(), ("person:p".into(), T0));
        let plan = reconcile(&graph, &State::default(), &inputs);
        assert_eq!(row(&plan, "a").claim.clone().unwrap().verified, Some(true));
        assert!(
            row(&plan, "a")
                .surprise
                .as_ref()
                .is_none_or(|s| s.class != Class::ClaimedNotVerified)
        );
    }

    #[test]
    fn queued_and_merged_claims_are_checked_against_the_pull_request() {
        use crate::actual::{PrFacts, StageClaim};
        let c = StageClaim {
            node: "a".into(),
            claim: "stage".into(),
            stage: "merged".into(),
            ..StageClaim::default()
        };
        let pr = |state: &str| PrFacts {
            state: state.into(),
            ..PrFacts::default()
        };
        assert_eq!(c.verified(Some(false), Some(&pr("OPEN"))), Some(false));
        assert_eq!(c.verified(Some(false), Some(&pr("MERGED"))), Some(true));
        assert_eq!(c.verified(Some(true), None), None);
        let q = StageClaim {
            stage: "queued".into(),
            ..c
        };
        assert_eq!(q.verified(Some(false), Some(&pr("OPEN"))), Some(false));
        let queued = PrFacts {
            queue: Some(crate::actual::QueueEntry {
                position: 1,
                state: "QUEUED".into(),
                at: T0,
            }),
            ..pr("OPEN")
        };
        assert_eq!(q.verified(Some(false), Some(&queued)), Some(true));
        assert_eq!(q.verified(Some(true), Some(&pr("MERGED"))), Some(true));
    }

    #[test]
    fn a_failed_or_inexact_read_leaves_a_claim_unknown_never_false() {
        use crate::actual::{PrFacts, StageClaim};
        let head = "88209b2c4d5e6f708192a3b4c5d6e7f8091a2b3c";
        let green = StageClaim {
            node: "a".into(),
            claim: "stage".into(),
            stage: "green".into(),
            head: "88209b2".into(),
            ..StageClaim::default()
        };
        let ok = PrFacts {
            state: "OPEN".into(),
            head: head.into(),
            required: Some(vec!["test".into()]),
            ..PrFacts::default()
        };
        // A short sha names the head by prefix.
        assert_eq!(green.verified(None, Some(&ok)), Some(true));
        let other = StageClaim {
            head: "deadbee".into(),
            ..green.clone()
        };
        assert_eq!(other.verified(None, Some(&ok)), Some(false));
        // Required checks unreadable: unknown.
        let no_req = PrFacts {
            required: None,
            required_error: "rulesets: 404; branch protection: 404".into(),
            ..ok.clone()
        };
        assert_eq!(green.verified(None, Some(&no_req)), None);
        // Checks at the head unreadable: unknown, unless a run showed a
        // required check failed.
        let no_checks = PrFacts {
            checks_error: "gh pr checks: forbidden".into(),
            ..ok.clone()
        };
        assert_eq!(green.verified(None, Some(&no_checks)), None);
        let red_run = PrFacts {
            failed: vec!["test".into()],
            ..no_checks.clone()
        };
        assert_eq!(green.verified(None, Some(&red_run)), Some(false));
        // The merge queue unreadable: a queued claim is unknown.
        let queued = StageClaim {
            stage: "queued".into(),
            ..green.clone()
        };
        let no_queue = PrFacts {
            queue_error: "graphql: budget spent".into(),
            ..ok.clone()
        };
        assert_eq!(queued.verified(None, Some(&no_queue)), None);
        // The pull request unreadable: every claim on it is unknown.
        let gone = PrFacts {
            error: "acme/app#7: not found or no access".into(),
            ..PrFacts::default()
        };
        assert_eq!(green.verified(None, Some(&gone)), None);
        assert_eq!(queued.verified(None, Some(&gone)), None);
        // A done claim on a predicate not read this pass: unknown.
        let done = StageClaim {
            stage: "done".into(),
            ..green
        };
        assert_eq!(done.verified(None, None), None);
        assert_eq!(done.verified(Some(false), None), Some(false));
    }

    #[test]
    fn each_reviewers_own_latest_pass_is_checked() {
        use crate::actual::{Finding, PrFacts, Verdict, Word};
        let h1 = "1".repeat(40);
        let h2 = "2".repeat(40);
        let v = |by: &str, word: Word, sha: &str, at: i64| Verdict {
            by: by.into(),
            word,
            sha: sha.into(),
            at,
        };
        let p = PrFacts {
            state: "OPEN".into(),
            head: h2.clone(),
            verdicts: vec![v("a", Word::Pass, &h1, 1), v("b", Word::Block, &h2, 2)],
            ..PrFacts::default()
        };
        let f = p.findings();
        assert!(
            f.iter().any(
                |x| matches!(x, Finding::ReadyButRed(t) if t.starts_with("a PASS at 1111111111"))
            ),
            "{f:?}"
        );
        let gone = PrFacts {
            error: "x".into(),
            ..p
        };
        assert_eq!(gone.findings(), Vec::<Finding>::new());
    }

    #[test]
    fn a_released_claim_is_checked_by_the_release_predicate_even_after_done() {
        use crate::actual::StageClaim;
        let graph = WorkGraph::parse(
            "schema_version: 1\nprogram: k\nnodes:\n  - {id: a, owner: \"session:w1\", done: {kind: manual, approver: \"person:p\"}, release: {kind: tag_exists, repo: acme/app, tag: v1}}\n",
        )
        .unwrap();
        assert_eq!(crate::validate::problems(&graph, ""), Vec::<String>::new());
        let mut inputs = at(T0 + M);
        inputs.approvals.insert("a".into(), ("person:p".into(), T0));
        inputs.claims.insert(
            "a".into(),
            StageClaim {
                node: "a".into(),
                claim: "stage".into(),
                stage: "released".into(),
                at: T0,
                by: "session:w1".into(),
                read: "foremain dag claim".into(),
                head: String::new(),
            },
        );
        // Not read: shown, not checked.
        let plan = reconcile(&graph, &State::default(), &inputs);
        assert_eq!(row(&plan, "a").claim.clone().unwrap().verified, None);
        // The tag is missing: claimed_not_verified on a done node.
        let check = |verdict| Check {
            verdict,
            ..Check::default()
        };
        inputs
            .stage_checks
            .insert("a".into(), check(Verdict::NotDone));
        let plan = reconcile(&graph, &State::default(), &inputs);
        assert_eq!(row(&plan, "a").outcome, Outcome::Done);
        assert_eq!(row(&plan, "a").claim.clone().unwrap().verified, Some(false));
        assert_eq!(
            row(&plan, "a").surprise.clone().unwrap().class,
            Class::ClaimedNotVerified
        );
        // The tag exists: borne out.
        inputs.stage_checks.insert("a".into(), check(Verdict::Done));
        let plan = reconcile(&graph, &State::default(), &inputs);
        assert_eq!(row(&plan, "a").claim.clone().unwrap().verified, Some(true));
    }

    #[test]
    fn a_manual_release_predicate_is_refused() {
        let g = WorkGraph::parse(
            "schema_version: 1\nprogram: k\nnodes:\n  - {id: a, owner: \"session:w1\", done: {kind: manual, approver: \"person:p\"}, deploy: {kind: manual, approver: \"person:p\"}}\n",
        )
        .unwrap();
        let errs = crate::validate::problems(&g, "");
        assert!(
            errs.iter()
                .any(|e| e.contains("release or deploy predicate")),
            "{errs:?}"
        );
    }

    #[test]
    fn a_green_claim_at_a_head_that_moved_or_failed_is_ready_but_red() {
        use crate::actual::{PrFacts, StageClaim};
        let graph = WorkGraph::parse(
            "schema_version: 1\nprogram: k\nnodes:\n  - {id: a, owner: \"session:w1\", done: {kind: pr_merged, pr: \"acme/app#7\"}}\n",
        )
        .unwrap();
        let mut inputs = at(T0 + M);
        inputs.claims.insert(
            "a".into(),
            StageClaim {
                node: "a".into(),
                claim: "stage".into(),
                stage: "green".into(),
                at: T0,
                by: "session:w1".into(),
                read: "bus 01J".into(),
                head: "h1".into(),
            },
        );
        let pr = |head: &str, failed: &[&str]| PrFacts {
            pr: "acme/app#7".into(),
            state: "OPEN".into(),
            head: head.into(),
            required: Some(vec!["ci".into()]),
            failed: failed.iter().map(|s| (*s).to_owned()).collect(),
            ..PrFacts::default()
        };
        for facts in [pr("h2", &[]), pr("h1", &["ci"])] {
            inputs.prs.insert("a".into(), facts);
            let plan = reconcile(&graph, &State::default(), &inputs);
            assert_eq!(row(&plan, "a").claim.clone().unwrap().verified, Some(false));
            assert_eq!(
                row(&plan, "a").surprise.clone().unwrap().class,
                Class::ReadyButRed
            );
        }
        inputs.prs.insert("a".into(), pr("h1", &[]));
        let plan = reconcile(&graph, &State::default(), &inputs);
        assert_eq!(row(&plan, "a").claim.clone().unwrap().verified, Some(true));
        assert!(row(&plan, "a").surprise.is_none());
    }

    #[test]
    fn an_order_or_claim_for_a_node_the_graph_lacks_is_untracked_once() {
        use crate::actual::{Order, StageClaim};
        let graph = WorkGraph::parse(
            "schema_version: 1\nprogram: k\nnodes:\n  - {id: a, owner: \"session:w1\", done: {kind: manual, approver: \"person:p\"}}\n",
        )
        .unwrap();
        let mut inputs = at(T0 + M);
        inputs.orders.insert(
            "gone".into(),
            Order {
                node: "gone".into(),
                claim: "order".into(),
                to: "session:w1".into(),
                at: T0,
                by: "person:ana".into(),
                text: "do gone".into(),
                delivery: "typed into w1".into(),
                remedy: None,
            },
        );
        inputs.claims.insert(
            "gone".into(),
            StageClaim {
                node: "gone".into(),
                claim: "stage".into(),
                stage: "done".into(),
                at: T0 + 1,
                by: "session:w1".into(),
                read: "foremain dag claim".into(),
                head: String::new(),
            },
        );
        // A claim for a node the graph has is not untracked.
        inputs.claims.insert(
            "a".into(),
            StageClaim {
                node: "a".into(),
                claim: "stage".into(),
                stage: "review".into(),
                ..StageClaim::default()
            },
        );
        let plan = reconcile(&graph, &State::default(), &inputs);
        let u = &plan.status.untracked;
        assert_eq!(u.len(), 1, "{u:?}");
        assert_eq!((u[0].node.as_str(), u[0].what.as_str()), ("gone", "claim"));
        assert_eq!(u[0].surprise.class, Class::UntrackedOrder);
        assert!((u[0].surprise.bits - surprise::bits(0.10)).abs() < 1e-12);
        let d = plan.status.drift.clone().unwrap();
        assert_eq!(d.ledger.untracked, 1);
        assert!(d.ledger.balances(), "{:?}", d.ledger);
        assert_eq!(d.by_class[&Class::UntrackedOrder].n, 1);
        assert!(d.top.contains(&"untracked:gone".to_owned()), "{:?}", d.top);
        let diffs = surprise::differences(&plan.status, &d);
        assert!(diffs.iter().any(|x| x.id == "untracked:gone"), "{diffs:?}");
        let text = surprise::explain(&plan.status, "untracked:gone").unwrap();
        assert!(text.contains("k has no node gone"), "{text}");
        assert!(
            plan.status
                .suggestions
                .iter()
                .any(|s| s.starts_with("untracked:gone: the claim from session:w1")),
            "{:?}",
            plan.status.suggestions
        );
        // An order alone, with no claim after it, is untracked as the order.
        inputs.claims.remove("gone");
        let plan = reconcile(&graph, &State::default(), &inputs);
        let u = &plan.status.untracked;
        assert_eq!(u.len(), 1, "{u:?}");
        assert_eq!(
            (u[0].node.as_str(), u[0].what.as_str(), u[0].by.as_str()),
            ("gone", "order", "person:ana")
        );
        assert_eq!(u[0].surprise.class, Class::UntrackedOrder);
    }

    #[test]
    fn a_lead_that_is_not_a_session_is_refused() {
        let g = WorkGraph::parse(
            "schema_version: 1\nprogram: k\nlead: \"person:ana\"\nnodes:\n  - {id: a, owner: \"session:w1\", done: {kind: manual, approver: \"person:p\"}}\n",
        )
        .unwrap();
        let errs = crate::validate::problems(&g, "");
        assert!(errs.iter().any(|e| e.contains("lead")), "{errs:?}");
    }

    #[test]
    fn an_unacked_order_is_delivered_again_once_then_raised_once() {
        use crate::actual::Order;
        let g = WorkGraph::parse(
            "schema_version: 1\nprogram: k\nescalate_to: person:ana\ngrants: [wake, raise]\ndefaults: {ack_within: 2m, quiet: 3h}\nnodes:\n  - {id: a, owner: \"session:w1\", done: {kind: manual, approver: \"person:p\"}}\n",
        )
        .unwrap();
        let order = Order {
            node: "a".into(),
            claim: "order".into(),
            to: "session:w1".into(),
            at: T0,
            by: "person:ana".into(),
            text: "[dag k] Order for a. Acknowledge by naming a on the bus.".into(),
            delivery: "typed into w1".into(),
            remedy: None,
        };
        let orders_and_raises = |p: &Pass| -> Vec<Action> {
            p.actions
                .iter()
                .filter(|a| matches!(a, Action::Order { .. } | Action::Raise { .. }))
                .cloned()
                .collect()
        };
        let p0 = reconcile(&g, &State::default(), &at(T0));
        let mut i = at(T0 + 3 * M);
        i.orders.insert("a".into(), order.clone());
        let p1 = reconcile(&g, &p0.state, &i);
        let acts = orders_and_raises(&p1);
        match &acts[..] {
            [
                Action::Order {
                    to, text, remedy, ..
                },
            ] => {
                assert_eq!(to, "session:w1");
                assert_eq!(remedy, &format!("redeliver@{T0}"));
                assert!(
                    text.contains("delivered again: [dag k] Order for a"),
                    "{text}"
                );
            }
            a => panic!("{a:?}"),
        }
        // The same order again: nothing more.
        assert_eq!(
            orders_and_raises(&reconcile(&g, &p1.state, &i)),
            Vec::<Action>::new()
        );
        // The re-delivery, recorded, goes unacknowledged too: one raise.
        let again = Order {
            at: T0 + 3 * M,
            remedy: Some(format!("redeliver@{T0}")),
            ..order.clone()
        };
        i.orders.insert("a".into(), again);
        i.now = T0 + 6 * M;
        let p2 = reconcile(&g, &p1.state, &i);
        match &orders_and_raises(&p2)[..] {
            [Action::Raise { route, why, .. }] => {
                assert_eq!(route, "person:ana");
                assert!(why.contains("again at"), "{why}");
            }
            a => panic!("{a:?}"),
        }
        assert_eq!(
            orders_and_raises(&reconcile(&g, &p2.state, &i)),
            Vec::<Action>::new()
        );
        // An artifact for the node acknowledges it: nothing at all.
        let mut j = at(T0 + 3 * M);
        j.orders.insert("a".into(), order.clone());
        j.artifacts
            .extend([art("a", T0 + M, ArtifactKind::Bus, "w1")]);
        assert_eq!(
            orders_and_raises(&reconcile(&g, &p0.state, &j)),
            Vec::<Action>::new()
        );
        // Without the grants: suggestions.
        let g = WorkGraph {
            grants: vec![],
            ..g
        };
        let p = reconcile(&g, &p0.state, &at(T0 + 3 * M));
        assert_eq!(orders_and_raises(&p), Vec::<Action>::new());
        let mut i = at(T0 + 3 * M);
        i.orders.insert("a".into(), order);
        let p = reconcile(&g, &p0.state, &i);
        assert!(
            p.status
                .suggestions
                .iter()
                .any(|s| s.contains("re-deliver the order to session:w1: needs the wake grant")),
            "{:?}",
            p.status.suggestions
        );
    }

    #[test]
    fn a_delivered_order_with_no_artifact_within_ack_within_is_unacked() {
        use crate::actual::Order;
        let graph = WorkGraph::parse(
            "schema_version: 1\nprogram: k\nescalate_to: person:ana\ndefaults: {ack_within: 2m}\nnodes:\n  - {id: a, owner: \"session:w1\", done: {kind: manual, approver: \"person:p\"}}\n",
        )
        .unwrap();
        let order = Order {
            node: "a".into(),
            claim: "order".into(),
            to: "session:w1".into(),
            at: T0,
            by: "person:ana".into(),
            text: "do a".into(),
            delivery: "typed into w1".into(),
            remedy: None,
        };
        let mut inputs = at(T0 + M);
        inputs.orders.insert("a".into(), order.clone());
        // Within ack_within: waiting.
        let plan = reconcile(&graph, &State::default(), &inputs);
        let ord = row(&plan, "a").order.clone().unwrap();
        assert!(!ord.unacked);
        assert!(row(&plan, "a").surprise.is_none());
        // Past it with nothing for the node: order_unacked at the wake bits.
        inputs.now = T0 + 3 * M;
        let plan = reconcile(&graph, &State::default(), &inputs);
        let sur = row(&plan, "a").surprise.clone().unwrap();
        assert_eq!(sur.class, Class::OrderUnacked);
        assert!((sur.bits - surprise::bits(0.10)).abs() < 1e-12);
        let text = surprise::explain(&plan.status, "a").unwrap();
        assert!(text.contains("order:  to session:w1"), "{text}");
        assert!(
            text.contains("not acknowledged; remedy: re-deliver once"),
            "{text}"
        );
        // An artifact for the node after delivery acknowledges it.
        inputs.artifacts.insert(
            "a".into(),
            vec![Artifact {
                at: T0 + 2 * M,
                kind: ArtifactKind::Bus,
                by: "w1".into(),
                what: "on a".into(),
                refs: vec![],
            }],
        );
        let plan = reconcile(&graph, &State::default(), &inputs);
        assert_eq!(
            row(&plan, "a").order.clone().unwrap().acked_at,
            Some(T0 + 2 * M)
        );
        assert!(row(&plan, "a").surprise.is_none());
        // A failed delivery is not an unacknowledged order: the remedy did
        // not take, so it moves to a card.
        inputs.artifacts.clear();
        inputs.orders.get_mut("a").unwrap().delivery = "failed: no such session".into();
        let plan = reconcile(&graph, &State::default(), &inputs);
        assert!(row(&plan, "a").surprise.is_none());
        assert!(
            plan.actions
                .iter()
                .any(|a| matches!(a, Action::Raise { title, .. }
                if title.contains("order not delivered"))),
            "{:?}",
            plan.actions
        );
    }

    #[test]
    fn a_failed_order_delivery_raises_one_card() {
        use crate::actual::Order;
        let g = WorkGraph::parse(
            "schema_version: 1\nprogram: k\nescalate_to: person:ana\ngrants: [wake, raise]\ndefaults: {ack_within: 2m}\nnodes:\n  - {id: a, owner: \"session:w1\", done: {kind: manual, approver: \"person:p\"}}\n",
        )
        .unwrap();
        let mut i = at(T0 + M);
        i.orders.insert(
            "a".into(),
            Order {
                node: "a".into(),
                claim: "order".into(),
                to: "session:w1".into(),
                at: T0,
                by: "dag".into(),
                text: "fix the red head".into(),
                delivery: "failed: no such session".into(),
                remedy: Some(format!("red_twice@{}", "1".repeat(40))),
            },
        );
        let raises = |p: &Pass| -> Vec<Action> {
            p.actions
                .iter()
                .filter(|a| matches!(a, Action::Raise { .. } | Action::Order { .. }))
                .cloned()
                .collect()
        };
        let p1 = reconcile(&g, &State::default(), &i);
        match &raises(&p1)[..] {
            [Action::Raise { route, why, .. }] => {
                assert_eq!(route, "person:ana");
                assert!(why.contains("failed: no such session"), "{why}");
            }
            a => panic!("{a:?}"),
        }
        // Raised once per order, however many passes follow.
        i.now = T0 + 10 * M;
        assert_eq!(raises(&reconcile(&g, &p1.state, &i)), Vec::<Action>::new());
    }

    #[test]
    fn calibration_is_reported_per_kind() {
        let g = kgraph("kind: w, done: {kind: pr_merged, pr: \"acme/app#1\"}");
        let mut i = at(T0);
        i.history.insert("w".into(), vec![3600.0; 12]);
        let p = reconcile(&g, &State::default(), &i);
        let c = p.status.kinds["w"].calibration.clone().unwrap();
        assert!(c.coverage.is_some() && c.sharpness >= 1.0);
    }

    #[test]
    fn a_pull_request_opened_before_the_first_pass_sets_the_start() {
        let g = kgraph("kind: w, done: {kind: pr_merged, pr: \"acme/app#1\"}");
        let mut i = at(T0);
        i.checks.insert(
            "a".into(),
            Check {
                verdict: Verdict::NotDone,
                ..Check::default()
            },
        );
        let fresh = reconcile(&g, &State::default(), &i);
        assert!(row(&fresh, "a").surprise.clone().unwrap().bits < 0.1);
        i.prs.insert(
            "a".into(),
            PrFacts {
                pr: "acme/app#1".into(),
                state: "OPEN".into(),
                opened_at: T0 - 600 * M,
                ..PrFacts::default()
            },
        );
        let old = reconcile(&g, &State::default(), &i);
        let s = row(&old, "a").surprise.clone().unwrap();
        assert!(s.bits > 6.0, "{s:?}");
        assert_eq!(row(&old, "a").pr.as_ref().unwrap().opened_at, T0 - 600 * M);
    }

    #[test]
    fn a_pass_on_a_stale_head_and_a_merge_without_a_pass_are_differences() {
        use crate::actual::{Verdict as V, Word};
        let h1 = "7594ff2cedbab75f8b223a8945f0b89898f61cfc";
        let h2 = "88209b2ea5a1aa039a4025e765faceb7c429006b";
        let g = kgraph("done: {kind: pr_merged, pr: \"acme/app#1\"}");
        let mut i = at(T0);
        i.checks.insert(
            "a".into(),
            Check {
                verdict: Verdict::NotDone,
                ..Check::default()
            },
        );
        i.prs.insert(
            "a".into(),
            PrFacts {
                pr: "acme/app#1".into(),
                state: "OPEN".into(),
                head: h2.into(),
                verdicts: vec![V {
                    by: "fm-rev".into(),
                    word: Word::Pass,
                    sha: h1.into(),
                    at: T0 - M,
                }],
                ..PrFacts::default()
            },
        );
        let p = reconcile(&g, &State::default(), &i);
        let s = row(&p, "a").surprise.clone().unwrap();
        assert_eq!(s.class, Class::ReadyButRed);
        assert!((s.bits - surprise::bits(0.02)).abs() < 1e-12);

        // Merged at h2 with only the PASS at h1: merged without a PASS.
        let pr = i.prs.get_mut("a").unwrap();
        pr.state = "MERGED".into();
        i.checks.insert(
            "a".into(),
            Check {
                verdict: Verdict::Done,
                at: Some(T0),
                ..Check::default()
            },
        );
        let p = reconcile(&g, &State::default(), &i);
        assert_eq!(row(&p, "a").outcome, Outcome::Done);
        let s = row(&p, "a").surprise.clone().unwrap();
        assert_eq!(s.class, Class::MergedOverBlock);
        assert!((s.bits - surprise::bits(0.005)).abs() < 1e-12);
        let text = render(&p.status);
        assert!(text.contains("merged_over_block a"), "{text}");
        // One merge over a BLOCK files its root-cause item at once, and the
        // item is raised to escalate_to as a card.
        let item = p
            .status
            .rootcause
            .iter()
            .find(|r| r.class == Class::MergedOverBlock)
            .unwrap_or_else(|| panic!("{:?}", p.status.rootcause));
        assert_eq!(item.nodes, ["a"]);
        assert!(
            p.actions
                .iter()
                .any(|x| matches!(x, Action::Raise { route, title, .. }
                if route == "person:ana" && title.contains("merged_over_block"))),
            "{:?}",
            p.actions
        );
    }

    #[test]
    fn two_significant_digits() {
        assert_eq!(sig2(1.0), "1.0");
        assert_eq!(sig2(0.5), "0.50");
        assert_eq!(sig2(0.083_33), "0.083");
        assert_eq!(sig2(0.004_21), "0.0042");
        assert_eq!(sig2(0.0), "0");
    }
}
