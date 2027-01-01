//! What was measured, by owner (design 53.3). The caller gives a plain list
//! of measurements; here each is given to one owner, summed per owner, laid
//! beside free room, and what no owner explains is left as other use.

use std::collections::{BTreeMap, BTreeSet};

use super::resource::Resource;
use super::{Other, Reading, growth};

/// Seconds a figure stands for what is held now: two rounds of the slowest
/// reader, a walk of a folder every 10 minutes.
pub const FRESH: i64 = 1200;

/// The cleanup has come when no more than this share of what stayed is left:
/// a few files that go by themselves are none.
const CLEANED: f64 = 0.5;

/// Who says whose a measured thing is, the first to be believed first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum By {
    /// The lease of the folder.
    Lease,
    /// The job that runs.
    Job,
    /// The lane whose process it is.
    Lane,
}

/// One measurement.
#[derive(Debug, Clone, PartialEq)]
pub struct Measure {
    /// What was measured: a lease's id, or the name of a process group.
    /// The same thing named by two sources counts once; two things of one
    /// node add up.
    pub of: String,
    /// Who names its node.
    pub by: By,
    /// The node, `<program>/<node id>` ([`crate::WorkGraph::full_id`]);
    /// `None` when it serves none, and then `of` is the owner.
    pub node: Option<String>,
    /// The resource.
    pub resource: Resource,
    /// What it holds; `None` when it could not be read. What is gone is
    /// given once more, as 0.
    pub amount: Option<f64>,
    /// When it was read, Unix seconds.
    pub at: i64,
    /// Seconds from the end of the node's run to the reading; `None` while
    /// it runs.
    pub after_end: Option<i64>,
}

/// Measurements by the thing measured, each in order of time.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Measured {
    things: BTreeMap<(Resource, String), Vec<Measure>>,
}

impl Measured {
    /// Sort a list of measurements; their order does not matter. An amount
    /// below zero or not a number counts as not read.
    pub fn new(measures: &[Measure]) -> Measured {
        let mut things: BTreeMap<_, Vec<Measure>> = BTreeMap::new();
        for m in measures {
            let mut m = m.clone();
            m.amount = m.amount.filter(|a| a.is_finite() && *a >= 0.0);
            things
                .entry((m.resource, m.of.clone()))
                .or_default()
                .push(m);
        }
        for rows in things.values_mut() {
            // At one time, the last is the one to believe: read before not
            // read, and the lease before the job before the lane.
            rows.sort_by(|a, b| {
                (a.at, a.amount.is_some(), b.by, &a.node)
                    .cmp(&(b.at, b.amount.is_some(), a.by, &b.node))
                    .then(f64::total_cmp(
                        &a.amount.unwrap_or(0.0),
                        &b.amount.unwrap_or(0.0),
                    ))
            });
        }
        Measured { things }
    }

    /// Whose the thing `of` is at `at`: the node its lease names, else its
    /// job's, else its lane's, else its own name. `None` before it was
    /// first read. A lease given to [`super::curve`] takes its node from
    /// here, so that the two stay one claim.
    pub fn owner(&self, r: Resource, of: &str, at: i64) -> Option<&str> {
        owner(until(self.things.get(&(r, of.to_owned()))?, at), at)
    }

    /// What every owner held at `at`, beside the room that was free then.
    pub fn reading(&self, r: Resource, at: i64, free: f64) -> Reading {
        let mut used: BTreeMap<String, Option<f64>> = BTreeMap::new();
        for ((_, _), rows) in self.things.iter().filter(|((x, _), _)| *x == r) {
            let rows = until(rows, at);
            if let Some(who) = owner(rows, at) {
                let sum = used.entry(who.to_owned()).or_insert(Some(0.0));
                *sum = sum.zip(amount(rows, at)).map(|(a, b)| a + b);
            }
        }
        Reading { at, free, used }
    }

    /// One owner's use over time; `None` when it was never measured.
    pub(super) fn series(&self, r: Resource, who: &str) -> Option<Series> {
        let mine: Vec<&Vec<Measure>> = self
            .things
            .iter()
            .filter(|((x, of), rows)| {
                *x == r && (of == who || rows.iter().any(|m| m.node.as_deref() == Some(who)))
            })
            .map(|(_, rows)| rows)
            .collect();
        let times: BTreeSet<i64> = mine.iter().flat_map(|v| v.iter().map(|m| m.at)).collect();
        let mut held = Vec::new();
        for at in times {
            let of_who: Vec<&[Measure]> = mine
                .iter()
                .map(|rows| until(rows, at))
                .filter(|rows| owner(rows, at) == Some(who))
                .collect();
            if !of_who.is_empty() {
                let sum = of_who
                    .iter()
                    .try_fold(0.0, |sum, rows| Some(sum + amount(rows, at)?));
                held.push((at, sum));
            }
        }
        // Only rows that name the node speak of its run.
        let rows = || {
            mine.iter()
                .flat_map(|v| v.iter())
                .filter(|m| m.node.as_deref().unwrap_or(&m.of) == who)
        };
        let end = rows()
            .filter_map(|m| Some(m.at.saturating_sub(m.after_end?)))
            .max()
            .filter(|&end| !rows().any(|m| m.after_end.is_none() && m.at >= end));
        (!held.is_empty()).then_some(Series { held, end })
    }
}

/// The rows read no later than `at`.
fn until(rows: &[Measure], at: i64) -> &[Measure] {
    &rows[..rows.partition_point(|m| m.at <= at)]
}

fn fresh(rows: &[Measure], at: i64) -> impl Iterator<Item = &Measure> {
    rows.iter().rev().take_while(move |m| m.at > at - FRESH)
}

/// The owner by `rows`, which end at `at`.
fn owner(rows: &[Measure], at: i64) -> Option<&str> {
    let newest = rows.last()?;
    let named = fresh(rows, at)
        .filter(|m| m.node.is_some())
        // The first of equals: the newest.
        .min_by_key(|m| m.by)
        .unwrap_or(newest);
    Some(named.node.as_deref().unwrap_or(&named.of))
}

/// What is held by `rows`, which end at `at`; `None` when the newest was
/// not read or is too old. What was gone stays gone.
fn amount(rows: &[Measure], at: i64) -> Option<f64> {
    let newest = rows.last()?;
    newest
        .amount
        .filter(|&a| a <= 0.0 || newest.at > at - FRESH)
}

/// What one owner held over time.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Series {
    /// By time of reading; `None` where a part could not be read. Never
    /// empty.
    pub held: Vec<(i64, Option<f64>)>,
    /// When the run ended, once it has.
    pub end: Option<i64>,
}

impl Series {
    /// The first reading.
    pub fn start(&self) -> i64 {
        self.held[0].0
    }

    /// The last reading.
    pub fn last(&self) -> (i64, Option<f64>) {
        self.held[self.held.len() - 1]
    }

    /// The most it was measured to hold.
    pub fn peak(&self) -> Option<f64> {
        self.held
            .iter()
            .filter_map(|(_, a)| *a)
            .max_by(f64::total_cmp)
    }

    /// The first amount read at or after the end, and when.
    pub fn stayed(&self) -> Option<(i64, f64)> {
        let end = self.end?;
        self.held
            .iter()
            .filter(|(at, _)| *at >= end)
            .find_map(|&(at, a)| Some((at, a?)))
    }

    /// When the cleanup was first seen done, and what is left.
    pub fn cleaned(&self) -> Option<(i64, f64)> {
        let (from, stayed) = self.stayed()?;
        let mut after = self
            .held
            .iter()
            .filter(|(at, _)| *at > from)
            .filter_map(|&(at, a)| Some((at, a?)))
            .skip_while(|(_, a)| *a > stayed * CLEANED)
            .filter(|_| stayed > 0.0);
        let (at, first) = after.next()?;
        Some((at, after.fold(first, |low, (_, a)| low.min(a))))
    }
}

/// Use that no owner explains, over `readings` of one resource (oldest
/// first): what was lost since the reading from which most was lost, as a
/// rate and how long it has gone on. [`super::curve`] plans it on.
#[allow(clippy::cast_precision_loss)]
pub fn other_use(readings: &[Reading]) -> Other {
    let Some((newest, before)) = readings.split_last() else {
        return Other::default();
    };
    before
        .iter()
        .filter(|r| r.at < newest.at)
        .map(|r| (growth(r, newest).other, (newest.at - r.at) as f64))
        // The last of equals is the newest: a quiet time before the growth
        // is no part of it.
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .filter(|(lost, _)| *lost > 0.0)
        .map_or_else(Other::default, |(lost, lasted)| Other {
            per_hour: lost * 3600.0 / lasted,
            lasted,
        })
}

#[cfg(test)]
mod tests;
