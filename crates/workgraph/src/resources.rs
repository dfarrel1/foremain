//! Resources in the plan (design 53): what a node takes from its machine
//! over its run, the planned curve of free room of a machine, the first
//! time it crosses the floor, and the use that no node explains.
//!
//! [`resource`] is what there is to take, [`takes`] what the graph file says
//! of it, [`measured`] whose each measured amount is, [`learn`] what a kind's
//! measured runs teach, and [`nodes`] puts a graph's nodes into the curve
//! and their measured use on the status. [`watch`] compares the curve with
//! what is measured.
//!
//! No I/O: free room, measured use, leases, the forecast's draws and the
//! clock come in as arguments. An amount is GiB for disk and memory, and
//! cores for the processor; one curve is about one of them.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::dist::{Fit, Rng};
use crate::forecast::{SEED, Span};

pub mod learn;
pub mod measured;
pub mod nodes;
pub mod resource;
pub mod takes;
pub mod watch;

/// The most one draw may be, in amount or in seconds: the tails of a kind
/// with few runs are heavy.
const MAX_DRAW: f64 = 3.2e8;

/// An amount or a time in seconds: known, or as a kind's runs were.
#[derive(Debug, Clone, PartialEq)]
pub enum Size {
    /// Always this.
    Fixed(f64),
    /// Log-normal, learned from runs.
    Fitted(Fit),
}

impl Size {
    fn draw(&self, rng: &mut Rng) -> f64 {
        match self {
            Size::Fixed(x) => *x,
            Size::Fitted(f) => f.draw(rng),
        }
        .clamp(0.0, MAX_DRAW)
    }

    /// The value a share `p` of draws is not above.
    fn quantile(&self, p: f64) -> f64 {
        match self {
            Size::Fixed(x) => *x,
            Size::Fitted(f) => f.quantile(p),
        }
    }

    /// One draw, given that it is over `floor`; `None` when it cannot be.
    fn draw_over(&self, rng: &mut Rng, floor: f64) -> Option<f64> {
        match self {
            Size::Fixed(x) => (*x > floor).then_some(*x),
            Size::Fitted(_) if floor <= 0.0 => Some(self.draw(rng)),
            Size::Fitted(f) => Some(f.draw_after(rng, floor).clamp(floor, MAX_DRAW.max(floor))),
        }
    }
}

/// What gives room back after a run.
#[derive(Debug, Clone, PartialEq)]
pub struct Cleanup {
    /// Seconds from the end of the run.
    pub after: Size,
    /// Share of what stayed that is still held afterwards.
    pub leaves: f64,
}

/// What a node holds over its run (53.1).
#[derive(Debug, Clone, PartialEq)]
pub struct Shape {
    /// The most it holds.
    pub peak: Size,
    /// Share of the run after which the peak is reached.
    pub rise: f64,
    /// Share of the peak held when the run ends.
    pub stays: f64,
    /// Its cleanup; `None` when nothing comes back.
    pub cleanup: Option<Cleanup>,
}

/// A node placed on a machine.
#[derive(Debug, Clone, PartialEq)]
pub struct Work {
    /// The node.
    pub id: String,
    /// Its machine.
    pub on: String,
    /// Its own shape or its kind's; `None` without a prior.
    pub shape: Option<Shape>,
    /// What it was measured to hold now. Without a measurement, or with
    /// nothing held, the node counts as not begun and its whole peak is
    /// still to come.
    pub used: Option<f64>,
}

/// A room lease (52) on a machine.
#[derive(Debug, Clone, PartialEq)]
pub struct Hold {
    /// The lease.
    pub id: String,
    /// Its machine.
    pub on: String,
    /// The node it serves.
    pub node: Option<String>,
    /// What its folder holds now.
    pub used: f64,
    /// What it may still take.
    pub still: f64,
    /// When it ends, when that is known.
    pub ends: Option<i64>,
}

/// Growth that no node explains.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
pub struct Other {
    /// Amount per hour; not above zero is no growth.
    pub per_hour: f64,
    /// Seconds it has gone on.
    pub lasted: f64,
}

/// A machine as measured now.
#[derive(Debug, Clone, PartialEq)]
pub struct Machine {
    /// Its name.
    pub name: String,
    /// Free now.
    pub free: f64,
    /// The least that should stay free.
    pub floor: f64,
    /// Growth nobody owns.
    pub other: Other,
}

/// How a curve is worked out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Grid {
    /// Seconds between two points.
    pub step: u32,
    /// Points after the first.
    pub points: u32,
    /// Passes.
    pub passes: u32,
}

impl Default for Grid {
    /// 24 hours in steps of 5 minutes, 1000 passes.
    fn default() -> Grid {
        Grid {
            step: 300,
            points: 288,
            passes: 1000,
        }
    }
}

/// Free room planned for one time.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Point {
    /// Unix seconds.
    pub at: i64,
    /// Median.
    pub p50: f64,
    /// 10th percentile: nine passes in ten have more.
    pub p10: f64,
}

/// The first time a curve is under the floor.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Crossing {
    /// On the median.
    pub likely: Option<i64>,
    /// On the 10th percentile.
    pub early: Option<i64>,
}

/// Room a cleanup or the end of a lease gives back.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Return {
    /// The node or the lease.
    pub id: String,
    /// When, the median.
    pub at: i64,
    /// How much, the median.
    pub amount: f64,
}

/// The planned free room of one machine.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Curve {
    /// The machine.
    pub machine: String,
    /// The floor it is held against.
    pub floor: f64,
    /// Points in order of time; the first is the moment it was made.
    pub points: Vec<Point>,
    /// When it goes under the floor.
    pub crossing: Crossing,
    /// What comes back within the curve, soonest first.
    pub returns: Vec<Return>,
    /// Nodes with no prior and no lease, or no time: not in the sum.
    pub not_counted: Vec<String>,
}

impl Curve {
    /// The plan for a time, on a line between two points; `None` outside
    /// the curve.
    #[allow(clippy::cast_precision_loss)]
    pub fn at(&self, t: i64) -> Option<Point> {
        let next = self.points.partition_point(|p| p.at < t);
        let b = self.points.get(next)?;
        if b.at == t {
            return Some(*b);
        }
        let a = self.points.get(next.checked_sub(1)?)?;
        let share = (t - a.at) as f64 / (b.at - a.at) as f64;
        Some(Point {
            at: t,
            p50: a.p50 + (b.p50 - a.p50) * share,
            p10: a.p10 + (b.p10 - a.p10) * share,
        })
    }
}

/// One node in one pass; times are seconds from now.
#[derive(Debug, Clone, Copy)]
struct Run {
    start: f64,
    /// Where the straight rise begins: the start, or now with what it was
    /// measured to hold.
    from: (f64, f64),
    /// When the peak is reached.
    top_at: f64,
    peak: f64,
    end: f64,
    /// Held between the end and the cleanup.
    stayed: f64,
    /// When the cleanup comes, and what is left after it.
    cleanup: Option<(f64, f64)>,
}

impl Run {
    /// `late` is the delay after which a cleanup is overdue.
    #[allow(clippy::cast_precision_loss)]
    fn draw(
        shape: &Shape,
        late: f64,
        used: Option<f64>,
        span: Span,
        now: i64,
        rng: &mut Rng,
    ) -> Run {
        let ready = (span.start - now) as f64;
        let end = ((span.end - now) as f64).max(ready);
        let used = used.filter(|&u| ready <= 0.0 && (u > 0.0 || end <= 0.0));
        // A span begins when the node became ready, which is no sign that
        // anybody began it: only what it holds is one.
        let start = if used.is_none() && end > 0.0 {
            ready.max(0.0)
        } else {
            ready
        };
        let top_at = start + (end - start) * shape.rise.clamp(0.0, 1.0);
        // A measured node past its rise, or already over a fixed peak,
        // stays where it is.
        let peak = match used {
            Some(u) if top_at <= 0.0 => u,
            Some(u) => shape.peak.draw_over(rng, u).unwrap_or(u),
            None => shape.peak.draw(rng),
        };
        let stayed = match used {
            Some(u) if end <= 0.0 => u,
            _ => peak * shape.stays.clamp(0.0, 1.0),
        };
        // One that is overdue counts once it is measured, not before.
        let waited = (-end).max(0.0);
        let cleanup = shape.cleanup.as_ref().and_then(|c| {
            if waited > late {
                return None;
            }
            let after = c.after.draw_over(rng, waited)?;
            Some((end + after, stayed * c.leaves.clamp(0.0, 1.0)))
        });
        Run {
            start,
            from: used.map_or((start, 0.0), |u| (0.0, u)),
            top_at,
            peak,
            end,
            stayed,
            cleanup,
        }
    }

    fn held(&self, t: f64) -> f64 {
        // One that begins now holds nothing yet, however steep its rise.
        let begins = t <= self.start && self.end > self.start && self.from == (self.start, 0.0);
        if t < self.start || begins {
            0.0
        } else if t < self.end {
            let (t0, held) = self.from;
            if t >= self.top_at {
                self.peak
            } else {
                held + (self.peak - held) * ((t - t0) / (self.top_at - t0)).max(0.0)
            }
        } else {
            match self.cleanup {
                Some((at, left)) if t >= at => left,
                _ => self.stayed,
            }
        }
    }
}

/// The value a share `q` of `v` is not above.
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]
fn quantile(v: &mut [f64], q: f64) -> f64 {
    v.sort_unstable_by(f64::total_cmp);
    v.get(((v.len().saturating_sub(1)) as f64 * q).round() as usize)
        .copied()
        .unwrap_or(0.0)
}

/// The planned free room of machine `m` from `now` on (53.2). `work` and
/// `holds` may name other machines too; `spans` are the forecast's draws,
/// by node ([`crate::forecast::forecast_spans`]). A fixed seed, so the same
/// inputs give the same curve.
#[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
pub fn curve(
    m: &Machine,
    work: &[Work],
    holds: &[Hold],
    spans: &BTreeMap<String, Vec<Span>>,
    now: i64,
    grid: Grid,
) -> Curve {
    let mut planned = Vec::new();
    let mut not_counted = Vec::new();
    for w in work.iter().filter(|w| w.on == m.name) {
        match (&w.shape, spans.get(&w.id).filter(|s| !s.is_empty())) {
            (Some(shape), Some(s)) => {
                // Nine cleanups in ten have come by then.
                let late = shape.cleanup.as_ref().map(|c| c.after.quantile(0.9));
                planned.push((w, shape, s, late.unwrap_or(0.0)));
            }
            _ => not_counted.push(w.id.clone()),
        }
    }
    let shaped: BTreeSet<&str> = planned.iter().map(|(w, ..)| w.id.as_str()).collect();
    // A lease and its node are one claim: the shape wins over the promise.
    let holds: Vec<&Hold> = holds
        .iter()
        .filter(|h| h.on == m.name && !h.node.as_deref().is_some_and(|n| shaped.contains(n)))
        .collect();
    not_counted.retain(|id| !holds.iter().any(|h| h.node.as_ref() == Some(id)));

    let passes = grid.passes.max(1) as usize;
    let times: Vec<f64> = (0..=grid.points)
        .map(|i| f64::from(i) * f64::from(grid.step))
        .collect();
    let mut free: Vec<Vec<f64>> = vec![Vec::with_capacity(passes); times.len()];
    let mut back: Vec<Vec<(f64, f64)>> = vec![Vec::new(); planned.len()];
    let mut rng = Rng::new(SEED);
    for pass in 0..passes {
        let runs: Vec<Run> = planned
            .iter()
            .map(|(w, shape, s, late)| {
                Run::draw(shape, *late, w.used, s[pass % s.len()], now, &mut rng)
            })
            .collect();
        for (r, b) in runs.iter().zip(&mut back) {
            b.extend(r.cleanup.map(|(at, left)| (at, r.stayed - left)));
        }
        // Growth that has lasted a while has an even chance to last as long
        // again.
        let grows_for = m.other.lasted.max(0.0) * (1.0 / rng.uniform() - 1.0);
        let rate = m.other.per_hour.max(0.0) / 3600.0;
        let held_now: f64 = runs.iter().map(|r| r.held(0.0)).sum();
        for (&t, out) in times.iter().zip(&mut free) {
            let held: f64 = runs.iter().map(|r| r.held(t)).sum();
            let leases: f64 = holds.iter().map(|h| h.change(t, now)).sum();
            out.push(m.free - (held - held_now) - leases - rate * t.min(grows_for));
        }
    }

    let points: Vec<Point> = times
        .iter()
        .zip(&mut free)
        .map(|(&t, v)| Point {
            at: now + t as i64,
            p50: quantile(v, 0.5),
            p10: quantile(v, 0.1),
        })
        .collect();
    let first = |under: fn(&Point) -> f64| points.iter().find(|p| under(p) < m.floor).map(|p| p.at);
    let crossing = Crossing {
        likely: first(|p| p.p50),
        early: first(|p| p.p10),
    };
    let last = times.last().copied().unwrap_or(0.0);
    let mut returns: Vec<Return> = planned
        .iter()
        .zip(back)
        .filter(|(_, b)| !b.is_empty())
        .map(|((w, ..), b)| {
            let (mut at, mut amount): (Vec<f64>, Vec<f64>) = b.into_iter().unzip();
            Return {
                id: w.id.clone(),
                at: now + quantile(&mut at, 0.5) as i64,
                amount: quantile(&mut amount, 0.5),
            }
        })
        .chain(holds.iter().filter_map(|h| {
            Some(Return {
                id: h.id.clone(),
                at: h.ends.filter(|&e| e > now)?,
                amount: h.used,
            })
        }))
        .filter(|r| r.amount > 0.0 && r.at <= now + last as i64)
        .collect();
    returns.sort_by(|a, b| (a.at, &a.id).cmp(&(b.at, &b.id)));
    Curve {
        machine: m.name.clone(),
        floor: m.floor,
        points,
        crossing,
        returns,
        not_counted,
    }
}

impl Hold {
    /// What it holds `t` seconds from now, less what it holds now: all it
    /// may still take at once, and nothing after its end. An end that has
    /// passed gives nothing back until that is measured.
    #[allow(clippy::cast_precision_loss)]
    fn change(&self, t: f64, now: i64) -> f64 {
        match self.ends {
            Some(e) if e > now && t >= (e - now) as f64 => -self.used,
            _ if t > 0.0 => self.still,
            _ => 0.0,
        }
    }
}

/// One measurement of a machine: what is free and what each owner holds.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Reading {
    /// Unix seconds.
    pub at: i64,
    /// Free.
    pub free: f64,
    /// By node or lease; `None` when it could not be read.
    pub used: BTreeMap<String, Option<f64>>,
}

/// Where room went between two readings (53.3).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Growth {
    /// The change of each owner read both times.
    pub owned: BTreeMap<String, f64>,
    /// What no owner explains; below zero when room came back.
    pub other: f64,
    /// Owners not read; their change is inside `other`.
    pub unread: Vec<String>,
}

/// Lay two readings over each other. An owner in only one of them held
/// nothing in the other.
pub fn growth(before: &Reading, after: &Reading) -> Growth {
    let mut owned = BTreeMap::new();
    let mut unread = Vec::new();
    let ids: BTreeSet<&String> = before.used.keys().chain(after.used.keys()).collect();
    for id in ids {
        let held = |r: &Reading| r.used.get(id).copied().unwrap_or(Some(0.0));
        if let (Some(a), Some(b)) = (held(before), held(after)) {
            owned.insert(id.clone(), b - a);
        } else {
            unread.push(id.clone());
        }
    }
    Growth {
        other: before.free - after.free - owned.values().sum::<f64>(),
        owned,
        unread,
    }
}

#[cfg(test)]
mod tests;
