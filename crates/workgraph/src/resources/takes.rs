//! `takes` in a graph file (design 53.1): what a kind of work or a node
//! says it takes, its validation, and the shape of a node once its own
//! words, its kind's and the learned ones are put together.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::learn::Priors;
use super::resource;
use super::{Cleanup, Shape, Size};
use crate::dist::Fit;
use crate::{DEFAULT_PRIOR_WEIGHT, Kind, Node, WorkGraph, secs};

/// What work takes, by resource.
pub type Takes = BTreeMap<resource::Kind, ResourceTakes>;

/// What work takes of one resource: GiB of disk or memory, cores of the
/// processor. A part left out is learned, or has its default.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ResourceTakes {
    /// The most it holds, median.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub median: Option<f64>,
    /// The most it holds, 90th percentile, above the median.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub p90: Option<f64>,
    /// Share of the run after which the most is reached (1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rise: Option<f64>,
    /// Share of the most still held when the run ends (disk 1, others 0).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stays: Option<f64>,
    /// What gives it back after the run; none gives nothing back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cleanup: Option<CleanupTakes>,
}

/// When a cleanup comes and what it leaves.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CleanupTakes {
    /// Time from the end of the run, median (`10m`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub median: Option<String>,
    /// Time from the end of the run, 90th percentile (`1h`), above the
    /// median.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub p90: Option<String>,
    /// Share of what stayed that is still there afterwards (0).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leaves: Option<f64>,
}

impl ResourceTakes {
    /// The stated peak, counting as `weight` runs.
    pub(super) fn peak(&self, weight: f64) -> Option<Fit> {
        Some(Fit::around(self.median?, self.p90?, weight))
    }

    /// The stated time to the cleanup, counting as `weight` runs.
    #[allow(clippy::cast_precision_loss)]
    pub(super) fn after(&self, weight: f64) -> Option<Fit> {
        let c = self.cleanup.as_ref()?;
        let secs = |s: &Option<String>| s.as_deref().and_then(secs);
        Some(Fit::around(
            secs(&c.median)? as f64,
            secs(&c.p90)? as f64,
            weight,
        ))
    }

    pub(super) fn leaves(&self) -> Option<f64> {
        self.cleanup.as_ref()?.leaves
    }
}

/// How many runs a kind's stated priors count as.
pub(super) fn weight(k: Option<&Kind>) -> f64 {
    k.and_then(|k| k.prior.weight)
        .unwrap_or(DEFAULT_PRIOR_WEIGHT)
}

/// What node `n` takes of `r`: part by part its own words, else what
/// `priors` has for its kind, else the default. `None` when nobody knows
/// its peak.
pub fn shape(g: &WorkGraph, n: &Node, r: resource::Kind, priors: &Priors) -> Option<Shape> {
    let own = n.takes.get(&r).cloned().unwrap_or_default();
    let kind = n.kind.as_deref();
    let known = kind
        .and_then(|k| priors.get(k, r))
        .cloned()
        .unwrap_or_default();
    let weight = weight(kind.and_then(|k| g.kinds.get(k)));
    Some(Shape {
        peak: Size::Fitted(own.peak(weight).or(known.peak)?),
        rise: own.rise.or(known.rise).unwrap_or(1.0),
        stays: own.stays.or(known.stays).unwrap_or(resource::stays(r)),
        cleanup: own.after(weight).or(known.after).map(|after| Cleanup {
            after: Size::Fitted(after),
            leaves: own.leaves().or(known.leaves).unwrap_or(0.0),
        }),
    })
}

/// Every problem with the `takes` of a graph's kinds and nodes.
pub(crate) fn problems(g: &WorkGraph) -> Vec<String> {
    let mut out = Vec::new();
    for (name, k) in &g.kinds {
        for (r, t) in &k.takes {
            one(&format!("kind {name}"), *r, t, None, &mut out);
        }
    }
    for n in &g.nodes {
        let kind = n.kind.as_ref().and_then(|k| g.kinds.get(k));
        for (r, t) in &n.takes {
            let kinds = kind.and_then(|k| k.takes.get(r));
            one(&format!("node {}", n.id), *r, t, kinds, &mut out);
        }
    }
    out
}

/// One `takes` entry; `over` is the kind's, whose parts it replaces.
fn one(
    of: &str,
    r: resource::Kind,
    t: &ResourceTakes,
    over: Option<&ResourceTakes>,
    out: &mut Vec<String>,
) {
    let mut bad = |m: String| out.push(format!("{of}: takes {} {m}", r.word()));
    if !resource::in_graph(r) {
        bad("is not planned: an account has no takes in a graph yet; leave it out".into());
        return;
    }
    if *t == ResourceTakes::default() {
        bad("says nothing; give it a median and a p90, or leave it out".into());
    }
    for (what, v) in [("median", t.median), ("p90", t.p90)] {
        if let Some(v) = v
            && !(v.is_finite() && v > 0.0)
        {
            bad(format!("{what} {v} must be a number above 0"));
        }
    }
    match (t.median, t.p90) {
        (Some(m), Some(p)) if p <= m => {
            bad(format!("p90 {p} must be above the median {m}"));
        }
        (Some(_), None) => bad("has a median and no p90".into()),
        (None, Some(_)) => bad("has a p90 and no median".into()),
        _ => {}
    }
    for (what, v) in [
        ("rise", t.rise),
        ("stays", t.stays),
        ("cleanup leaves", t.leaves()),
    ] {
        if let Some(v) = v
            && !(0.0..=1.0).contains(&v)
        {
            bad(format!("{what} {v} must be a share from 0 to 1"));
        }
    }
    if let Some(c) = &t.cleanup {
        cleanup(c, over.is_some_and(|k| k.after(1.0).is_some()), &mut bad);
    }
}

/// A cleanup; `timed` when its time may come from the kind.
fn cleanup(c: &CleanupTakes, timed: bool, bad: &mut impl FnMut(String)) {
    let time = |s: &Option<String>| s.as_deref().map(secs);
    for (what, s) in [("median", &c.median), ("p90", &c.p90)] {
        if let (Some(s), Some(None)) = (s, time(s)) {
            bad(format!(
                "cleanup {what} {s:?} is not a duration (90s, 45m, 2h, 2d)"
            ));
        }
    }
    match (time(&c.median), time(&c.p90)) {
        (Some(Some(m)), Some(Some(p))) if p <= m => {
            bad("cleanup p90 must be longer than the median".into());
        }
        (Some(_), None) => bad("cleanup has a median and no p90".into()),
        (None, Some(_)) => bad("cleanup has a p90 and no median".into()),
        (None, None) if !timed => {
            bad("cleanup does not say when it comes; give it a median and a p90".into());
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests;
