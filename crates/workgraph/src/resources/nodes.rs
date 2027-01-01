//! A graph's nodes as work on machines, for [`super::curve`], and what each
//! was measured to take, for the actual layer of the status (design 53.3).

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::Work;
use super::learn::Priors;
use super::measured::Measured;
use super::resource::Resource;
use super::takes::shape;
use crate::WorkGraph;
use crate::forecast::Span;
use crate::reconcile::{Outcome, Status};

/// The nodes of one or more graphs as [`super::curve`] takes them, for one
/// resource.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Planned {
    /// The nodes, by `<program>/<node id>`.
    pub work: Vec<Work>,
    /// Their starts and ends, by the same names.
    pub spans: BTreeMap<String, Vec<Span>>,
}

impl Planned {
    /// Add the nodes of `g` that `on` places on a machine (by node id).
    /// `spans` and `done` are the forecast's, by node id. What was measured
    /// goes before what was forecast: a run that is over ends when it was
    /// seen to end, and one under way begins no earlier than it was first
    /// read.
    /// A done node nobody measured is left out: it has nothing to come, and
    /// what it may still hold is not known.
    #[allow(clippy::too_many_arguments)]
    pub fn add(
        &mut self,
        g: &WorkGraph,
        r: Resource,
        on: &BTreeMap<String, String>,
        spans: &BTreeMap<String, Vec<Span>>,
        done: &BTreeMap<String, i64>,
        priors: &Priors,
        m: &Measured,
        now: i64,
    ) {
        for n in &g.nodes {
            let Some(machine) = on.get(&n.id) else {
                continue;
            };
            let id = g.full_id(&n.id);
            let used = held(m, r, &id, now);
            if used.is_none() && done.contains_key(&n.id) {
                continue;
            }
            let mut shape = shape(g, n, r, priors);
            let mut times = spans.get(&n.id).cloned().unwrap_or_default();
            if let Some(s) = m.series(r, &id) {
                if let Some(end) = s.end.filter(|&end| end <= now) {
                    times = vec![Span {
                        start: s.start().min(end),
                        end,
                    }];
                } else if !done.contains_key(&n.id) {
                    for t in &mut times {
                        t.start = t.start.max(s.start()).min(t.end);
                    }
                }
                if let Some(shape) = shape.as_mut().filter(|_| s.cleaned().is_some()) {
                    shape.cleanup = None;
                }
            }
            self.spans.insert(id.clone(), times);
            self.work.push(Work {
                id,
                on: machine.clone(),
                shape,
                used,
            });
        }
    }
}

/// What a node holds at `now`, when that could be read.
fn held(m: &Measured, r: Resource, node: &str, now: i64) -> Option<f64> {
    *m.reading(r, now, 0.0).used.get(node)?
}

/// What one node was planned to take of one resource, and what it took.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct NodeUse {
    /// The resource.
    pub resource: Resource,
    /// The planned peak, median; absent when the plan has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub planned_p50: Option<f64>,
    /// The planned peak, 90th percentile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub planned_p90: Option<f64>,
    /// Held at the time of the status; absent when it was not read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held: Option<f64>,
    /// The most it was measured to hold.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peak: Option<f64>,
    /// When it was last read, Unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_at: Option<i64>,
    /// When nine of ten cleanups of its kind have come, Unix seconds;
    /// present while it still holds what stayed after its run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cleanup_by: Option<i64>,
    /// That time has passed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub overdue: bool,
}

/// Write planned and measured use on the nodes of a status of `g`, at the
/// status's time. A done node is shown only when it was measured.
#[allow(clippy::cast_possible_truncation)]
pub fn lay(g: &WorkGraph, status: &mut Status, priors: &Priors, m: &Measured) {
    let now = status.at;
    for row in &mut status.nodes {
        let Some(n) = g.node(&row.id) else { continue };
        let id = g.full_id(&n.id);
        let mut uses = Vec::new();
        for r in Resource::ALL {
            let shape = shape(g, n, r, priors);
            let s = m.series(r, &id);
            if s.is_none() && (shape.is_none() || row.outcome == Outcome::Done) {
                continue;
            }
            let held = held(m, r, &id, now);
            let planned = |q: f64| shape.as_ref().map(|s| s.peak.quantile(q));
            let cleanup_by = s.as_ref().and_then(|s| {
                let after = &shape.as_ref()?.cleanup.as_ref()?.after;
                let waits = held.is_none_or(|h| h > 0.0) && s.cleaned().is_none();
                let end = s.end.filter(|_| waits)?;
                Some(end.saturating_add(after.quantile(0.9) as i64))
            });
            uses.push(NodeUse {
                resource: r,
                planned_p50: planned(0.5),
                planned_p90: planned(0.9),
                held,
                peak: s.as_ref().and_then(super::measured::Series::peak),
                read_at: s.as_ref().map(|s| s.last().0),
                cleanup_by,
                overdue: cleanup_by.is_some_and(|t| t < now),
            });
        }
        row.uses = uses;
    }
}

#[cfg(test)]
mod tests;
