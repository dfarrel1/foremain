//! What a kind of work takes, learned from its measured runs (design
//! 53.1). The peak and the time to the cleanup go through the duration
//! model's own update ([`Fit::update_weighted`]); the shares are medians.

use std::collections::BTreeMap;

use foremain_core::runtime_priors::{HALF_LIFE_DAYS, VERSION_DROP};
use serde::{Deserialize, Serialize};

use super::measured::{FRESH, Measured, Series};
use super::quantile;
use super::resource::{self, Kind};
use super::takes::weight;
use crate::WorkGraph;
use crate::dist::Fit;

/// The least readings of a run that count as measuring it.
pub const MIN_READINGS: usize = 5;
/// Measured runs the shares are the medians of.
pub const LAST_RUNS: usize = 20;
/// A peak is reached at this share of the most that was read.
const REACHED: f64 = 0.95;
/// P90 over median of a kind known from one run only.
const ONE_RUN_SPREAD: f64 = 2.0;

/// What one finished run took of one resource.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Run {
    /// Its kind of work.
    pub kind: String,
    /// The node, `<program>/<node id>`.
    pub node: String,
    /// The resource.
    pub resource: Kind,
    /// When it ended, Unix seconds.
    pub ended: i64,
    /// Version of the tool that ran, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    /// The most it held.
    pub peak: f64,
    /// Share of the run after which that was reached.
    pub rise: f64,
    /// Share of it held at the end.
    pub stays: f64,
    /// Its cleanup, once measured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cleanup: Option<Cleaned>,
}

/// A measured cleanup.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Cleaned {
    /// Seconds from the end of the run.
    pub after: f64,
    /// Share of what stayed that was left.
    pub leaves: f64,
}

/// Why a measured node is not learned from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LeftOut {
    /// Its run goes on.
    Running,
    /// One of its readings failed.
    Failed,
    /// It was read too seldom, or not soon after its end.
    Thin,
    /// It held nothing.
    Nothing,
    /// It has no kind.
    NoKind,
}

/// The measured runs of a graph's nodes, and the measured nodes left out.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Runs {
    /// To learn from.
    pub runs: Vec<Run>,
    /// Not to learn from, by node and resource.
    pub left_out: BTreeMap<(String, Kind), LeftOut>,
}

/// The finished runs in `m` of the nodes of `g`. `tools` is the version in
/// use by kind. A run read again after its cleanup replaces the earlier
/// record of it in [`learn`].
pub fn runs(g: &WorkGraph, m: &Measured, tools: &BTreeMap<String, String>) -> Runs {
    let mut out = Runs::default();
    for n in &g.nodes {
        let node = g.full_id(&n.id);
        for r in resource::IN_GRAPH {
            let Some(s) = m.series(r, &node) else {
                continue;
            };
            let run = n.kind.as_ref().ok_or(LeftOut::NoKind).and_then(|kind| {
                let seen = seen(&s)?;
                Ok(Run {
                    kind: kind.clone(),
                    node: node.clone(),
                    resource: r,
                    tool: tools.get(kind).cloned(),
                    ended: seen.ended,
                    peak: seen.peak,
                    rise: seen.rise,
                    stays: seen.stays,
                    cleanup: seen.cleanup,
                })
            });
            match run {
                Ok(run) => out.runs.push(run),
                Err(why) => {
                    out.left_out.insert((node.clone(), r), why);
                }
            }
        }
    }
    out
}

/// What one series shows of a whole run.
struct Seen {
    ended: i64,
    peak: f64,
    rise: f64,
    stays: f64,
    cleanup: Option<Cleaned>,
}

#[allow(clippy::cast_precision_loss)]
fn seen(s: &Series) -> Result<Seen, LeftOut> {
    let end = s.end.ok_or(LeftOut::Running)?;
    if s.held.iter().any(|(_, a)| a.is_none()) {
        return Err(LeftOut::Failed);
    }
    let during = s.held.iter().filter(|(at, _)| *at < end).count();
    let (seen_end, stayed) = s
        .stayed()
        .filter(|(at, _)| during >= MIN_READINGS && at - end <= FRESH)
        .ok_or(LeftOut::Thin)?;
    // What the first reading after the end shows was there at the end.
    let of_run = || {
        s.held
            .iter()
            .filter(|(at, _)| *at <= seen_end)
            .filter_map(|&(at, a)| Some((at, a?)))
    };
    let peak = of_run().map(|(_, a)| a).fold(0.0, f64::max);
    if peak <= 0.0 {
        return Err(LeftOut::Nothing);
    }
    let top = of_run()
        .find(|(_, a)| *a >= peak * REACHED)
        .map_or(end, |(at, _)| at);
    let share = (top - s.start()) as f64 / (end - s.start()) as f64;
    Ok(Seen {
        ended: end,
        peak,
        rise: share.clamp(0.0, 1.0),
        stays: stayed / peak,
        cleanup: s.cleaned().map(|(at, left)| Cleaned {
            after: (at - end) as f64,
            leaves: left / stayed,
        }),
    })
}

/// What is known of one resource of one kind: its stated prior and the runs
/// learned from.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Known {
    /// The peak.
    pub peak: Option<Fit>,
    /// Share of the run after which it is reached.
    pub rise: Option<f64>,
    /// Share of it held at the end.
    pub stays: Option<f64>,
    /// Seconds from the end to the cleanup.
    pub after: Option<Fit>,
    /// Share of what stayed that the cleanup leaves.
    pub leaves: Option<f64>,
    /// Runs learned from.
    pub runs: usize,
}

/// What is known of every kind of a graph.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Priors(BTreeMap<(String, Kind), Known>);

impl Priors {
    /// Of one resource of a kind.
    pub fn get(&self, kind: &str, r: Kind) -> Option<&Known> {
        self.0.get(&(kind.to_owned(), r))
    }
}

/// What the kinds of `g` take: what the file states, updated by `runs`.
/// A run weighs less with every day of age and when `tools` has another
/// version for its kind now, as a runtime prior does (design 44.1). The
/// order of `runs` does not matter.
pub fn learn(g: &WorkGraph, runs: &[Run], tools: &BTreeMap<String, String>, now: i64) -> Priors {
    let mut out = BTreeMap::new();
    for (name, kind) in &g.kinds {
        for r in resource::IN_GRAPH {
            let stated = kind.takes.get(&r).cloned().unwrap_or_default();
            let runs = of_kind(runs, name, r);
            if runs.is_empty() && !kind.takes.contains_key(&r) {
                continue;
            }
            let weigh = |run: &Run| of_age(run, tools.get(name), now);
            let peaks: Vec<(f64, f64)> = runs.iter().map(|x| (x.peak, weigh(x))).collect();
            let delays: Vec<(f64, f64)> = runs
                .iter()
                .filter_map(|x| Some((x.cleanup?.after, weigh(x))))
                .collect();
            let last = &runs[runs.len().saturating_sub(LAST_RUNS)..];
            let weight = weight(Some(kind));
            let after = stated.after(weight);
            // Without a stated cleanup one is planned when most runs that
            // left something had one.
            let left = last.iter().filter(|x| x.stays > 0.0);
            let (had, all) = left.fold((0, 0), |(h, a), x| {
                (h + usize::from(x.cleanup.is_some()), a + 1)
            });
            let comes_back = after.is_some() || 2 * had > all;
            out.insert(
                (name.clone(), r),
                Known {
                    peak: update(stated.peak(weight), &peaks),
                    rise: median(last.iter().map(|x| x.rise)).or(stated.rise),
                    stays: median(last.iter().map(|x| x.stays)).or(stated.stays),
                    after: update(after, &delays).filter(|_| comes_back),
                    leaves: median(last.iter().filter_map(|x| Some(x.cleanup?.leaves)))
                        .or(stated.leaves()),
                    runs: runs.len(),
                },
            );
        }
    }
    Priors(out)
}

/// The runs of one kind and resource, oldest first. Of two records of one
/// run the one that saw its cleanup is kept.
fn of_kind<'a>(runs: &'a [Run], kind: &str, r: Kind) -> Vec<&'a Run> {
    let mut out: BTreeMap<(i64, &str), &Run> = BTreeMap::new();
    for run in runs.iter().filter(|x| x.kind == kind && x.resource == r) {
        let kept = out.entry((run.ended, &run.node)).or_insert(run);
        if kept.cleanup.is_none() {
            *kept = run;
        }
    }
    out.into_values().collect()
}

/// The stated prior with the runs laid on it; without one, the first run is
/// the prior and counts as what its age leaves it, as every other run does.
fn update(stated: Option<Fit>, runs: &[(f64, f64)]) -> Option<Fit> {
    if let Some(prior) = stated {
        return Some(prior.update_weighted(runs));
    }
    let ((first, weight), rest) = runs.split_first()?;
    Some(Fit::weighing(*first, first * ONE_RUN_SPREAD, *weight).update_weighted(rest))
}

/// What a run still weighs, by its age in whole days and its tool.
fn of_age(run: &Run, tool: Option<&String>, now: i64) -> f64 {
    let days = (now.saturating_sub(run.ended) / 86_400).max(0);
    let age = i32::try_from(days).map_or(f64::INFINITY, f64::from);
    let weight = (-age / HALF_LIFE_DAYS).exp2();
    match (&run.tool, tool) {
        (Some(then), Some(now)) if then != now => weight * VERSION_DROP,
        _ => weight,
    }
}

fn median(v: impl Iterator<Item = f64>) -> Option<f64> {
    let mut v: Vec<f64> = v.collect();
    (!v.is_empty()).then(|| quantile(&mut v, 0.5))
}

#[cfg(test)]
mod tests;
