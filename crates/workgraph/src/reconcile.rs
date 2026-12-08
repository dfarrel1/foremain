//! One reconciler pass (design 43.3 to 43.8), as a pure function: the graph,
//! the last state, predicate answers, observed artifacts, live workers and
//! the clock in; the new state, actions, audit lines and status out.

use std::collections::{BTreeMap, BTreeSet};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::plan::{Plan, plan};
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
}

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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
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
}

/// `work-graph-status.v1`: one pass's status of a program.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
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
    let pl = plan(g, &done, &ready, now);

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
            if now <= base + t.quiet {
                if !matches!(run.outcome, Outcome::OnTrack | Outcome::Diverged) {
                    run.outcome = Outcome::OnTrack;
                }
            } else {
                run.outcome = Outcome::Silent;
                ladder(
                    g,
                    n,
                    run,
                    &owner,
                    t,
                    inp,
                    &holding,
                    &mut st.assigned,
                    now,
                    &mut actions,
                    &mut log,
                );
            }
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

    let status = status(g, &st, &pl, inp, &actions);
    Pass {
        state: st,
        actions,
        audit,
        status,
        plan: pl,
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
    t: super::Timing,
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
            if *owner == Owner::Unassigned {
                run.rung = 2;
                run.rung_at = Some(now);
                if !try_reassign(run, assigned, actions, log) {
                    run.rung = 3;
                    granted(
                        Grant::Raise,
                        raise("unassigned, and no live worker to hand it to"),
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
            if now >= rung_at + t.reassign_after && n.reassign {
                run.rung = 2;
                run.rung_at = Some(now);
                if !try_reassign(run, assigned, actions, log) {
                    // Nobody to hand it to: the raise waits from the wake.
                    run.rung_at = Some(rung_at);
                }
            } else if !n.reassign && now >= rung_at + t.raise_after {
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
        2 if now >= rung_at + t.raise_after => {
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

#[allow(clippy::many_single_char_names)]
fn status(g: &WorkGraph, st: &State, pl: &Plan, inp: &Inputs, actions: &[Action]) -> Status {
    let now = inp.now;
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
            let next_artifact_by = match r.outcome {
                Outcome::Done | Outcome::Waiting => None,
                _ => reference.map(|b| b.max(r.rung_at.unwrap_or(i64::MIN)) + g.timing(n).quiet),
            };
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
            }
        })
        .collect();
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
    }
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
        match n.outcome {
            Outcome::Done => line.push_str(&format!(" · {}", n.evidence)),
            Outcome::Waiting => {}
            _ => {
                line.push_str(&format!(" · eta {}", utc_seconds(n.finish)));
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
        assert!(lines[1].starts_with("* silent    fix"), "{text}");
        assert!(lines[1].contains("(working) rung woken"), "{text}");
        assert!(
            text.contains("critical path: fix -> soak -> ship"),
            "{text}"
        );
    }
}
