//! Surprise and drift (docs/drift.md): how unlikely each node's actual
//! state is under the plan's own forecast, in bits, and the program's mean
//! surprise above what calibrated forecasts give.
//!
//! A finished node scores `−log₂ survival(duration)`. If forecasts are
//! calibrated, `survival(duration)` is uniform on (0, 1), so the expected
//! score is `1/ln 2` bits; a node's excess is its score minus that. An
//! open node at age `t` scores `−log₂ survival(t)`: given that it is still
//! open, its eventual score is expected to be exactly that plus `1/ln 2`,
//! so its excess is its score. Drift is the mean excess, and is zero when
//! the program runs as forecast.

use std::collections::BTreeMap;
use std::f64::consts::LN_2;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::dist::Fit;
use super::reconcile::{LeadStatus, NodeStatus, Outcome, Status};
use foremain_core::time::utc_seconds;

/// Most bits one node contributes: a one in a million event.
pub const CAP_BITS: f64 = 20.0;
/// Version of the class table; recorded with every drift.
pub const TABLE_VERSION: u32 = 1;
/// Finished nodes count toward drift for this long after they finish.
pub const WINDOW_SECS: i64 = 7 * 24 * 3600;
/// A kind needs this many samples before it can count as calibrated.
pub const CALIBRATION_MIN_SAMPLES: usize = 10;
/// The coverage of P10 to P90 a calibrated kind falls within.
pub const CALIBRATED_COVERAGE: (f64, f64) = (0.70, 0.90);

/// Expected surprise of a finished node under calibrated forecasts.
pub fn calibrated_bits() -> f64 {
    1.0 / LN_2
}

/// `−log₂ p`, between 0 and [`CAP_BITS`].
pub fn bits(p: f64) -> f64 {
    if p.is_nan() || p <= 0.0 {
        return CAP_BITS;
    }
    (-p.log2()).clamp(0.0, CAP_BITS)
}

/// What kind of difference a node's surprise measures.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Class {
    /// Finished, after its duration: `−log₂ survival(duration)`.
    Slow,
    /// Open: `−log₂ survival(age)`.
    Overdue,
    /// Open and quiet: `−log₂` of the staleness probability, or of the
    /// ladder threshold its rung passed when it has no kind.
    Silent,
    /// Open with no owner: `−log₂` of the reassign threshold.
    Unowned,
    /// A reviewer's `PASS` names a sha that is not the head, or a required
    /// check at the head failed: `−log₂` of the reassign threshold.
    ReadyButRed,
    /// Merged over a `BLOCK`, or with no `PASS` at the merged head on a
    /// pull request that has verdicts: `−log₂` of the raise threshold.
    MergedOverBlock,
    /// The last two pushed heads each failed a required check: `−log₂` of
    /// the reassign threshold.
    RedTwice,
    /// The pull request moves a pin and its latest head failed a required
    /// check: `−log₂` of the wake threshold.
    RefreshUnprobed,
    /// Open, and the owner's session is stalled or stopped: `−log₂` of the
    /// reassign threshold.
    OwnerDown,
    /// An order was delivered and nothing for the node followed within
    /// `ack_within`: `−log₂` of the wake threshold.
    OrderUnacked,
    /// A `done` or `merged` claim the artifacts do not bear out: `−log₂` of
    /// the reassign threshold.
    ClaimedNotVerified,
    /// The graph's `lead` session is stalled or stopped: `−log₂` of the
    /// raise threshold. Counted once for the program, not per node.
    LeadDown,
    /// An order or claim names a node id the graph does not have: `−log₂`
    /// of the wake threshold. Counted once per id, not as a node.
    UntrackedOrder,
}

impl Class {
    /// Every class.
    pub const ALL: [Class; 13] = [
        Class::Slow,
        Class::Overdue,
        Class::Silent,
        Class::Unowned,
        Class::ReadyButRed,
        Class::MergedOverBlock,
        Class::RedTwice,
        Class::RefreshUnprobed,
        Class::OwnerDown,
        Class::OrderUnacked,
        Class::ClaimedNotVerified,
        Class::LeadDown,
        Class::UntrackedOrder,
    ];

    /// The class a status word names.
    pub fn parse(word: &str) -> Option<Class> {
        Class::ALL.into_iter().find(|c| c.word() == word)
    }

    /// The word in status lines.
    pub fn word(self) -> &'static str {
        match self {
            Class::Slow => "slow",
            Class::Overdue => "overdue",
            Class::Silent => "silent",
            Class::Unowned => "unowned",
            Class::ReadyButRed => "ready_but_red",
            Class::MergedOverBlock => "merged_over_block",
            Class::RedTwice => "red_twice",
            Class::RefreshUnprobed => "refresh_unprobed",
            Class::OwnerDown => "owner_down",
            Class::OrderUnacked => "order_unacked",
            Class::ClaimedNotVerified => "claimed_not_verified",
            Class::LeadDown => "lead_down",
            Class::UntrackedOrder => "untracked_order",
        }
    }
}

/// One node's surprise.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Surprise {
    /// Bits, at most [`CAP_BITS`].
    pub bits: f64,
    /// Bits beyond what a calibrated forecast expects: `bits − 1/ln 2` for
    /// a finished node, `bits` for an open one.
    pub excess: f64,
    /// What it measures.
    pub class: Class,
    /// Measured against a kind that is not calibrated yet.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub provisional: bool,
}

impl Surprise {
    /// A finished node's surprise.
    pub fn finished(p: f64, provisional: bool) -> Surprise {
        let b = bits(p);
        Surprise {
            bits: b,
            excess: b - calibrated_bits(),
            class: Class::Slow,
            provisional,
        }
    }

    /// An open node's surprise.
    pub fn open(class: Class, p: f64, provisional: bool) -> Surprise {
        let b = bits(p);
        Surprise {
            bits: b,
            excess: b,
            class,
            provisional,
        }
    }

    /// The more surprising of two; the first on a tie.
    #[must_use]
    pub fn max(self, other: Surprise) -> Surprise {
        if other.bits > self.bits { other } else { self }
    }
}

/// How well one kind's forecasts held on its own samples.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Calibration {
    /// Share of samples inside the P10 to P90 interval of a fit that left
    /// that sample out; 0.80 when calibrated. Absent with fewer than two
    /// samples.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coverage: Option<f64>,
    /// P90 over P10 of the current fit; smaller is sharper.
    pub sharpness: f64,
    /// At least [`CALIBRATION_MIN_SAMPLES`] samples and coverage within
    /// [`CALIBRATED_COVERAGE`].
    pub calibrated: bool,
}

/// Leave-one-out calibration of a kind: each sample is scored by the prior
/// updated with every other sample.
#[allow(clippy::cast_precision_loss)]
pub fn calibrate(prior: &Fit, samples: &[f64]) -> Calibration {
    let xs: Vec<f64> = samples
        .iter()
        .copied()
        .filter(|s| s.is_finite() && *s > 0.0)
        .collect();
    let fit = prior.update(&xs);
    let sharpness = fit.quantile(0.9) / fit.quantile(0.1).max(f64::MIN_POSITIVE);
    if xs.len() < 2 {
        return Calibration {
            coverage: None,
            sharpness,
            calibrated: false,
        };
    }
    let mut rest = Vec::with_capacity(xs.len() - 1);
    let inside = (0..xs.len())
        .filter(|&i| {
            rest.clear();
            rest.extend(
                xs.iter()
                    .enumerate()
                    .filter(|(j, _)| *j != i)
                    .map(|(_, x)| *x),
            );
            let f = prior.update(&rest);
            (f.quantile(0.1)..=f.quantile(0.9)).contains(&xs[i])
        })
        .count();
    let coverage = inside as f64 / xs.len() as f64;
    let (lo, hi) = CALIBRATED_COVERAGE;
    Calibration {
        coverage: Some(coverage),
        sharpness,
        calibrated: xs.len() >= CALIBRATION_MIN_SAMPLES && (lo..=hi).contains(&coverage),
    }
}

/// One class's part of drift.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Part {
    /// Counted nodes of this class.
    pub n: usize,
    /// Their summed excess bits.
    pub excess: f64,
}

/// Where every node went: `counted + unscored + waiting + not_verified +
/// done_before_window = nodes + lead + untracked`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Ledger {
    /// Every node of the status.
    pub nodes: usize,
    /// In the mean.
    pub counted: usize,
    /// Ready, done in the window, or open, with nothing to score: no kind
    /// and no difference, or a finished node whose start is unknown.
    pub unscored: usize,
    /// A dependency is not done.
    pub waiting: usize,
    /// Its done-predicate could not be read this pass.
    pub not_verified: usize,
    /// Finished before the window.
    pub done_before_window: usize,
    /// 1 when the lead session is down and counted with the nodes.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub lead: usize,
    /// Untracked orders and claims counted with the nodes.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub untracked: usize,
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_zero(n: &usize) -> bool {
    *n == 0
}

impl Ledger {
    /// Whether the parts add up to the nodes.
    pub fn balances(&self) -> bool {
        self.counted + self.unscored + self.waiting + self.not_verified + self.done_before_window
            == self.nodes + self.lead + self.untracked
    }
}

/// The program's drift.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Drift {
    /// Mean excess bits per counted node; zero is as forecast. Zero when
    /// nothing is counted.
    pub bits: f64,
    /// Mean surprise per counted node, before the calibrated expectation is
    /// taken off finished ones.
    pub mean_bits: f64,
    /// Excess by class; the parts sum to `bits × ledger.counted`.
    pub by_class: BTreeMap<Class, Part>,
    /// The three most surprising counted nodes, most first.
    pub top: Vec<String>,
    /// Counted nodes whose kind is not calibrated.
    pub provisional: usize,
    /// Where every node went.
    pub ledger: Ledger,
    /// Seconds a finished node stays counted.
    pub window: i64,
    /// Bits at or above which a counted node is listed as a difference:
    /// `−log₂` of the wake threshold.
    pub listed_from: f64,
    /// [`TABLE_VERSION`].
    pub table_version: u32,
}

/// Drift over a status's nodes; `wake` is the ladder's first threshold.
#[allow(clippy::cast_precision_loss)]
pub fn drift(nodes: &[NodeStatus], window: i64, wake: f64) -> Drift {
    let mut ledger = Ledger {
        nodes: nodes.len(),
        ..Ledger::default()
    };
    let mut counted: Vec<(&str, &Surprise)> = Vec::new();
    for n in nodes {
        if n.outcome == Outcome::Waiting {
            ledger.waiting += 1;
        } else if n.unchecked {
            ledger.not_verified += 1;
        } else if n.outcome == Outcome::Done && n.age > window {
            ledger.done_before_window += 1;
        } else if let Some(s) = &n.surprise {
            counted.push((&n.id, s));
        } else {
            ledger.unscored += 1;
        }
    }
    ledger.counted = counted.len();
    let mut by_class: BTreeMap<Class, Part> = BTreeMap::new();
    for (_, s) in &counted {
        let p = by_class.entry(s.class).or_default();
        p.n += 1;
        p.excess += s.excess;
    }
    let k = counted.len().max(1) as f64;
    let excess = counted.iter().map(|(_, s)| s.excess).sum::<f64>() / k;
    let mean_bits = counted.iter().map(|(_, s)| s.bits).sum::<f64>() / k;
    let provisional = counted.iter().filter(|(_, s)| s.provisional).count();
    let mut order = counted.clone();
    order.sort_by(|a, b| b.1.bits.total_cmp(&a.1.bits).then_with(|| a.0.cmp(b.0)));
    Drift {
        bits: excess,
        mean_bits,
        by_class,
        top: order
            .iter()
            .take(3)
            .map(|(id, _)| (*id).to_owned())
            .collect(),
        provisional,
        ledger,
        window,
        listed_from: bits(wake),
        table_version: TABLE_VERSION,
    }
}

impl Drift {
    /// Count a down lead as one more entry, under `id`, first in `top`.
    pub fn count_lead(&mut self, id: &str, s: &Surprise) {
        self.count_entry(s);
        self.ledger.lead = 1;
        self.top.insert(0, id.to_owned());
        self.top.truncate(3);
    }

    /// Count an untracked order or claim as one more entry, under `id`;
    /// it joins `top` when there is room, since its wake bits are the
    /// lowest any difference has.
    pub fn count_untracked(&mut self, id: &str, s: &Surprise) {
        self.count_entry(s);
        self.ledger.untracked += 1;
        if self.top.len() < 3 {
            self.top.push(id.to_owned());
        }
    }

    #[allow(clippy::cast_precision_loss)]
    fn count_entry(&mut self, s: &Surprise) {
        let k = self.ledger.counted as f64;
        self.bits = (self.bits * k + s.excess) / (k + 1.0);
        self.mean_bits = (self.mean_bits * k + s.bits) / (k + 1.0);
        let p = self.by_class.entry(s.class).or_default();
        p.n += 1;
        p.excess += s.excess;
        self.ledger.counted += 1;
    }
}

/// One line of `drift.jsonl`: a pass's drift.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct DriftLine {
    /// When (Unix seconds).
    pub at: i64,
    /// Drift, bits per counted node.
    pub bits: f64,
    /// Excess by class.
    pub by_class: BTreeMap<Class, Part>,
    /// Counted nodes.
    pub counted: usize,
    /// Nodes not verified.
    pub not_verified: usize,
    /// Counted nodes of uncalibrated kinds.
    pub provisional: usize,
    /// [`TABLE_VERSION`] when written.
    pub table_version: u32,
}

impl DriftLine {
    /// The line for a pass at `at`.
    pub fn of(d: &Drift, at: i64) -> DriftLine {
        DriftLine {
            at,
            bits: d.bits,
            by_class: d.by_class.clone(),
            counted: d.ledger.counted,
            not_verified: d.ledger.not_verified,
            provisional: d.provisional,
            table_version: d.table_version,
        }
    }
}

/// One UTC day of drift.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Day {
    /// The day's start (Unix seconds, UTC midnight).
    pub day: i64,
    /// Mean drift of the day's lines, so refreshing more often does not
    /// change it.
    pub bits: f64,
    /// Lines that day.
    pub passes: usize,
    /// Outside the natural limits, or the end of a run of eight or more
    /// days on one side of the mean.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signal: Option<String>,
}

/// The daily series and its individuals chart.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Trend {
    /// Days with at least one line, oldest first.
    pub days: Vec<Day>,
    /// Mean of the daily values.
    pub mean: f64,
    /// Natural limits: the mean ∓ 2.66 × the mean day-to-day change. Absent
    /// with fewer than two days.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limits: Option<(f64, f64)>,
}

/// Seconds in a day.
const DAY: i64 = 86_400;
/// Days on one side of the mean that make a run.
const RUN: usize = 8;

/// The trend of the last `days` days up to `now` from the drift lines of
/// the current [`TABLE_VERSION`]; lines from another table version are not
/// comparable and are left out.
#[allow(clippy::cast_precision_loss)]
pub fn trend(lines: &[DriftLine], now: i64, days: i64) -> Trend {
    let from = (now.div_euclid(DAY) - days.max(1) + 1) * DAY;
    series(lines, from, now, |l| Some(l.bits))
}

/// One class's share of drift, `excess / counted`, as a daily trend over
/// `[from, to]`; a line that counted no node says nothing.
#[allow(clippy::cast_precision_loss)]
pub fn class_trend(lines: &[DriftLine], class: Class, from: i64, to: i64) -> Trend {
    series(lines, from, to, |l| {
        (l.counted > 0).then(|| l.by_class.get(&class).map_or(0.0, |p| p.excess) / l.counted as f64)
    })
}

/// The daily means of `value` over the lines in `[from, to]`, with the
/// individuals chart's limits and signals.
#[allow(clippy::cast_precision_loss)]
fn series(
    lines: &[DriftLine],
    from: i64,
    to: i64,
    value: impl Fn(&DriftLine) -> Option<f64>,
) -> Trend {
    let mut by_day: BTreeMap<i64, (f64, usize)> = BTreeMap::new();
    for l in lines
        .iter()
        .filter(|l| l.table_version == TABLE_VERSION && l.at >= from && l.at <= to)
    {
        let Some(v) = value(l) else {
            continue;
        };
        let e = by_day.entry(l.at.div_euclid(DAY) * DAY).or_default();
        e.0 += v;
        e.1 += 1;
    }
    let mut out: Vec<Day> = by_day
        .into_iter()
        .map(|(day, (sum, n))| Day {
            day,
            bits: sum / n as f64,
            passes: n,
            signal: None,
        })
        .collect();
    let k = out.len().max(1) as f64;
    let mean = out.iter().map(|d| d.bits).sum::<f64>() / k;
    let limits = (out.len() >= 2).then(|| {
        let mr = out
            .windows(2)
            .map(|w| (w[1].bits - w[0].bits).abs())
            .sum::<f64>()
            / (out.len() - 1) as f64;
        (mean - 2.66 * mr, mean + 2.66 * mr)
    });
    if let Some((lo, hi)) = limits {
        let mut run = 0usize;
        let mut side = 0i8;
        for d in &mut out {
            let s = if d.bits > mean {
                1
            } else if d.bits < mean {
                -1
            } else {
                0
            };
            run = if s != 0 && s == side {
                run + 1
            } else {
                usize::from(s != 0)
            };
            side = s;
            if d.bits > hi {
                d.signal = Some("above the upper limit".into());
            } else if d.bits < lo {
                d.signal = Some("below the lower limit".into());
            } else if run >= RUN {
                d.signal = Some(format!(
                    "{run} days {} the mean",
                    if s > 0 { "above" } else { "below" }
                ));
            }
        }
    }
    Trend {
        days: out,
        mean,
        limits,
    }
}

/// `schema_version` of the drift report.
pub const REPORT_SCHEMA_VERSION: u32 = 1;

/// A counted node at or above [`Drift::listed_from`] bits.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Difference {
    /// Node id.
    pub id: String,
    /// Title.
    pub title: String,
    /// Owner now.
    pub owner: String,
    /// The owner session's state, when live.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_state: Option<String>,
    /// What the reconciler sees.
    pub outcome: Outcome,
    /// Seconds since the outcome's reference time.
    pub age: i64,
    /// The node's kind of work.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// The surprise.
    pub surprise: Surprise,
    /// The surprise as a count.
    pub in_words: String,
    /// What was read for it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub evidence: String,
    /// The newest artifact, in words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<String>,
    /// Ladder rung reached: 1 woken, 2 reassigned, 3 raised.
    pub rung: u8,
}

/// `work-graph-drift.v1`: what `foremain dag drift` prints.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Report {
    /// Always [`REPORT_SCHEMA_VERSION`].
    pub schema_version: u32,
    /// Program.
    pub program: String,
    /// When (Unix seconds).
    pub at: i64,
    /// Drift now.
    pub drift: Drift,
    /// The differences, most surprising first.
    pub differences: Vec<Difference>,
    /// Each kind's calibration.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub calibration: BTreeMap<String, Calibration>,
    /// The daily trend from `drift.jsonl`.
    pub trend: Trend,
    /// Root-cause items, each with its class's drift before and after.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rootcause: Vec<RootCauseView>,
}

/// A root-cause item with its class's share of drift: the baseline over
/// the 7 days before it was filed, and the days since its fix.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct RootCauseView {
    /// The item.
    pub item: crate::reconcile::RootCause,
    /// The class's daily drift over the 7 days before it was filed.
    pub baseline: Trend,
    /// The class's daily drift since its fix; absent while open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since_fix: Option<Trend>,
    /// Whether the fix worked: every day since it is below the baseline's
    /// lower limit. Absent while open, with no day since the fix, or with
    /// no limits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worked: Option<bool>,
}

impl RootCauseView {
    /// The view of an item from the drift lines.
    pub fn of(item: &crate::reconcile::RootCause, lines: &[DriftLine], now: i64) -> RootCauseView {
        let baseline = class_trend(
            lines,
            item.class,
            item.opened_at - crate::reconcile::ROOT_CAUSE_WINDOW,
            item.opened_at - 1,
        );
        let since_fix = item
            .fix
            .as_ref()
            .map(|f| class_trend(lines, item.class, f.at, now));
        let worked = match (&since_fix, baseline.limits) {
            (Some(t), Some((lo, _))) if !t.days.is_empty() => {
                Some(t.days.iter().all(|d| d.bits < lo))
            }
            _ => None,
        };
        RootCauseView {
            item: item.clone(),
            baseline,
            since_fix,
            worked,
        }
    }
}

/// The counted nodes at or above `d.listed_from` bits, most surprising
/// first, ties by id.
pub fn differences(s: &Status, d: &Drift) -> Vec<Difference> {
    let mut out: Vec<Difference> = s
        .nodes
        .iter()
        .filter(|n| n.outcome != Outcome::Waiting && !n.unchecked)
        .filter(|n| n.outcome != Outcome::Done || n.age <= d.window)
        .filter_map(|n| n.surprise.as_ref().map(|x| (n, x)))
        .filter(|(_, x)| x.bits >= d.listed_from)
        .map(|(n, x)| Difference {
            id: n.id.clone(),
            title: n.title.clone(),
            owner: n.owner.clone(),
            owner_state: n.owner_state.clone(),
            outcome: n.outcome,
            age: n.age,
            kind: n.kind.clone(),
            surprise: x.clone(),
            in_words: in_words(x),
            evidence: n.evidence.clone(),
            last: n.last.clone(),
            rung: n.rung,
        })
        .collect();
    if let Some((l, x)) = s
        .lead
        .as_ref()
        .and_then(|l| l.surprise.as_ref().map(|x| (l, x)))
        .filter(|(_, x)| x.bits >= d.listed_from)
    {
        out.push(lead_difference(l, x, s.at));
    }
    for u in s
        .untracked
        .iter()
        .filter(|u| u.surprise.bits >= d.listed_from)
    {
        out.push(Difference {
            id: u.id(),
            title: format!("{} {} for {}", u.what, u.by, u.node),
            owner: u.by.clone(),
            owner_state: None,
            outcome: Outcome::Diverged,
            age: (s.at - u.at).max(0),
            kind: None,
            surprise: u.surprise.clone(),
            in_words: in_words(&u.surprise),
            evidence: format!("claims.jsonl: {} at {}", u.what, utc_seconds(u.at)),
            last: None,
            rung: 0,
        });
    }
    out.sort_by(|a, b| {
        b.surprise
            .bits
            .total_cmp(&a.surprise.bits)
            .then_with(|| a.id.cmp(&b.id))
    });
    out
}

fn lead_difference(l: &LeadStatus, x: &Surprise, at: i64) -> Difference {
    Difference {
        id: l.id(),
        title: format!("the lead session {}", l.session),
        owner: l.session.clone(),
        owner_state: l.state.clone(),
        outcome: Outcome::Diverged,
        age: l.down_since.map_or(0, |t| (at - t).max(0)),
        kind: None,
        surprise: x.clone(),
        in_words: in_words(x),
        evidence: format!("session view: {}", l.state.as_deref().unwrap_or("down")),
        last: None,
        rung: u8::from(l.raised) * 3,
    }
}

/// The drift report for a status, with the trend of the last `days` days.
/// `None` when the status carries no drift.
pub fn report(s: &Status, lines: &[DriftLine], days: i64) -> Option<Report> {
    let d = s.drift.clone()?;
    Some(Report {
        schema_version: REPORT_SCHEMA_VERSION,
        program: s.program.clone(),
        at: s.at,
        differences: differences(s, &d),
        drift: d,
        calibration: s
            .kinds
            .iter()
            .filter_map(|(k, v)| v.calibration.clone().map(|c| (k.clone(), c)))
            .collect(),
        trend: trend(lines, s.at, days),
        rootcause: s
            .rootcause
            .iter()
            .map(|i| RootCauseView::of(i, lines, s.at))
            .collect(),
    })
}

/// Drift, its parts and ledger, the differences worst first, each kind's
/// calibration and the daily trend, as text.
pub fn render_report(r: &Report) -> String {
    let d = &r.drift;
    let l = &d.ledger;
    let mut out = format!("{} ({})\n", r.program, utc_seconds(r.at));
    out.push_str(&headline(d));
    for x in &r.differences {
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
    if r.differences.is_empty() && l.counted > 0 {
        out.push_str(&format!(
            "  no node at or above {:.1} bits\n",
            d.listed_from
        ));
    }
    for (k, c) in &r.calibration {
        out.push_str(&format!(
            "kind {k}: coverage {} (0.80 when calibrated), P90/P10 {:.1}{}\n",
            c.coverage
                .map_or_else(|| "-".to_owned(), |v| format!("{v:.2}")),
            c.sharpness,
            if c.calibrated { "" } else { ", not calibrated" },
        ));
    }
    for v in &r.rootcause {
        let i = &v.item;
        out.push_str(&format!(
            "rootcause {}: {} since {} ({}); ",
            i.class.word(),
            if i.fix.is_some() { "closed" } else { "open" },
            utc_seconds(i.opened_at),
            i.nodes.join(", "),
        ));
        if v.baseline.days.is_empty() {
            out.push_str("no drift lines in the 7 days before");
        } else {
            out.push_str(&format!(
                "baseline {:+.2} over {} days",
                v.baseline.mean,
                v.baseline.days.len()
            ));
        }
        if let Some((lo, hi)) = v.baseline.limits {
            out.push_str(&format!(", limits {lo:+.2} to {hi:+.2}"));
        }
        if let (Some(f), Some(t)) = (&i.fix, &v.since_fix) {
            out.push_str(&format!(
                "; fix {} by {}: {:+.2} over {} days since{}",
                f.fix,
                f.by,
                t.mean,
                t.days.len(),
                match v.worked {
                    Some(true) => ", below the old lower limit: it worked",
                    Some(false) => ", not below the old lower limit",
                    None => "",
                }
            ));
        }
        out.push('\n');
    }
    let t = &r.trend;
    if t.days.is_empty() {
        out.push_str("trend: no drift.jsonl lines yet (written by `foremain dag reconcile`)\n");
    } else {
        out.push_str(&format!("trend: mean {:+.2}", t.mean));
        if let Some((lo, hi)) = t.limits {
            out.push_str(&format!(", limits {lo:+.2} to {hi:+.2}"));
        }
        out.push('\n');
        for day in &t.days {
            out.push_str(&format!(
                "  {} {:+.2} ({} passes){}\n",
                &utc_seconds(day.day)[..10],
                day.bits,
                day.passes,
                day.signal
                    .as_ref()
                    .map_or_else(String::new, |s| format!(" {s}")),
            ));
        }
    }
    out
}

/// The drift line and the ledger, then the excess per class.
pub fn headline(d: &Drift) -> String {
    let l = &d.ledger;
    let head = if l.counted == 0 {
        "drift: nothing to count".to_owned()
    } else {
        format!(
            "drift: {:+.2} bits per node over {} counted ({} provisional)",
            d.bits + 0.0,
            l.counted,
            d.provisional
        )
    };
    let mut out = format!(
        "{head}; {} waiting, {} not verified, {} unscored, {} finished before the window\n",
        l.waiting, l.not_verified, l.unscored, l.done_before_window,
    );
    let parts: Vec<String> = d
        .by_class
        .iter()
        .map(|(c, p)| format!("{} {:+.1} ({})", c.word(), p.excess, p.n))
        .collect();
    if !parts.is_empty() {
        out.push_str(&format!("  by class: {}\n", parts.join(", ")));
    }
    out
}

/// One node in full: what the plan says, what was read, and its surprise.
pub fn explain(s: &Status, id: &str) -> Option<String> {
    if let Some(l) = s.lead.as_ref().filter(|l| l.id() == id) {
        return Some(explain_lead(s, l));
    }
    if let Some(u) = s.untracked.iter().find(|u| u.id() == id) {
        return Some(format!(
            "{id} ({}): {} {} by {} at {}\n  plan:   {} has no node {}\n  surprise: {:.1} bits, {}\n  remedy: add the node with an owner and a done-test, or drop the {}\n",
            utc_seconds(s.at),
            u.what,
            u.node,
            u.by,
            utc_seconds(u.at),
            s.program,
            u.node,
            u.surprise.bits,
            in_words(&u.surprise),
            u.what,
        ));
    }
    let n = s.nodes.iter().find(|n| n.id == id)?;
    let mut out = format!("{} ({}): {}\n", n.id, utc_seconds(s.at), n.title);
    let mut plan = format!("  plan:   owner {}", n.owner);
    if let Some(k) = &n.kind {
        plan.push_str(&format!(", kind {k}"));
        if let Some(ks) = s.kinds.get(k) {
            plan.push_str(&format!(
                " (P10 {}s, P50 {}s, P90 {}s from {} samples)",
                ks.p10, ks.p50, ks.p90, ks.n
            ));
        }
    }
    if let Some(f) = &n.forecast {
        plan.push_str(&format!(
            "; finish {} … {} … {}",
            utc_seconds(f.p10),
            utc_seconds(f.p50),
            utc_seconds(f.p90)
        ));
    }
    out.push_str(&plan);
    out.push('\n');
    let mut seen = format!("  read:   {} for {}s", n.outcome.word(), n.age);
    if let Some(w) = &n.owner_state {
        seen.push_str(&format!(", owner {w}"));
    }
    if n.rung > 0 {
        seen.push_str(&format!(
            ", {}",
            ["", "woken", "reassigned", "raised"][usize::from(n.rung.min(3))]
        ));
    }
    if n.unchecked {
        seen.push_str(", not verified this pass");
    }
    out.push_str(&seen);
    out.push('\n');
    if !n.evidence.is_empty() {
        out.push_str(&format!("  evidence: {}\n", n.evidence));
    }
    if let Some(l) = &n.last {
        out.push_str(&format!("  last:   {l}\n"));
    }
    match &n.surprise {
        Some(x) => out.push_str(&format!(
            "  surprise: {:.1} bits, {}, {}{}\n",
            x.bits,
            x.class.word(),
            in_words(x),
            if x.provisional {
                " (provisional: its kind is not calibrated)"
            } else {
                ""
            }
        )),
        None => out.push_str("  surprise: not scored\n"),
    }
    out.push_str(&explain_claims(n));
    for f in
        n.pr.as_ref()
            .map_or_default(crate::actual::PrFacts::findings)
    {
        out.push_str(&format!(
            "  differs: {}\n  remedy: {}\n",
            f.text(),
            f.remedy()
        ));
    }
    Some(out)
}

/// A node's order, stage claim and merge-queue entry, one line each.
fn explain_claims(n: &NodeStatus) -> String {
    let mut out = String::new();
    if let Some(t) = &n.taken {
        out.push_str(&format!(
            "  taken:  by {} at {}; no automatic remedy\n",
            t.by,
            utc_seconds(t.at)
        ));
    }
    if let Some(o) = &n.order {
        let ack = match o.acked_at {
            Some(t) => format!("acknowledged {}", utc_seconds(t)),
            None if o.unacked => "not acknowledged; remedy: re-deliver once and require the \
                 ack, then a card to escalate_to"
                .to_owned(),
            None => "waiting for the acknowledgement".to_owned(),
        };
        out.push_str(&format!(
            "  order:  to {} at {} by {}: {}; {ack}\n",
            o.order.to,
            utc_seconds(o.order.at),
            o.order.by,
            o.order.delivery,
        ));
    }
    if let Some(c) = &n.claim {
        let v = match c.verified {
            Some(true) => "the artifacts show it",
            Some(false) => "the artifacts do not show it; remedy: card to the claimant",
            None => "not checked by the pass",
        };
        out.push_str(&format!(
            "  claim:  stage {}{} at {} by {}: {v}\n",
            c.claim.stage,
            if c.claim.head.is_empty() {
                String::new()
            } else {
                format!(" head {}", &c.claim.head[..c.claim.head.len().min(12)])
            },
            utc_seconds(c.claim.at),
            c.claim.by,
        ));
    }
    if let Some(p) = &n.pr {
        if let Some(q) = &p.queue {
            out.push_str(&format!(
                "  queue:  {} at position {} ({}) since {}\n",
                p.pr,
                q.position,
                q.state,
                utc_seconds(q.at)
            ));
        } else if !p.queue_error.is_empty() {
            out.push_str(&format!("  queue:  unknown: {}\n", p.queue_error));
        }
    }
    out
}

fn explain_lead(s: &Status, l: &LeadStatus) -> String {
    let mut out = format!(
        "{} ({}): the lead session of {}\n  plan:   {} leads the program and is live\n",
        l.id(),
        utc_seconds(s.at),
        s.program,
        l.session
    );
    out.push_str(&format!(
        "  read:   {}{}\n",
        l.state
            .as_deref()
            .unwrap_or("not in this host's session view (not counted)"),
        l.down_since
            .map_or_else(String::new, |t| format!(" since {}", utc_seconds(t))),
    ));
    match &l.surprise {
        Some(x) => out.push_str(&format!(
            "  surprise: {:.1} bits, {}, {}\n  remedy: a card to escalate_to{}; never typed into a shell\n",
            x.bits,
            x.class.word(),
            in_words(x),
            if l.raised { " (raised)" } else { "" },
        )),
        None => out.push_str("  surprise: none\n"),
    }
    out
}

/// A probability in words, as a count: `slower than 19 of 20 of its kind`.
pub fn in_words(s: &Surprise) -> String {
    let odds = 2f64.powf(s.bits);
    let (num, den) = if odds < 20.0 {
        let den = 20.0;
        ((den - den / odds).round(), den)
    } else {
        let den = odds.round();
        (den - 1.0, den)
    };
    match s.class {
        Class::Slow => format!("slower than {num} of {den} of its kind"),
        Class::Overdue => format!("open longer than {num} of {den} of its kind"),
        Class::Silent => format!("quieter than {num} of {den} healthy runs"),
        Class::Unowned => "no owner".to_owned(),
        Class::ReadyButRed => "a PASS the pull request does not bear out".to_owned(),
        Class::MergedOverBlock => "merged without a PASS at the merged head".to_owned(),
        Class::RedTwice => "red at two pushed heads in a row".to_owned(),
        Class::RefreshUnprobed => "a pin moved to a target its checks fail at".to_owned(),
        Class::OwnerDown => "its owner's session is stalled or stopped".to_owned(),
        Class::OrderUnacked => "an order delivered and not acknowledged".to_owned(),
        Class::ClaimedNotVerified => "a claimed stage the artifacts do not show".to_owned(),
        Class::LeadDown => "the program's lead session is stalled or stopped".to_owned(),
        Class::UntrackedOrder => "an order or claim for a node the graph does not have".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: &str, outcome: Outcome, age: i64, s: Option<Surprise>) -> NodeStatus {
        NodeStatus {
            id: id.to_owned(),
            title: String::new(),
            outcome,
            owner: String::new(),
            owner_state: None,
            age,
            last: None,
            next_artifact_by: None,
            finish: 0,
            slack: 0,
            critical: false,
            rung: 0,
            unchecked: false,
            evidence: String::new(),
            kind: None,
            p_silent: None,
            forecast: None,
            p_critical: None,
            probe: None,
            surprise: s,
            pr: None,
            order: None,
            claim: None,
            taken: None,
            uses: Vec::new(),
        }
    }

    #[test]
    fn bits_are_minus_log2_and_capped() {
        assert!((bits(0.5) - 1.0).abs() < 1e-12);
        assert!((bits(0.10) - std::f64::consts::LOG2_10).abs() < 1e-12);
        assert!((bits(0.02) - 5.6439).abs() < 1e-3);
        assert!((bits(0.005) - 7.6439).abs() < 1e-3);
        assert!((bits(1.0)).abs() < 1e-12);
        assert!((bits(0.0) - CAP_BITS).abs() < 1e-12);
        assert!((bits(1e-12) - CAP_BITS).abs() < 1e-12);
    }

    #[test]
    fn calibrated_forecasts_give_zero_drift_on_finished_nodes() {
        // Survival values spread evenly over (0, 1): what calibrated
        // forecasts produce. Their mean excess tends to zero.
        let n = 10_000;
        let nodes: Vec<NodeStatus> = (0..n)
            .map(|i| {
                let p = (f64::from(i) + 0.5) / f64::from(n);
                node(
                    &format!("n{i}"),
                    Outcome::Done,
                    0,
                    Some(Surprise::finished(p, false)),
                )
            })
            .collect();
        let d = drift(&nodes, WINDOW_SECS, 0.10);
        assert!(d.bits.abs() < 0.01, "{}", d.bits);
        assert!((d.mean_bits - calibrated_bits()).abs() < 0.01);
        assert!(d.ledger.balances());
    }

    #[test]
    fn the_ledger_accounts_for_every_node_and_parts_sum_to_the_whole() {
        let mut nv = node(
            "nv",
            Outcome::OnTrack,
            10,
            Some(Surprise::open(Class::Overdue, 0.5, false)),
        );
        nv.unchecked = true;
        let nodes = vec![
            node("w", Outcome::Waiting, 0, None),
            nv,
            node(
                "old",
                Outcome::Done,
                WINDOW_SECS + 1,
                Some(Surprise::finished(0.5, false)),
            ),
            node("free", Outcome::OnTrack, 10, None),
            node(
                "late",
                Outcome::Silent,
                10,
                Some(Surprise::open(Class::Silent, 0.01, true)),
            ),
            node(
                "odd",
                Outcome::OnTrack,
                10,
                Some(Surprise::open(Class::Unowned, 0.02, false)),
            ),
            node(
                "fast",
                Outcome::Done,
                10,
                Some(Surprise::finished(0.9, false)),
            ),
        ];
        let d = drift(&nodes, WINDOW_SECS, 0.10);
        assert_eq!(
            d.ledger,
            Ledger {
                nodes: 7,
                counted: 3,
                unscored: 1,
                waiting: 1,
                not_verified: 1,
                done_before_window: 1,
                lead: 0,
                untracked: 0,
            }
        );
        assert!(d.ledger.balances());
        let parts: f64 = d.by_class.values().map(|p| p.excess).sum();
        assert!((parts - d.bits * 3.0).abs() < 1e-9);
        assert_eq!(d.top, vec!["late", "odd", "fast"]);
        assert_eq!(d.provisional, 1);
        // A fast finish is less surprising than a calibrated forecast
        // expects, so its excess is negative.
        assert!(d.by_class[&Class::Slow].excess < 0.0);
    }

    #[test]
    fn nothing_counted_is_zero_drift() {
        let d = drift(&[node("w", Outcome::Waiting, 0, None)], WINDOW_SECS, 0.10);
        assert!(d.bits.abs() < f64::EPSILON);
        assert_eq!(d.top, Vec::<String>::new());
        assert!(d.ledger.balances());
    }

    #[test]
    fn calibration_from_samples_of_the_prior_is_close_to_eighty_percent() {
        let prior = Fit::prior(3600.0, 4.0 * 3600.0, 2.0);
        let mut rng = crate::dist::Rng::new(7);
        let xs: Vec<f64> = (0..200).map(|_| prior.draw(&mut rng)).collect();
        let c = calibrate(&prior, &xs);
        let cov = c.coverage.unwrap();
        assert!((0.70..=0.90).contains(&cov), "{cov}");
        assert!(c.calibrated);
        assert!(c.sharpness > 1.0);
    }

    #[test]
    fn a_prior_that_is_far_too_narrow_is_not_calibrated() {
        // Samples spread over two orders of magnitude, a prior that says
        // nearly every run takes an hour and counts as many observations.
        let prior = Fit::prior(3600.0, 3700.0, 50.0);
        let xs: Vec<f64> = (0..20).map(|i| 600.0 * 1.3f64.powi(i)).collect();
        let c = calibrate(&prior, &xs);
        assert!(c.coverage.unwrap() < 0.70, "{:?}", c.coverage);
        assert!(!c.calibrated);
    }

    #[test]
    fn few_samples_are_never_calibrated() {
        let prior = Fit::prior(3600.0, 4.0 * 3600.0, 2.0);
        assert_eq!(calibrate(&prior, &[3600.0]).coverage, None);
        assert!(!calibrate(&prior, &[3000.0, 3600.0, 4000.0]).calibrated);
    }

    fn line(at: i64, bits: f64) -> DriftLine {
        DriftLine {
            at,
            bits,
            by_class: BTreeMap::new(),
            counted: 1,
            not_verified: 0,
            provisional: 0,
            table_version: TABLE_VERSION,
        }
    }

    #[test]
    fn a_day_is_the_mean_of_its_passes_so_refreshing_more_often_changes_nothing() {
        let d0 = 20_000 * DAY;
        let once = trend(&[line(d0 + 100, 2.0)], d0 + 200, 7);
        let often = trend(
            &[
                line(d0 + 100, 1.0),
                line(d0 + 150, 3.0),
                line(d0 + 160, 2.0),
            ],
            d0 + 200,
            7,
        );
        assert_eq!(once.days[0].bits, often.days[0].bits);
        assert_eq!(often.days[0].passes, 3);
        assert_eq!(often.limits, None);
    }

    #[test]
    fn noise_inside_the_limits_is_no_signal() {
        let d0 = 20_000 * DAY;
        let ls: Vec<DriftLine> = (0..14)
            .map(|i| line(d0 + i * DAY + 60, if i % 2 == 0 { 3.0 } else { 3.2 }))
            .collect();
        let t = trend(&ls, d0 + 14 * DAY, 28);
        assert_eq!(t.days.len(), 14);
        assert!(t.days.iter().all(|d| d.signal.is_none()), "{t:?}");
    }

    #[test]
    fn a_step_below_the_lower_limit_is_a_signal() {
        let d0 = 20_000 * DAY;
        let mut ls: Vec<DriftLine> = (0..14)
            .map(|i| line(d0 + i * DAY + 60, if i % 2 == 0 { 3.0 } else { 3.2 }))
            .collect();
        ls.push(line(d0 + 14 * DAY + 60, 0.5));
        let t = trend(&ls, d0 + 14 * DAY + 120, 28);
        let (lo, _) = t.limits.unwrap();
        assert!(lo > 0.5);
        assert_eq!(
            t.days.last().unwrap().signal.as_deref(),
            Some("below the lower limit")
        );
    }

    #[test]
    fn eight_days_on_one_side_of_the_mean_is_a_signal() {
        let d0 = 20_000 * DAY;
        let ls: Vec<DriftLine> = (0..16)
            .map(|i| {
                let base = if i < 8 { 2.1 } else { 1.5 };
                line(d0 + i * DAY, base + if i % 2 == 0 { 0.2 } else { -0.2 })
            })
            .collect();
        let t = trend(&ls, d0 + 16 * DAY, 28);
        let (lo, hi) = t.limits.unwrap();
        assert!(t.days.iter().all(|d| (lo..=hi).contains(&d.bits)), "{t:?}");
        assert_eq!(t.days[6].signal, None);
        assert_eq!(t.days[7].signal.as_deref(), Some("8 days above the mean"));
        assert_eq!(t.days[15].signal.as_deref(), Some("8 days below the mean"));
    }

    #[test]
    fn other_table_versions_and_old_days_are_left_out() {
        let d0 = 20_000 * DAY;
        let mut old = line(d0, 9.0);
        old.table_version = TABLE_VERSION + 1;
        let t = trend(&[old, line(d0 - 30 * DAY, 9.0), line(d0, 1.0)], d0 + 1, 7);
        assert_eq!(t.days.len(), 1);
        assert!((t.mean - 1.0).abs() < 1e-12);
    }

    #[test]
    fn words_count_odds() {
        assert_eq!(
            in_words(&Surprise::finished(0.05, false)),
            "slower than 19 of 20 of its kind"
        );
        assert_eq!(
            in_words(&Surprise::open(Class::Overdue, 1.0 / 256.0, false)),
            "open longer than 255 of 256 of its kind"
        );
    }
}
