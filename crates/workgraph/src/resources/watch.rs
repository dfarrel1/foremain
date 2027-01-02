//! Catching a deviation (design 53.4): each reading of free room against
//! the curve in force, by level and by slope, with hysteresis.

use serde::{Deserialize, Serialize};

use super::resource::{self, Kind};
use super::{Curve, Reading};

/// When a reading is off, and how many in a row count.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rule {
    /// How far off the plan is still noise, in the curve's amount.
    pub margin: f64,
    /// Seconds of readings the slope is taken over.
    pub window: i64,
    /// The least readings a slope needs.
    pub min_readings: usize,
    /// The least seconds those readings span.
    pub min_span: i64,
    /// How far ahead the slope is followed, seconds.
    pub ahead: i64,
    /// Readings off in a row that raise a deviation.
    pub raise_after: u32,
    /// Readings back on plan in a row that end it.
    pub end_after: u32,
    /// Seconds after which the last reading is too old to judge.
    pub stale: i64,
    /// Seconds a reading may be ahead of the clock; one further ahead is
    /// refused.
    pub skew: i64,
}

impl Rule {
    /// The rule for one resource: they differ in the margin only.
    pub fn of(r: Kind) -> Rule {
        Rule {
            margin: resource::margin(r),
            ..Rule::default()
        }
    }
}

impl Default for Rule {
    fn default() -> Rule {
        Rule {
            margin: 1.0,
            window: 1800,
            min_readings: 5,
            min_span: 600,
            ahead: 3 * 3600,
            raise_after: 3,
            end_after: 10,
            stale: 600,
            skew: 60,
        }
    }
}

/// Free room at one time.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sample {
    /// Unix seconds.
    pub at: i64,
    /// Free.
    pub free: f64,
}

impl From<&Reading> for Sample {
    fn from(r: &Reading) -> Sample {
        Sample {
            at: r.at,
            free: r.free,
        }
    }
}

/// Why a reading is off.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Off {
    /// Less is free than the plan's 10th percentile.
    Level {
        /// How much less.
        short: f64,
    },
    /// The measured line reaches the floor when the plan does not.
    Slope {
        /// When it does, Unix seconds.
        floor_at: i64,
    },
}

/// What one look found.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Look {
    /// Nothing to report: on plan, or off for too short a time.
    Quiet,
    /// The deviation starts with this reading: make a new curve.
    Raised(Off),
    /// It goes on.
    Still,
    /// It ends with this reading.
    Ended,
    /// No reading that can be judged: none, too old, or outside the curve.
    Blind,
}

/// The state kept between looks at one machine.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Watch {
    raised: bool,
    /// Readings in a row that speak against the present state.
    against: u32,
    /// The last reading judged.
    last: Option<i64>,
}

impl Watch {
    /// Judge the newest of `samples` (oldest first) at `now`. A reading
    /// no newer than the last one judged changes nothing, and one dated
    /// after `now` is left out.
    pub fn look(&mut self, plan: &Curve, samples: &[Sample], now: i64, rule: &Rule) -> Look {
        let latest = now + rule.skew;
        let samples: Vec<Sample> = samples.iter().copied().filter(|s| s.at <= latest).collect();
        let samples = samples.as_slice();
        // The clock was set back: what was judged ahead of it is void.
        self.last = self.last.filter(|&l| l <= latest);
        let Some(s) = samples.last() else {
            return Look::Blind;
        };
        let Some(p) = plan.at(s.at).filter(|_| now - s.at <= rule.stale) else {
            return Look::Blind;
        };
        let same = if self.raised {
            Look::Still
        } else {
            Look::Quiet
        };
        if self.last.is_some_and(|l| s.at <= l) {
            return same;
        }
        self.last = Some(s.at);
        let off = if s.free < p.p10 - rule.margin {
            Some(Off::Level {
                short: p.p10 - s.free,
            })
        } else {
            slope(plan, samples, rule)
        };
        let (against, needed) = if self.raised {
            (off.is_none() && s.free >= p.p10, rule.end_after)
        } else {
            (off.is_some(), rule.raise_after)
        };
        self.against = if against { self.against + 1 } else { 0 };
        if !against || self.against < needed {
            return same;
        }
        self.against = 0;
        self.raised = !self.raised;
        off.map_or(Look::Ended, Look::Raised)
    }
}

/// The slope test: a straight line through what was lost beyond the plan,
/// added to the plan from now on, is at the floor soon, at a time when the
/// plan's 10th percentile is still above it. The line is taken on the
/// difference from the plan, so a planned rise that bends is no slope.
#[allow(clippy::cast_precision_loss)]
fn slope(plan: &Curve, samples: &[Sample], rule: &Rule) -> Option<Off> {
    let newest = samples.last()?;
    let now = plan.at(newest.at)?;
    // Seconds from the newest reading, and how far over the median it was.
    let seen: Vec<(f64, f64)> = samples
        .iter()
        .filter(|s| s.at >= newest.at - rule.window)
        .filter_map(|s| Some(((s.at - newest.at) as f64, s.free - plan.at(s.at)?.p50)))
        .collect();
    let span = -seen.first()?.0;
    if seen.len() < rule.min_readings || span < rule.min_span as f64 {
        return None;
    }
    let n = seen.len() as f64;
    let mx = seen.iter().map(|(x, _)| x).sum::<f64>() / n;
    let my = seen.iter().map(|(_, y)| y).sum::<f64>() / n;
    let sxx: f64 = seen.iter().map(|(x, _)| (x - mx).powi(2)).sum();
    let sxy: f64 = seen.iter().map(|(x, y)| (x - mx) * (y - my)).sum();
    if sxx <= 0.0 {
        return None;
    }
    let per_sec = sxy / sxx;
    if -per_sec * span <= rule.margin {
        return None;
    }
    plan.points
        .iter()
        .filter(|p| p.at > newest.at && p.at <= newest.at + rule.ahead)
        .find(|p| {
            let ahead = (p.at - newest.at) as f64;
            newest.free + (p.p50 - now.p50) + per_sec * ahead < plan.floor
        })
        .filter(|p| p.p10 >= plan.floor)
        .map(|p| Off::Slope { floor_at: p.at })
}
