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
use super::reconcile::{NodeStatus, Outcome};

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
}

impl Class {
    /// The word in status lines.
    pub fn word(self) -> &'static str {
        match self {
            Class::Slow => "slow",
            Class::Overdue => "overdue",
            Class::Silent => "silent",
            Class::Unowned => "unowned",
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
/// done_before_window = nodes`.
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
}

impl Ledger {
    /// Whether the parts add up to the nodes.
    pub fn balances(&self) -> bool {
        self.counted + self.unscored + self.waiting + self.not_verified + self.done_before_window
            == self.nodes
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
