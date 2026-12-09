//! The prediction seam (docs/predict.md): one contract every duration
//! model answers, the fitted priors of [`dist`](super::dist) as the
//! predictor that is always there, and the bake-off that scores predictors
//! on a frozen snapshot of history.
//!
//! A predictor takes a [`Request`] (one feature [`Row`] and the durations
//! that had finished before it started) and returns a [`Response`]: the
//! duration at each of [`LEVELS`], and the model's name and version. The
//! work graph reads nothing else from a model, so a model is replaced by
//! naming another one.
//!
//! No I/O: a snapshot and the predictors come in as arguments.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::dist::Fit;

/// Version of the request and response lines.
pub const WIRE_VERSION: u32 = 1;
/// `schema_version` of a snapshot and of a report.
pub const SCHEMA_VERSION: u32 = 1;
/// The probabilities a predictor answers at, in order.
pub const LEVELS: [f64; 9] = [0.01, 0.05, 0.10, 0.25, 0.50, 0.75, 0.90, 0.95, 0.99];
/// The most history one request carries (the most recent samples).
pub const HISTORY_CAP: usize = 200;
/// The name of the predictor that is always there.
pub const PRIORS: &str = "priors";

const P10: usize = 2;
const P90: usize = 6;

/// What a prediction is of. One task exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Task {
    /// The duration of one work item, in seconds.
    Duration,
}

/// Where a kind's durations are read from (docs/workgraph.md).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// The relay's run records.
    Relay,
    /// Merged pull requests, opened to merged.
    Prs,
    /// Successful CI runs.
    Ci,
    /// The graph's own finished nodes.
    Graph,
}

/// A kind's declared prior, in seconds.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PriorSecs {
    /// Median duration.
    pub median: u32,
    /// 90th percentile.
    pub p90: u32,
    /// Observations the prior counts as.
    pub weight: f64,
}

impl PriorSecs {
    fn fit(&self) -> Fit {
        Fit::prior(f64::from(self.median), f64::from(self.p90), self.weight)
    }
}

/// The feature row of one work item (`duration` task, version 1).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Row {
    /// The kind of work.
    pub kind: String,
    /// Where the kind's durations come from.
    pub source: Source,
    /// When the item started (Unix seconds).
    pub started: i64,
    /// The kind's declared prior.
    pub prior: PriorSecs,
}

/// One finished duration of the same kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Sample {
    /// When it finished (Unix seconds); never after the row started.
    pub ended: i64,
    /// How long it took.
    pub secs: i64,
}

/// One request line.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Request {
    /// Always [`WIRE_VERSION`].
    pub v: u32,
    /// Echoed in the response.
    pub id: u64,
    /// What to predict.
    pub task: Task,
    /// The item.
    pub row: Row,
    /// Durations of the row's kind that finished before it started, oldest
    /// first, at most [`HISTORY_CAP`].
    pub history: Vec<Sample>,
    /// The probabilities to answer at.
    pub levels: Vec<f64>,
}

/// Which model answered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Provenance {
    /// The model's name.
    pub name: String,
    /// Its version, as its author names it.
    pub version: String,
    /// The end of the data the model was trained on (Unix seconds), for a
    /// model trained before it is asked. The bake-off does not score such
    /// a model on a row that started before this time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trained_through: Option<i64>,
}

/// One response line.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Response {
    /// Always [`WIRE_VERSION`].
    pub v: u32,
    /// The request's `id`.
    pub id: u64,
    /// The duration (seconds) at each requested level.
    pub quantiles: Vec<f64>,
    /// Which model answered.
    pub model: Provenance,
}

/// Why a prediction was not used.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "kebab-case")]
pub enum Code {
    /// The predictor did not answer.
    PredictBackendFailed,
    /// The answer is not a distribution: wrong version, id or length, or
    /// quantiles that are not finite, positive and non-decreasing.
    PredictBadResponse,
    /// The model was trained on data from after the row started.
    PredictLeak,
    /// The snapshot is not the one its id names, or its rows are out of
    /// order, of an undeclared kind or of no length.
    PredictBadSnapshot,
}

impl Code {
    /// The code as printed.
    pub fn as_str(self) -> &'static str {
        match self {
            Code::PredictBackendFailed => "predict-backend-failed",
            Code::PredictBadResponse => "predict-bad-response",
            Code::PredictLeak => "predict-leak",
            Code::PredictBadSnapshot => "predict-bad-snapshot",
        }
    }
}

/// A prediction that was not used, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    /// The code.
    pub code: Code,
    /// One line.
    pub why: String,
}

impl Refused {
    fn new(code: Code, why: impl Into<String>) -> Refused {
        Refused {
            code,
            why: why.into(),
        }
    }
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code.as_str(), self.why)
    }
}

/// Anything that answers a [`Request`].
pub trait Predictor {
    /// The name it is configured and reported under.
    fn name(&self) -> &str;
    /// Answer one request.
    fn predict(&mut self, req: &Request) -> Result<Response, Refused>;
}

/// A checked predictive distribution: the duration at each level.
#[derive(Debug, Clone, PartialEq)]
pub struct Quantiles {
    levels: Vec<f64>,
    secs: Vec<f64>,
}

impl Quantiles {
    /// The response's distribution, when it answers the request.
    pub fn check(req: &Request, resp: &Response) -> Result<Quantiles, Refused> {
        let bad = |why: String| Err(Refused::new(Code::PredictBadResponse, why));
        if resp.v != WIRE_VERSION {
            return bad(format!("version {}, expected {WIRE_VERSION}", resp.v));
        }
        if resp.id != req.id {
            return bad(format!("id {}, expected {}", resp.id, req.id));
        }
        if resp.quantiles.len() != req.levels.len() {
            return bad(format!(
                "{} quantiles for {} levels",
                resp.quantiles.len(),
                req.levels.len()
            ));
        }
        let q = &resp.quantiles;
        if q.iter().any(|x| !x.is_finite() || *x <= 0.0) || q.windows(2).any(|w| w[0] > w[1]) {
            return bad("quantiles must be finite, positive and non-decreasing".into());
        }
        if resp
            .model
            .trained_through
            .is_some_and(|t| t > req.row.started)
        {
            return Err(Refused::new(
                Code::PredictLeak,
                format!(
                    "{} {} was trained on data from after the row started",
                    resp.model.name, resp.model.version
                ),
            ));
        }
        Ok(Quantiles {
            levels: req.levels.clone(),
            secs: q.clone(),
        })
    }

    /// The duration at the `i`th level.
    pub fn at(&self, i: usize) -> f64 {
        self.secs[i]
    }

    /// The probability that the duration exceeds `t` seconds: linear in
    /// the logarithm of the duration between levels; outside them the
    /// nearest level holds.
    pub fn survival(&self, t: f64) -> f64 {
        let (first, last) = (0, self.secs.len() - 1);
        if t <= self.secs[first] {
            return 1.0 - self.levels[first];
        }
        if t >= self.secs[last] {
            return 1.0 - self.levels[last];
        }
        let i = self.secs.partition_point(|q| *q <= t);
        let (lo, hi) = (self.secs[i - 1].ln(), self.secs[i].ln());
        let share = if hi > lo {
            (t.ln() - lo) / (hi - lo)
        } else {
            1.0
        };
        1.0 - (self.levels[i - 1] + share * (self.levels[i] - self.levels[i - 1]))
    }
}

/// Ask `primary`; when it does not give a distribution, the priors answer.
/// The refusal says why the primary's answer was not used.
pub fn answer(
    primary: &mut dyn Predictor,
    req: &Request,
) -> (Quantiles, Provenance, Option<Refused>) {
    let refused = match primary
        .predict(req)
        .and_then(|r| Quantiles::check(req, &r).map(|q| (q, r.model)))
    {
        Ok((q, model)) => return (q, model, None),
        Err(e) => e,
    };
    let resp = Priors::response(req);
    let q = Quantiles {
        levels: req.levels.clone(),
        secs: resp.quantiles,
    };
    (q, resp.model, Some(refused))
}

fn samples(req: &Request) -> Vec<f64> {
    #[allow(clippy::cast_precision_loss)]
    req.history.iter().map(|s| s.secs as f64).collect()
}

/// The fitted priors (docs/workgraph.md): the kind's prior updated by the
/// request's history. It always answers.
#[derive(Debug, Clone, Copy, Default)]
pub struct Priors;

impl Priors {
    fn response(req: &Request) -> Response {
        let fit = req.row.prior.fit().update(&samples(req));
        Response {
            v: WIRE_VERSION,
            id: req.id,
            quantiles: req.levels.iter().map(|p| fit.quantile(*p)).collect(),
            model: Provenance {
                name: PRIORS.into(),
                version: "1".into(),
                trained_through: None,
            },
        }
    }
}

impl Predictor for Priors {
    fn name(&self) -> &'static str {
        PRIORS
    }
    fn predict(&mut self, req: &Request) -> Result<Response, Refused> {
        Ok(Priors::response(req))
    }
}

/// The history's own quantiles, with no model of their shape. With fewer
/// than [`Empirical::MIN`] samples it gives the priors' answer.
#[derive(Debug, Clone, Copy, Default)]
pub struct Empirical;

impl Empirical {
    /// The fewest samples it answers from.
    pub const MIN: usize = 10;
}

impl Predictor for Empirical {
    fn name(&self) -> &'static str {
        "empirical"
    }
    fn predict(&mut self, req: &Request) -> Result<Response, Refused> {
        let mut xs: Vec<f64> = samples(req).into_iter().filter(|s| *s > 0.0).collect();
        let mut resp = Priors::response(req);
        if xs.len() >= Self::MIN {
            xs.sort_by(f64::total_cmp);
            #[allow(
                clippy::cast_precision_loss,
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss
            )]
            let at = |p: f64| {
                let h = (xs.len() - 1) as f64 * p;
                let (lo, hi) = (h.floor() as usize, h.ceil() as usize);
                xs[lo] + (h - h.floor()) * (xs[hi] - xs[lo])
            };
            resp.quantiles = req.levels.iter().map(|p| at(*p)).collect();
        }
        resp.model = Provenance {
            name: self.name().into(),
            version: "1".into(),
            trained_through: None,
        };
        Ok(resp)
    }
}

/// The fitted priors with recent history weighing more: the newest
/// sample counts fully and each older one by half again every
/// `half_life` samples, so a kind whose durations have moved is
/// predicted from where they are now. With no history it gives the
/// priors' answer.
#[derive(Debug, Clone, Copy)]
pub struct Recent {
    /// Samples, counted back from the newest, after which a sample
    /// counts half.
    pub half_life: f64,
}

impl Default for Recent {
    fn default() -> Recent {
        Recent { half_life: 10.0 }
    }
}

impl Predictor for Recent {
    fn name(&self) -> &'static str {
        "recent"
    }
    fn predict(&mut self, req: &Request) -> Result<Response, Refused> {
        let xs = samples(req);
        let newest = xs.len().saturating_sub(1);
        #[allow(clippy::cast_precision_loss)]
        let weighted: Vec<(f64, f64)> = xs
            .iter()
            .enumerate()
            .map(|(i, s)| (*s, 0.5f64.powf((newest - i) as f64 / self.half_life)))
            .collect();
        let fit = req.row.prior.fit().update_weighted(&weighted);
        Ok(Response {
            v: WIRE_VERSION,
            id: req.id,
            quantiles: req.levels.iter().map(|p| fit.quantile(*p)).collect(),
            model: Provenance {
                name: self.name().into(),
                version: format!("1 (half-life {} samples)", self.half_life),
                trained_through: None,
            },
        })
    }
}

/// One kind in a snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SnapshotKind {
    /// Where its durations were read from.
    pub source: Source,
    /// Its declared prior.
    pub prior: PriorSecs,
}

/// One finished work item in a snapshot.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SnapshotRow {
    /// When it finished (Unix seconds).
    pub ended: i64,
    /// When it started.
    pub started: i64,
    /// Its kind.
    pub kind: String,
}

/// `predict-snapshot.v1`: finished work, frozen. `id` is the SHA-256 of
/// the kinds and rows, so a report names exactly the history it scored.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    /// Always 1.
    pub schema_version: u32,
    /// SHA-256 of `task`, `kinds` and `rows` as compact JSON, lowercase hex.
    pub id: String,
    /// What the rows are durations of.
    pub task: Task,
    /// The kinds the rows name.
    pub kinds: BTreeMap<String, SnapshotKind>,
    /// Finished items, ordered by `ended`, then `started`, then `kind`.
    pub rows: Vec<SnapshotRow>,
}

impl Snapshot {
    /// Freeze these kinds and rows: the rows sorted, the id computed.
    pub fn freeze(kinds: BTreeMap<String, SnapshotKind>, mut rows: Vec<SnapshotRow>) -> Snapshot {
        rows.sort();
        let mut s = Snapshot {
            schema_version: SCHEMA_VERSION,
            id: String::new(),
            task: Task::Duration,
            kinds,
            rows,
        };
        s.id = s.content_id();
        s
    }

    fn content_id(&self) -> String {
        let content = serde_json::to_vec(&(&self.task, &self.kinds, &self.rows))
            .expect("a snapshot serializes");
        foremain_core::converge::sha256_hex(&content)
    }

    /// Refuse a snapshot that is not the one its id names, has rows out of
    /// order, a row of an undeclared kind, or a row that did not take time.
    pub fn verify(&self) -> Result<(), Refused> {
        let bad = |why: String| Err(Refused::new(Code::PredictBadSnapshot, why));
        if self.schema_version != SCHEMA_VERSION {
            return bad(format!("schema_version {}", self.schema_version));
        }
        if let Some(r) = self.rows.iter().find(|r| !self.kinds.contains_key(&r.kind)) {
            return bad(format!("a row names the undeclared kind {}", r.kind));
        }
        if self.rows.iter().any(|r| r.ended <= r.started) {
            return bad("a row ended at or before it started".into());
        }
        if self.rows.windows(2).any(|w| w[0] > w[1]) {
            return bad("rows are not in order".into());
        }
        let id = self.content_id();
        if id != self.id {
            return bad(format!(
                "the content's id is {id}, the file says {}",
                self.id
            ));
        }
        Ok(())
    }

    /// The request for row `i`: its features and the durations of its kind
    /// that had finished by the time it started.
    pub fn request(&self, i: usize) -> Request {
        let row = &self.rows[i];
        let kind = self.kinds[&row.kind];
        // Rows are ordered by `ended`, so everything that had finished when
        // this one started is a prefix.
        let mut history: Vec<Sample> = self.rows[..i]
            .iter()
            .filter(|r| r.kind == row.kind && r.ended <= row.started)
            .map(|r| Sample {
                ended: r.ended,
                secs: r.ended - r.started,
            })
            .collect();
        if history.len() > HISTORY_CAP {
            history.drain(..history.len() - HISTORY_CAP);
        }
        Request {
            v: WIRE_VERSION,
            id: i as u64,
            task: self.task,
            row: Row {
                kind: row.kind.clone(),
                source: kind.source,
                started: row.started,
                prior: kind.prior,
            },
            history,
            levels: LEVELS.to_vec(),
        }
    }
}

/// How a bake-off splits and judges.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Rules {
    /// The share of rows, the latest to finish, that are scored.
    pub test_share: f64,
    /// How far below the priors' quantile loss a predictor's must be
    /// (0.10 is ten percent) before the verdict names it.
    pub margin: f64,
    /// The fewest scored rows a verdict other than the priors needs.
    pub min_rows: usize,
    /// The share of outcomes that must fall between a predictor's P10 and
    /// P90: lowest and highest.
    pub coverage: [f64; 2],
}

impl Default for Rules {
    fn default() -> Rules {
        Rules {
            test_share: 0.3,
            margin: 0.10,
            min_rows: 50,
            coverage: [0.70, 0.90],
        }
    }
}

/// One predictor's scores over a set of rows. Lower loss is better.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Score {
    /// Rows scored.
    pub rows: usize,
    /// Rows on which the predictor's answer was refused and the priors'
    /// was scored in its place.
    pub fallbacks: usize,
    /// Mean pinball loss over the levels, on the logarithm of the seconds:
    /// a discrete form of the continuous ranked probability score.
    pub quantile_loss: f64,
    /// Share of outcomes between P10 and P90; 0.80 when calibrated.
    pub coverage: f64,
    /// Brier score of "the item takes longer than its kind's declared
    /// P90", the overrun the work graph probes on.
    pub overrun_brier: f64,
    /// Share of outcomes at or below each level's quantile; equal to the
    /// level when calibrated.
    pub calibration: Vec<f64>,
}

/// One predictor in a report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Scored {
    /// The predictor's name.
    pub name: String,
    /// The models that answered, by name and version.
    pub models: Vec<Provenance>,
    /// Refusals by code.
    pub refused: BTreeMap<Code, usize>,
    /// Over every scored row.
    pub overall: Score,
    /// Per kind.
    pub kinds: BTreeMap<String, Score>,
}

/// What a bake-off concludes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Verdict {
    /// The predictor to use: `priors` unless another passed every rule.
    #[serde(rename = "use")]
    pub use_: String,
    /// One line per predictor other than the priors: what it did and the
    /// first rule it failed, if any.
    pub because: Vec<String>,
}

/// `predict-report.v1`: the outcome of one bake-off.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Report {
    /// Always 1.
    pub schema_version: u32,
    /// The snapshot's id.
    pub snapshot: String,
    /// The task.
    pub task: Task,
    /// The rules applied.
    pub rules: Rules,
    /// Rows in the snapshot.
    pub rows: usize,
    /// Rows scored.
    pub scored: usize,
    /// The levels of each calibration list.
    pub levels: Vec<f64>,
    /// Each predictor, the priors first.
    pub predictors: Vec<Scored>,
    /// The predictor with the lowest quantile loss, per kind.
    pub best: BTreeMap<String, String>,
    /// The conclusion.
    pub verdict: Verdict,
}

#[derive(Default)]
struct Tally {
    rows: usize,
    fallbacks: usize,
    loss: f64,
    covered: usize,
    brier: f64,
    below: [usize; LEVELS.len()],
}

impl Tally {
    #[allow(clippy::cast_precision_loss)]
    fn add(&mut self, q: &Quantiles, secs: f64, p90: f64, fell_back: bool) {
        self.rows += 1;
        self.fallbacks += usize::from(fell_back);
        let y = secs.ln();
        for (i, p) in LEVELS.iter().enumerate() {
            let d = y - q.at(i).ln();
            self.loss += if d >= 0.0 { p * d } else { (p - 1.0) * d } / LEVELS.len() as f64;
            self.below[i] += usize::from(secs <= q.at(i));
        }
        self.covered += usize::from(q.at(P10) <= secs && secs <= q.at(P90));
        self.brier += (q.survival(p90) - f64::from(u8::from(secs > p90))).powi(2);
    }

    #[allow(clippy::cast_precision_loss)]
    fn score(&self) -> Score {
        let n = self.rows.max(1) as f64;
        Score {
            rows: self.rows,
            fallbacks: self.fallbacks,
            quantile_loss: self.loss / n,
            coverage: self.covered as f64 / n,
            overrun_brier: self.brier / n,
            calibration: self.below.iter().map(|b| *b as f64 / n).collect(),
        }
    }
}

/// Score each predictor, and the priors, on the latest rows of a snapshot.
///
/// The rows are in order of finishing. The latest `test_share` of them are
/// scored; each is predicted from its own features and the durations that
/// had finished before it started, so no answer sees its own outcome or a
/// later one. A refused answer is scored as the priors' answer, as it
/// would be in use.
pub fn bake_off(
    snap: &Snapshot,
    candidates: &mut [Box<dyn Predictor>],
    rules: &Rules,
) -> Result<Report, Refused> {
    snap.verify()?;
    let n = snap.rows.len();
    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss
    )]
    let scored = ((n as f64 * rules.test_share.clamp(0.0, 1.0)).ceil() as usize).min(n);

    let mut priors: Box<dyn Predictor> = Box::new(Priors);
    let all = std::iter::once(&mut priors).chain(candidates.iter_mut());
    let mut predictors = Vec::new();
    for p in all {
        let (mut overall, mut kinds) = (Tally::default(), BTreeMap::<&str, Tally>::new());
        let (mut models, mut refused) = (Vec::new(), BTreeMap::new());
        for i in n - scored..n {
            let req = snap.request(i);
            let (q, model, why) = answer(p.as_mut(), &req);
            if let Some(r) = &why {
                *refused.entry(r.code).or_insert(0) += 1;
            } else if !models.contains(&model) {
                models.push(model);
            }
            let row = &snap.rows[i];
            #[allow(clippy::cast_precision_loss)]
            let secs = (row.ended - row.started) as f64;
            let p90 = f64::from(req.row.prior.p90);
            overall.add(&q, secs, p90, why.is_some());
            kinds
                .entry(row.kind.as_str())
                .or_default()
                .add(&q, secs, p90, why.is_some());
        }
        predictors.push(Scored {
            name: p.name().to_owned(),
            models,
            refused,
            overall: overall.score(),
            kinds: kinds
                .into_iter()
                .map(|(k, t)| (k.to_owned(), t.score()))
                .collect(),
        });
    }

    let mut best = BTreeMap::new();
    for kind in predictors[0].kinds.keys() {
        let winner = predictors
            .iter()
            .min_by(|a, b| {
                a.kinds[kind]
                    .quantile_loss
                    .total_cmp(&b.kinds[kind].quantile_loss)
            })
            .expect("the priors are always scored");
        best.insert(kind.clone(), winner.name.clone());
    }
    let verdict = verdict(&predictors, rules);
    Ok(Report {
        schema_version: SCHEMA_VERSION,
        snapshot: snap.id.clone(),
        task: snap.task,
        rules: *rules,
        rows: n,
        scored,
        levels: LEVELS.to_vec(),
        predictors,
        best,
        verdict,
    })
}

/// The stop rule: the priors stay unless a predictor has enough scored
/// rows, a quantile loss below the priors' by the margin, a P10 to P90
/// coverage inside the band and an overrun score no worse than the
/// priors'. Among those that pass, the lowest loss.
fn verdict(predictors: &[Scored], rules: &Rules) -> Verdict {
    let base = &predictors[0].overall;
    let mut because = Vec::new();
    let mut winner: Option<&Scored> = None;
    for p in &predictors[1..] {
        let s = &p.overall;
        let gain = if base.quantile_loss > 0.0 {
            1.0 - s.quantile_loss / base.quantile_loss
        } else {
            0.0
        };
        let failed = if s.rows < rules.min_rows {
            Some(format!("{} scored rows, {} needed", s.rows, rules.min_rows))
        } else if gain < rules.margin {
            Some(format!("{:.0}% needed", rules.margin * 100.0))
        } else if s.coverage < rules.coverage[0] || s.coverage > rules.coverage[1] {
            Some(format!(
                "P10 to P90 holds {:.0}% of outcomes, outside {:.0}% to {:.0}%",
                s.coverage * 100.0,
                rules.coverage[0] * 100.0,
                rules.coverage[1] * 100.0
            ))
        } else if s.overrun_brier > base.overrun_brier {
            Some("its overrun score is worse than the priors'".into())
        } else {
            None
        };
        let line = format!(
            "{}: quantile loss {:+.1}% against the priors",
            p.name,
            -gain * 100.0
        );
        if let Some(why) = failed {
            because.push(format!("{line}; not used: {why}"));
        } else {
            because.push(format!("{line}; passes every rule"));
            if winner.is_none_or(|w| s.quantile_loss < w.overall.quantile_loss) {
                winner = Some(p);
            }
        }
    }
    Verdict {
        use_: winner.map_or(PRIORS, |w| w.name.as_str()).to_owned(),
        because,
    }
}

impl Report {
    /// The report as a person reads it.
    pub fn text(&self) -> String {
        let mut out = format!(
            "snapshot {}\n{} rows, the latest {} scored\n\n",
            &self.snapshot[..12.min(self.snapshot.len())],
            self.rows,
            self.scored
        );
        let line = |out: &mut String, scope: &str, name: &str, s: &Score| {
            out.push_str(&format!(
                "{scope:<12} {name:<12} {:>5} {:>9.4} {:>8.0}% {:>9.4} {:>9}\n",
                s.rows,
                s.quantile_loss,
                s.coverage * 100.0,
                s.overrun_brier,
                s.fallbacks
            ));
        };
        out.push_str(&format!(
            "{:<12} {:<12} {:>5} {:>9} {:>9} {:>9} {:>9}\n",
            "kind", "predictor", "rows", "loss", "P10-P90", "overrun", "fallbacks"
        ));
        for p in &self.predictors {
            line(&mut out, "all", &p.name, &p.overall);
        }
        for kind in self.best.keys() {
            for p in &self.predictors {
                line(&mut out, kind, &p.name, &p.kinds[kind]);
            }
        }
        out.push_str("\ncalibration: share of outcomes at or below each quantile\n");
        out.push_str(&format!("{:<12}", "level"));
        for l in &self.levels {
            out.push_str(&format!(" {l:>5.2}"));
        }
        out.push('\n');
        for p in &self.predictors {
            out.push_str(&format!("{:<12}", p.name));
            for c in &p.overall.calibration {
                out.push_str(&format!(" {c:>5.2}"));
            }
            out.push('\n');
        }
        out.push_str("\nlowest loss by kind:");
        for (kind, name) in &self.best {
            out.push_str(&format!(" {kind} {name};"));
        }
        out.pop();
        out.push('\n');
        for b in &self.verdict.because {
            out.push_str(&format!("{b}\n"));
        }
        out.push_str(&format!("use: {}\n", self.verdict.use_));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::super::dist::Rng;
    use super::*;

    const PRIOR: PriorSecs = PriorSecs {
        median: 3600,
        p90: 7200,
        weight: 2.0,
    };

    /// `n` items of one kind, one starting each hour, log-normal around
    /// `median` seconds.
    fn snapshot(n: i64, median: f64, sigma: f64) -> Snapshot {
        let mut rng = Rng::new(11);
        let rows = (0..n)
            .map(|i| {
                let started = 1_700_000_000 + i * 3600;
                #[allow(clippy::cast_possible_truncation)]
                let secs = (median.ln() + sigma * rng.normal()).exp().max(1.0) as i64;
                SnapshotRow {
                    ended: started + secs,
                    started,
                    kind: "job".into(),
                }
            })
            .collect();
        let kind = SnapshotKind {
            source: Source::Relay,
            prior: PRIOR,
        };
        Snapshot::freeze([("job".to_owned(), kind)].into(), rows)
    }

    /// A predictor that answers with fixed quantiles, or not at all.
    struct Fixed(Option<Vec<f64>>, Option<i64>);

    impl Predictor for Fixed {
        fn name(&self) -> &'static str {
            "fixed"
        }
        fn predict(&mut self, req: &Request) -> Result<Response, Refused> {
            let Some(q) = &self.0 else {
                return Err(Refused::new(Code::PredictBackendFailed, "no answer"));
            };
            Ok(Response {
                v: WIRE_VERSION,
                id: req.id,
                quantiles: q.clone(),
                model: Provenance {
                    name: "fixed".into(),
                    version: "0".into(),
                    trained_through: self.1,
                },
            })
        }
    }

    #[test]
    fn the_priors_answer_with_the_fit_the_work_graph_uses() {
        let snap = snapshot(40, 900.0, 0.3);
        let req = snap.request(39);
        assert_eq!(req.history.len(), 39);
        let resp = Priors.predict(&req).unwrap();
        let xs = samples(&req);
        let fit = Fit::prior(3600.0, 7200.0, 2.0).update(&xs);
        assert_eq!(resp.quantiles[4].to_bits(), fit.quantile(0.5).to_bits());
        let q = Quantiles::check(&req, &resp).unwrap();
        for t in [600.0, 900.0, 1200.0] {
            assert!((q.survival(t) - fit.survival(t)).abs() < 0.02, "{t}");
        }
    }

    #[test]
    fn equal_weights_give_the_unweighted_fit() {
        let xs = [600.0, 900.0, 1300.0, 0.0, 2000.0];
        let pairs: Vec<(f64, f64)> = xs.iter().map(|x| (*x, 1.0)).collect();
        let prior = Fit::prior(3600.0, 7200.0, 2.0);
        assert_eq!(prior.update(&xs), prior.update_weighted(&pairs));
        // A weight of zero leaves the sample out.
        let mut dropped = pairs.clone();
        dropped.push((50_000.0, 0.0));
        assert_eq!(prior.update(&xs), prior.update_weighted(&dropped));
    }

    #[test]
    fn recent_follows_durations_that_have_moved() {
        // Forty items took 300 seconds, then twenty took 3,000.
        let mut snap = snapshot(61, 300.0, 0.1);
        for r in &mut snap.rows[40..] {
            r.ended = r.started + 3000;
        }
        let snap = Snapshot::freeze(snap.kinds, snap.rows);
        let req = snap.request(60);
        let p50 = |p: &mut dyn Predictor| p.predict(&req).unwrap().quantiles[4];
        let (priors, recent) = (p50(&mut Priors), p50(&mut Recent::default()));
        assert!(priors < 1000.0, "{priors}");
        assert!(recent > 1500.0, "{recent}");
        // With no history it is the priors.
        let first = snap.request(0);
        assert_eq!(
            Recent::default().predict(&first).unwrap().quantiles,
            Priors.predict(&first).unwrap().quantiles
        );
    }

    #[test]
    fn a_request_holds_only_what_had_finished_when_its_row_started() {
        let snap = snapshot(300, 5.0 * 3600.0, 0.5);
        for i in [0, 7, 150, 299] {
            let req = snap.request(i);
            assert!(req.history.iter().all(|s| s.ended <= req.row.started));
            assert!(req.history.len() <= HISTORY_CAP);
            assert!(req.history.windows(2).all(|w| w[0].ended <= w[1].ended));
        }
        // Items take about five hours and start hourly: the few just before
        // row 150 are still running and are left out.
        assert!(snap.request(150).history.len() < 149);
        assert_eq!(snap.request(299).history.len(), HISTORY_CAP);
    }

    #[test]
    fn a_bad_or_missing_answer_is_refused_and_the_priors_answer() {
        let snap = snapshot(30, 900.0, 0.3);
        let req = snap.request(29);
        let priors = Priors.predict(&req).unwrap().quantiles;
        let good: Vec<f64> = (1..=9).map(|i| f64::from(i) * 100.0).collect();
        let mut down = good.clone();
        down.swap(2, 3);
        let after = Some(req.row.started + 1);
        for (mut p, code) in [
            (Fixed(None, None), Code::PredictBackendFailed),
            (Fixed(Some(vec![1.0; 3]), None), Code::PredictBadResponse),
            (Fixed(Some(down), None), Code::PredictBadResponse),
            (
                Fixed(Some(vec![f64::NAN; 9]), None),
                Code::PredictBadResponse,
            ),
            (Fixed(Some(good.clone()), after), Code::PredictLeak),
        ] {
            let (q, model, why) = answer(&mut p, &req);
            assert_eq!(why.unwrap().code, code);
            assert_eq!(model.name, PRIORS);
            assert_eq!(q.secs, priors);
        }
        let (q, model, why) = answer(&mut Fixed(Some(good.clone()), None), &req);
        assert_eq!((why, model.name.as_str()), (None, "fixed"));
        assert_eq!(q.secs, good);
    }

    #[test]
    fn a_changed_snapshot_is_refused() {
        let snap = snapshot(20, 900.0, 0.3);
        snap.verify().unwrap();
        let mut edited = snap.clone();
        edited.rows[3].started -= 60;
        assert_eq!(edited.verify().unwrap_err().code, Code::PredictBadSnapshot);
        let mut unordered = snap.clone();
        unordered.rows.swap(0, 1);
        assert!(bake_off(&unordered, &mut [], &Rules::default()).is_err());
        let again = Snapshot::freeze(snap.kinds.clone(), {
            let mut r = snap.rows.clone();
            r.reverse();
            r
        });
        assert_eq!(again, snap);
    }

    #[test]
    fn a_better_predictor_is_named_and_a_worse_or_thin_one_is_not() {
        // The prior says an hour; the work takes fifteen minutes, tightly.
        // The priors' heavy tails cost them; the true quantiles win.
        let snap = snapshot(400, 900.0, 0.2);
        let z = [
            -2.326, -1.645, -1.282, -0.674, 0.0, 0.674, 1.282, 1.645, 2.326,
        ];
        let truth: Vec<f64> = z.iter().map(|z| (900f64.ln() + 0.2 * z).exp()).collect();
        let rules = Rules::default();

        let mut c: Vec<Box<dyn Predictor>> = vec![Box::new(Fixed(Some(truth.clone()), None))];
        let r = bake_off(&snap, &mut c, &rules).unwrap();
        assert_eq!((r.rows, r.scored), (400, 120));
        assert_eq!(r.predictors[0].name, PRIORS);
        assert!(r.predictors[1].overall.quantile_loss < r.predictors[0].overall.quantile_loss);
        assert!((r.predictors[1].overall.coverage - 0.8).abs() < 0.08);

        // Far too wide: worse than the priors.
        let wide: Vec<f64> = z.iter().map(|z| (900f64.ln() + 3.0 * z).exp()).collect();
        let mut c: Vec<Box<dyn Predictor>> = vec![Box::new(Fixed(Some(wide), None))];
        let r = bake_off(&snap, &mut c, &rules).unwrap();
        assert_eq!(r.verdict.use_, PRIORS);

        // Good, but on too few rows.
        let thin = Rules {
            min_rows: 500,
            ..rules
        };
        let mut c: Vec<Box<dyn Predictor>> = vec![Box::new(Fixed(Some(truth), None))];
        let r = bake_off(&snap, &mut c, &thin).unwrap();
        assert_eq!(r.verdict.use_, PRIORS);
        assert!(
            r.verdict.because[0].contains("500 needed"),
            "{:?}",
            r.verdict
        );

        // A predictor that never answers scores exactly as the priors.
        let mut c: Vec<Box<dyn Predictor>> = vec![Box::new(Fixed(None, None))];
        let r = bake_off(&snap, &mut c, &rules).unwrap();
        assert_eq!(r.predictors[1].overall.fallbacks, 120);
        assert_eq!(r.predictors[1].refused[&Code::PredictBackendFailed], 120);
        assert_eq!(
            r.predictors[1].overall.quantile_loss.to_bits(),
            r.predictors[0].overall.quantile_loss.to_bits()
        );
        assert_eq!(r.verdict.use_, PRIORS);
    }

    #[test]
    fn the_wire_lines_are_the_documented_shape() {
        let snap = snapshot(12, 900.0, 0.3);
        let mut req = snap.request(11);
        req.history.truncate(1);
        let v = serde_json::to_value(&req).unwrap();
        assert_eq!(v["task"], "duration");
        assert_eq!(v["row"]["source"], "relay");
        assert_eq!(v["row"]["prior"]["median"], 3600);
        assert_eq!(v["levels"].as_array().unwrap().len(), 9);
        let line = r#"{"v":1,"id":11,"quantiles":[1,2,3,4,5,6,7,8,9],"model":{"name":"m","version":"2026.1"}}"#;
        let resp: Response = serde_json::from_str(line).unwrap();
        assert!(Quantiles::check(&req, &resp).is_ok());
        assert_eq!(
            serde_json::to_value(Code::PredictBadResponse).unwrap(),
            Code::PredictBadResponse.as_str()
        );
    }
}
