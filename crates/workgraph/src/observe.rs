//! What coordination was observed, and what it teaches (design 51.4,
//! 51.5): block starts and ends and exchanges as events, the counts they
//! add to each kind, edge and owner pair, and each edge's surprise.
//!
//! The model is counts only, so it can be rebuilt from the events: a kind
//! or an edge holds blocks and hours without one, an owner pair holds
//! exchanges and hours both were live, and a kind holds the lengths of its
//! finished blocks. Counts lose half their weight every
//! [`HALF_LIFE_DAYS`]; the priors of 51.2 never decay.
//!
//! No I/O: the caller reads the sources, appends the events and stores the
//! model.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::coupling::{Beta, Rate, SubKind, wait_prior};
use super::dist::{Fit, ln_gamma};

/// `schema_version` of `model.json`.
pub const MODEL_VERSION: u32 = 1;
/// Days after which an observed count weighs half.
pub const HALF_LIFE_DAYS: f64 = 30.0;
/// Length of the window an edge is scored over, seconds.
pub const SCORE_WINDOW: i64 = 86_400;
/// Share of scored windows that should fall inside the 90% interval.
pub const COVERAGE_GOAL: f64 = 0.90;
/// Coverage below which a kind is provisional.
pub const PROVISIONAL_BELOW: f64 = 0.80;
/// Scored days a kind needs before it holds work back.
pub const PROVISIONAL_UNTIL: u32 = 10;
/// Decayed blocks plus hours below which an idle edge is dropped.
pub const FORGET_BELOW: f64 = 0.1;
/// Finished block lengths kept per kind.
pub const WAITS_KEPT: usize = 500;

const HOUR: f64 = 3600.0;
const DAY: f64 = 86_400.0;

/// Whether a block began or ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mark {
    /// It began.
    Start,
    /// It ended.
    End,
}

/// One line of `events.jsonl`: what was counted, and where it was read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    /// A node began or stopped waiting on an edge.
    Block {
        /// Unix seconds.
        at: i64,
        /// The edge, by [`edge_key`] or [`queue_key`].
        edge: String,
        /// Its kind.
        kind: SubKind,
        /// Start or end.
        mark: Mark,
        /// Where it was read: `pr`, `queue`, `lock`, `bus` or `events`.
        source: String,
        /// The evidence, in words.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        detail: String,
    },
    /// Messages between two owners with no gap over 10 minutes.
    Exchange {
        /// Unix seconds of its first message.
        at: i64,
        /// The pair, by [`pair_key`].
        pair: String,
        /// Where it was read.
        source: String,
    },
    /// A window that was scored: the counts a lost model is rebuilt from.
    Scored(Score),
}

impl Event {
    /// When it happened; for a scored window, when it ended.
    pub fn at(&self) -> i64 {
        match self {
            Event::Block { at, .. } | Event::Exchange { at, .. } => *at,
            Event::Scored(s) => s.to,
        }
    }
}

/// Blocks and hours without one, observed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Counts {
    /// Blocks begun.
    pub blocks: f64,
    /// Hours that were trials and saw no block begin.
    pub hours: f64,
}

impl Counts {
    fn scale(&mut self, f: f64) {
        self.blocks *= f;
        self.hours *= f;
    }

    /// This prior with these counts added.
    pub fn on(&self, prior: Beta) -> Beta {
        Beta {
            a: prior.a + self.blocks,
            b: prior.b + self.hours,
        }
    }
}

/// The current scoring window of one edge or pair.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Day {
    /// When it began.
    pub from: i64,
    /// The estimate when it began: `a`, `b` for an edge, shape and rate
    /// for a pair.
    pub before: (f64, f64),
    /// Events in it: blocks or exchanges.
    pub count: f64,
    /// Trial hours in it.
    pub hours: f64,
}

/// A block that has not ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Open {
    /// When it began.
    pub at: i64,
    /// The source that saw it begin.
    pub source: String,
}

/// One edge: a node waiting on another node or on a queue substrate.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EdgeState {
    /// Its kind's word.
    pub kind: SubKind,
    /// Observed.
    pub counts: Counts,
    /// Its open block.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open: Option<Open>,
    /// The window being scored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub day: Option<Day>,
}

/// Exchanges between two owners.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PairState {
    /// Exchanges.
    pub exchanges: f64,
    /// Hours both were live.
    pub hours: f64,
    /// The window being scored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub day: Option<Day>,
}

/// How often a kind's scored windows fell inside their interval.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Coverage {
    /// Windows scored.
    pub scored: u32,
    /// Of those, inside the 90% interval.
    pub inside: u32,
    /// Days (UTC) on which at least one was scored.
    pub days: u32,
    /// The last such day, in days since 1970.
    pub last_day: i64,
}

impl Coverage {
    /// The share inside, when any was scored.
    pub fn share(&self) -> Option<f64> {
        (self.scored > 0).then(|| f64::from(self.inside) / f64::from(self.scored))
    }

    /// Fewer than [`PROVISIONAL_UNTIL`] scored days, or a share inside
    /// below [`PROVISIONAL_BELOW`]: it holds no work back (51.5).
    pub fn provisional(&self) -> bool {
        self.days < PROVISIONAL_UNTIL || self.share().is_none_or(|s| s < PROVISIONAL_BELOW)
    }

    fn count(&mut self, s: &Score) {
        self.scored += 1;
        self.inside += u32::from(!s.surprising());
        let day = s.to.div_euclid(SCORE_WINDOW);
        if self.days == 0 || day > self.last_day {
            self.days += 1;
            self.last_day = day;
        }
    }
}

/// `model.json` (51.9).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Model {
    /// Always [`MODEL_VERSION`].
    pub schema_version: u32,
    /// When the counts were last decayed and added to.
    pub updated: i64,
    /// Per kind.
    pub kinds: BTreeMap<SubKind, Counts>,
    /// Per edge, by [`edge_key`] or [`queue_key`].
    pub edges: BTreeMap<String, EdgeState>,
    /// Per owner pair, by [`pair_key`].
    pub pairs: BTreeMap<String, PairState>,
    /// Finished block lengths per kind: (seconds, when it ended).
    pub waits: BTreeMap<SubKind, Vec<(f64, i64)>>,
    /// Per kind, edges only.
    pub coverage: BTreeMap<SubKind, Coverage>,
    /// Exchanges, all pairs.
    pub talk_coverage: Coverage,
    /// What the readers remember between passes.
    #[serde(default)]
    pub readers: super::signals::Readers,
}

/// The key of a pair edge in one direction.
pub fn edge_key(waiting: &str, other: &str, kind: SubKind) -> String {
    format!("{waiting} > {other} {kind}")
}

/// The key of a node's turn on a queue substrate.
pub fn queue_key(node: &str, substrate: &str) -> String {
    format!("{node} > {substrate}")
}

/// The key of an owner pair, in name order.
pub fn pair_key(a: &str, b: &str) -> String {
    if a <= b {
        format!("{a} & {b}")
    } else {
        format!("{b} & {a}")
    }
}

/// An edge active over the interval being added: its key, kind and prior,
/// as the prediction gave them.
#[derive(Debug, Clone, PartialEq)]
pub struct Trial {
    /// Its key.
    pub key: String,
    /// Its kind.
    pub kind: SubKind,
    /// The estimate the prediction used (prior and counts).
    pub beta: Beta,
}

/// An owner pair both live over the interval being added.
#[derive(Debug, Clone, PartialEq)]
pub struct Live {
    /// Its key.
    pub key: String,
    /// The estimate the prediction used (prior and counts).
    pub rate: Rate,
}

/// What an interval could not see (51.10): its hours are not trials.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Blind {
    /// A source that can show a block on any edge was not read, or the
    /// interval was too long for blocks to be noticed in it.
    pub all: bool,
    /// Edges whose own source was not read.
    pub edges: BTreeSet<String>,
}

/// A window that was scored this pass.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Score {
    /// The edge or pair.
    pub key: String,
    /// The edge's kind; absent for a pair's exchanges.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<SubKind>,
    /// When the window began and ended.
    pub from: i64,
    /// End; written as `at`, so retention (39.10) reads its time.
    #[serde(rename = "at")]
    pub to: i64,
    /// Blocks or exchanges observed.
    pub observed: u64,
    /// The 5th to 95th percentile predicted.
    pub interval: (u64, u64),
    /// Trial hours in it.
    pub hours: f64,
    /// `-log2` of the chance of a count at least this extreme; 0 inside.
    pub bits: f64,
}

impl Score {
    /// Outside its interval.
    pub fn surprising(&self) -> bool {
        self.observed < self.interval.0 || self.observed > self.interval.1
    }

    /// Above its interval.
    pub fn above(&self) -> bool {
        self.observed > self.interval.1
    }
}

/// The bits an edge's surprise must pass before a person sees it: false
/// raises at about one pass in twenty (51.5).
pub fn raise_bits(scored: usize) -> f64 {
    #[allow(clippy::cast_precision_loss)]
    let n = scored.max(1) as f64;
    (20.0 * n).log2()
}

/// The number of surprising windows chance alone allows: one in ten.
pub fn chance_allows(scored: usize) -> usize {
    scored.div_ceil(10)
}

fn ln_choose(n: f64, k: f64) -> f64 {
    ln_gamma(n + 1.0) - ln_gamma(k + 1.0) - ln_gamma(n - k + 1.0)
}

fn ln_beta(a: f64, b: f64) -> f64 {
    ln_gamma(a) + ln_gamma(b) - ln_gamma(a + b)
}

/// The beta-binomial pmf over `n` trials.
fn beta_binomial(n: u64, a: f64, b: f64) -> Vec<f64> {
    #[allow(clippy::cast_precision_loss)]
    let nf = n as f64;
    (0..=n)
        .map(|k| {
            #[allow(clippy::cast_precision_loss)]
            let kf = k as f64;
            (ln_choose(nf, kf) + ln_beta(kf + a, nf - kf + b) - ln_beta(a, b)).exp()
        })
        .collect()
}

/// The negative binomial pmf of a Gamma(shape, rate) Poisson count over
/// `hours`, up to where it is negligible or `cap`.
fn neg_binomial(shape: f64, rate: f64, hours: f64, cap: u64) -> Vec<f64> {
    let p = rate / (rate + hours.max(0.0));
    let mut pmf = (shape * p.ln()).exp();
    let mut out = vec![pmf];
    let mut cdf = pmf;
    let mut k: u64 = 0;
    while k < cap && cdf < 1.0 - 1e-12 {
        #[allow(clippy::cast_precision_loss)]
        let kf = k as f64;
        pmf *= (kf + shape) / (kf + 1.0) * (1.0 - p);
        out.push(pmf);
        cdf += pmf;
        k += 1;
    }
    out
}

/// The 5th and 95th percentiles of a pmf, and the bits of `observed`.
fn judge(pmf: &[f64], observed: u64) -> ((u64, u64), f64) {
    let mut cdf = 0.0;
    let (mut lo, mut hi) = (None, None);
    for (k, p) in pmf.iter().enumerate() {
        cdf += p;
        if lo.is_none() && cdf >= 0.05 {
            lo = Some(k as u64);
        }
        if hi.is_none() && cdf >= 0.95 {
            hi = Some(k as u64);
            break;
        }
    }
    let last = pmf.len().saturating_sub(1) as u64;
    let interval = (lo.unwrap_or(0), hi.unwrap_or(last));
    let o = usize::try_from(observed).unwrap_or(usize::MAX);
    let tail = if observed > interval.1 {
        pmf.iter().skip(o).sum::<f64>()
    } else if observed < interval.0 {
        pmf.iter().take(o + 1).sum::<f64>()
    } else {
        1.0
    };
    (interval, -tail.max(1e-300).log2())
}

/// Round trial hours to a count of trials.
fn trials(hours: f64) -> u64 {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let n = hours.max(0.0).round() as u64;
    n
}

impl Model {
    /// An empty model.
    pub fn new(now: i64) -> Model {
        Model {
            schema_version: MODEL_VERSION,
            updated: now,
            ..Model::default()
        }
    }

    /// After a new model's first pass: what it saw was already so and did
    /// not begin then. Open blocks are kept, and nothing is counted.
    pub fn baseline(&mut self) {
        self.kinds.clear();
        for e in self.edges.values_mut() {
            e.counts = Counts::default();
            if let Some(d) = e.day.as_mut() {
                d.count = 0.0;
            }
        }
    }

    /// Decay every observed count to `now`.
    pub fn decay(&mut self, now: i64) {
        #[allow(clippy::cast_precision_loss)]
        let days = (now - self.updated).max(0) as f64 / DAY;
        if days > 0.0 {
            let f = 0.5f64.powf(days / HALF_LIFE_DAYS);
            for c in self.kinds.values_mut() {
                c.scale(f);
            }
            for e in self.edges.values_mut() {
                e.counts.scale(f);
            }
            for p in self.pairs.values_mut() {
                p.exchanges *= f;
                p.hours *= f;
            }
        }
        self.updated = self.updated.max(now);
    }

    /// Whether a kind's estimates are still unproven: too few days scored,
    /// or too often outside their interval (51.5).
    pub fn is_provisional(&self, k: SubKind) -> bool {
        self.coverage.get(&k).is_none_or(Coverage::provisional)
    }

    /// The kind's observed counts.
    pub fn kind(&self, k: SubKind) -> Counts {
        self.kinds.get(&k).copied().unwrap_or_default()
    }

    /// An edge's estimate: its kind's mean, leaving out the edge's own
    /// counts, worth `edge_hours`, plus the edge's counts (51.3).
    pub fn edge_beta(&self, key: &str, kind: SubKind, kind_prior: Beta, edge_hours: f64) -> Beta {
        let own = self.edges.get(key).map_or_default(|e| e.counts);
        let k = self.kind(kind);
        let a = kind_prior.a + (k.blocks - own.blocks).max(0.0);
        let b = kind_prior.b + (k.hours - own.hours).max(0.0);
        own.on(Beta::prior(a / (a + b), edge_hours))
    }

    /// A pair's exchange rate: its prior plus its counts.
    pub fn rate(&self, key: &str, prior: Rate) -> Rate {
        self.pairs.get(key).map_or(prior, |p| Rate {
            shape: prior.shape + p.exchanges,
            rate: prior.rate + p.hours,
        })
    }

    /// The lengths of a kind's finished blocks, fitted on the prior, each
    /// weighted by its age.
    pub fn wait_fit(&self, k: SubKind, now: i64) -> Fit {
        let prior = wait_prior();
        self.waits.get(&k).map_or(prior, |w| {
            let xs: Vec<(f64, f64)> = w
                .iter()
                .map(|(secs, at)| {
                    #[allow(clippy::cast_precision_loss)]
                    let age = (now - at).max(0) as f64 / DAY;
                    (*secs, 0.5f64.powf(age / HALF_LIFE_DAYS))
                })
                .collect();
            prior.update_weighted(&xs)
        })
    }

    /// Add one interval: `hours` of every trial edge and live pair, with
    /// the starts, ends and exchanges seen in it. An edge with an open
    /// block has no trials, and a blind one adds no hours (51.10). An event
    /// on an edge or pair the model does not have counts nowhere. Returns
    /// the windows scored.
    #[allow(clippy::too_many_lines)]
    pub fn add(
        &mut self,
        now: i64,
        hours: f64,
        blind: &Blind,
        edges: &[Trial],
        live: &[Live],
        seen: &[Event],
    ) -> Vec<Score> {
        // The interval being added began at the last pass.
        let began = self.updated.min(now);
        self.decay(now);
        let hours = if blind.all { 0.0 } else { hours.max(0.0) };
        // Every trial edge and live pair has its entry and an open window
        // before this interval's events are counted into it.
        for t in edges {
            self.edge(&t.key, t.kind).day.get_or_insert(Day {
                from: began,
                before: (t.beta.a, t.beta.b),
                count: 0.0,
                hours: 0.0,
            });
        }
        for l in live {
            let p = self.pairs.entry(l.key.clone()).or_default();
            p.day.get_or_insert(Day {
                from: began,
                before: (l.rate.shape, l.rate.rate),
                count: 0.0,
                hours: 0.0,
            });
        }
        // Starts and ends before hours, so an edge blocked for the whole
        // interval has no trials.
        for s in seen {
            match s {
                Event::Block {
                    at,
                    edge,
                    mark: Mark::Start,
                    source,
                    ..
                } => {
                    let Some(e) = self.edges.get_mut(edge) else {
                        continue;
                    };
                    if e.open.is_none() {
                        e.open = Some(Open {
                            at: *at,
                            source: source.clone(),
                        });
                        e.counts.blocks += 1.0;
                        self.kinds.entry(e.kind).or_default().blocks += 1.0;
                        if let Some(d) = e.day.as_mut() {
                            d.count += 1.0;
                        }
                    }
                }
                Event::Block {
                    at,
                    edge,
                    mark: Mark::End,
                    ..
                } => self.end(edge, *at),
                Event::Scored(_) => {}
                Event::Exchange { pair, .. } => {
                    if let Some(p) = self.pairs.get_mut(pair) {
                        p.exchanges += 1.0;
                        if let Some(d) = p.day.as_mut() {
                            d.count += 1.0;
                        }
                    }
                }
            }
        }
        for t in edges {
            if let Some(e) = self.edges.get_mut(&t.key)
                && e.open.is_none()
                && !blind.edges.contains(&t.key)
            {
                e.counts.hours += hours;
                if let Some(d) = e.day.as_mut() {
                    d.hours += hours;
                }
                self.kinds.entry(t.kind).or_default().hours += hours;
            }
        }
        for l in live {
            if let Some(p) = self.pairs.get_mut(&l.key) {
                p.hours += hours;
                if let Some(d) = p.day.as_mut() {
                    d.hours += hours;
                }
            }
        }
        let out = self.score(now);
        self.prune();
        out
    }

    /// Drop edges and pairs with no window, no open block and counts that
    /// have decayed to nothing: nodes long done.
    fn prune(&mut self) {
        self.edges.retain(|_, e| {
            e.day.is_some() || e.open.is_some() || e.counts.blocks + e.counts.hours >= FORGET_BELOW
        });
        self.pairs
            .retain(|_, p| p.day.is_some() || p.exchanges + p.hours >= FORGET_BELOW);
    }

    /// Score every window that is a day old and close it. The next pass
    /// that has the edge opens a new one at the estimate it then has.
    fn score(&mut self, now: i64) -> Vec<Score> {
        let mut out = Vec::new();
        for (key, e) in &mut self.edges {
            let Some(d) = e.day else { continue };
            if now - d.from < SCORE_WINDOW {
                continue;
            }
            // An hour a block began in is a trial too.
            let tried = trials(d.hours + d.count);
            if tried == 0 {
                // Nothing could be seen: blind or blocked all day.
                e.day = None;
                continue;
            }
            let (a, b) = d.before;
            let pmf = beta_binomial(tried, a.max(1e-6), b.max(1e-6));
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let observed = d.count.round() as u64;
            let (interval, bits) = judge(&pmf, observed);
            let s = Score {
                key: key.clone(),
                kind: Some(e.kind),
                from: d.from,
                to: now,
                observed,
                interval,
                hours: d.hours,
                bits,
            };
            self.coverage.entry(e.kind).or_default().count(&s);
            out.push(s);
            e.day = None;
        }
        for (key, p) in &mut self.pairs {
            let Some(d) = p.day else { continue };
            if now - d.from < SCORE_WINDOW {
                continue;
            }
            if trials(d.hours) == 0 {
                p.day = None;
                continue;
            }
            let pmf = neg_binomial(d.before.0, d.before.1, d.hours, 100_000);
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let observed = d.count.round() as u64;
            let (interval, bits) = judge(&pmf, observed);
            let s = Score {
                key: key.clone(),
                kind: None,
                from: d.from,
                to: now,
                observed,
                interval,
                hours: d.hours,
                bits,
            };
            self.talk_coverage.count(&s);
            out.push(s);
            p.day = None;
        }
        out.sort_by(|x, y| y.bits.total_cmp(&x.bits));
        out
    }

    /// Rebuild a model from its events, oldest first, when `model.json` is
    /// missing or does not parse (51.10). Counts come back up to each
    /// edge's last scored window; a window still open is lost.
    pub fn rebuild(events: &[Event], now: i64) -> Model {
        let mut m = Model::new(events.first().map_or(now, Event::at).min(now));
        for e in events {
            match e {
                Event::Exchange { .. } => {}
                Event::Block {
                    at,
                    edge,
                    kind,
                    mark: Mark::Start,
                    source,
                    ..
                } => {
                    m.edge(edge, *kind).open.get_or_insert_with(|| Open {
                        at: *at,
                        source: source.clone(),
                    });
                }
                Event::Block {
                    at,
                    edge,
                    mark: Mark::End,
                    ..
                } => m.end(edge, *at),
                Event::Scored(s) => {
                    m.decay(s.to);
                    #[allow(clippy::cast_precision_loss)]
                    let observed = s.observed as f64;
                    if let Some(kind) = s.kind {
                        let counts = &mut m.edge(&s.key, kind).counts;
                        counts.blocks += observed;
                        counts.hours += s.hours;
                        let of_kind = m.kinds.entry(kind).or_default();
                        of_kind.blocks += observed;
                        of_kind.hours += s.hours;
                        m.coverage.entry(kind).or_default().count(s);
                    } else {
                        let pair = m.pairs.entry(s.key.clone()).or_default();
                        pair.exchanges += observed;
                        pair.hours += s.hours;
                        m.talk_coverage.count(s);
                    }
                }
            }
        }
        m.decay(now);
        m
    }

    /// The edge's entry, made when new.
    fn edge(&mut self, key: &str, kind: SubKind) -> &mut EdgeState {
        self.edges
            .entry(key.to_owned())
            .or_insert_with(|| EdgeState {
                kind,
                counts: Counts::default(),
                open: None,
                day: None,
            })
    }

    /// Close an edge's open block and keep its length.
    fn end(&mut self, key: &str, at: i64) {
        let Some(e) = self.edges.get_mut(key) else {
            return;
        };
        let Some(from) = e.open.take() else { return };
        #[allow(clippy::cast_precision_loss)]
        let secs = (at - from.at).max(1) as f64;
        let w = self.waits.entry(e.kind).or_default();
        w.push((secs, at));
        if w.len() > WAITS_KEPT {
            let drop = w.len() - WAITS_KEPT;
            w.drain(..drop);
        }
    }
}

/// Seconds as hours.
pub fn hours_between(from: i64, to: i64) -> f64 {
    #[allow(clippy::cast_precision_loss)]
    let h = (to - from).max(0) as f64 / HOUR;
    h
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::coupling::Settings;

    const T0: i64 = 1_800_000_000;
    const H: i64 = 3600;

    fn close(a: f64, b: f64, tol: f64) -> bool {
        (a - b).abs() <= tol
    }

    fn trial(key: &str, kind: SubKind) -> Trial {
        Trial {
            key: key.into(),
            kind,
            beta: Settings::default().edge_beta(kind),
        }
    }

    fn block(key: &str, at: i64, mark: Mark) -> Event {
        Event::Block {
            at,
            edge: key.into(),
            kind: SubKind::Lock,
            mark,
            source: "lock".into(),
            detail: String::new(),
        }
    }

    fn start(key: &str, at: i64) -> Event {
        block(key, at, Mark::Start)
    }

    fn end(key: &str, at: i64) -> Event {
        block(key, at, Mark::End)
    }

    fn exchange(pair: &str) -> Event {
        Event::Exchange {
            at: T0,
            pair: pair.into(),
            source: "bus".into(),
        }
    }

    #[test]
    fn a_block_adds_to_its_edge_and_kind_and_blocked_hours_are_not_trials() {
        let mut m = Model::new(T0);
        let t = [trial("a > lock:staging", SubKind::Lock)];
        m.add(
            T0 + H,
            1.0,
            &Blind::default(),
            &t,
            &[],
            &[start("a > lock:staging", T0 + H / 2)],
        );
        let e = &m.edges["a > lock:staging"];
        assert_eq!(e.counts.blocks, 1.0);
        assert_eq!(
            e.counts.hours, 0.0,
            "the hour that began blocked is not a trial"
        );
        m.add(T0 + 2 * H, 1.0, &Blind::default(), &t, &[], &[]);
        assert_eq!(m.edges["a > lock:staging"].counts.hours, 0.0);
        m.add(
            T0 + 3 * H,
            1.0,
            &Blind::default(),
            &t,
            &[],
            &[end("a > lock:staging", T0 + 2 * H + H / 2)],
        );
        assert!(m.edges["a > lock:staging"].open.is_none());
        assert_eq!(m.waits[&SubKind::Lock], vec![(7200.0, T0 + 2 * H + H / 2)]);
        // A second start while one is open is the same block.
        assert!(close(m.kind(SubKind::Lock).hours, 1.0, 1e-9));
    }

    #[test]
    fn a_blind_interval_adds_no_hours() {
        let mut m = Model::new(T0);
        let t = [trial("a > b path", SubKind::Path)];
        m.add(
            T0 + H,
            1.0,
            &Blind {
                all: true,
                ..Blind::default()
            },
            &t,
            &[],
            &[],
        );
        assert_eq!(m.edges["a > b path"].counts.hours, 0.0);
        let one = Blind {
            edges: BTreeSet::from(["a > b path".to_owned()]),
            ..Blind::default()
        };
        let two = [t[0].clone(), trial("a > c path", SubKind::Path)];
        m.add(T0 + 2 * H, 1.0, &one, &two, &[], &[]);
        assert_eq!(m.edges["a > b path"].counts.hours, 0.0);
        assert_eq!(m.edges["a > c path"].counts.hours, 1.0);
    }

    #[test]
    fn counts_halve_in_thirty_days_and_the_prior_does_not() {
        let mut m = Model::new(T0);
        let t = [trial("a > b path", SubKind::Path)];
        m.add(T0, 10.0, &Blind::default(), &t, &[], &[]);
        m.decay(T0 + 30 * 86_400);
        assert!(close(m.edges["a > b path"].counts.hours, 5.0, 1e-9));
        let prior = Settings::default().kind_beta(SubKind::Path);
        let b = m.edge_beta("a > b path", SubKind::Path, prior, 10.0);
        // Kind mean leaving out the edge's own counts is the prior's mean.
        assert!(
            close(b.a, 0.5, 1e-9) && close(b.b, 9.5 + 5.0, 1e-9),
            "{b:?}"
        );
    }

    #[test]
    fn an_edge_starts_at_its_kinds_mean_without_its_own_hours() {
        let mut m = Model::new(T0);
        let prior = Settings::default().kind_beta(SubKind::Lock);
        // Another edge of the kind blocked 6 times in 20 hours.
        let other = [trial("x > lock:a", SubKind::Lock)];
        for i in 0..6 {
            let at = T0 + i * 4 * H;
            m.add(
                at,
                0.0,
                &Blind::default(),
                &other,
                &[],
                &[start("x > lock:a", at)],
            );
            m.add(
                at + H,
                0.0,
                &Blind::default(),
                &other,
                &[],
                &[end("x > lock:a", at + H)],
            );
        }
        m.decay(T0);
        let fresh = m.edge_beta("y > lock:b", SubKind::Lock, prior, 10.0);
        // (3 + 6) / (20 + 6) = 0.346 for the kind, worth 10 hours, less
        // 20 hours of decay.
        assert!(close(fresh.mean(), 9.0 / 26.0, 0.005), "{fresh:?}");
        let own = m.edge_beta("x > lock:a", SubKind::Lock, prior, 10.0);
        assert!(close(own.a, 1.5 + 6.0, 0.1), "{own:?}");
    }

    #[test]
    fn a_day_is_scored_against_the_estimate_before_it() {
        let mut m = Model::new(T0);
        let none = [trial("a > b none", SubKind::None)];
        // A day of quiet hours: inside. The window opens at the first pass
        // and is scored at the pass a day later.
        let mut quiet = Vec::new();
        for h in 0..=24 {
            quiet.extend(m.add(T0 + h * H, 1.0, &Blind::default(), &none, &[], &[]));
        }
        assert_eq!(quiet.len(), 1);
        assert!(!quiet[0].surprising(), "{:?}", quiet[0]);
        assert_eq!(
            m.coverage[&SubKind::None],
            Coverage {
                scored: 1,
                inside: 1,
                days: 1,
                last_day: (T0 + 24 * H).div_euclid(SCORE_WINDOW),
            }
        );
        // Three blocks between two nodes thought unrelated: surprising.
        let mut scores = Vec::new();
        for h in 25..=48 {
            let at = T0 + h * H;
            let seen = if h % 8 == 0 {
                vec![start("a > b none", at)]
            } else if h % 8 == 1 {
                vec![end("a > b none", at)]
            } else {
                vec![]
            };
            scores.extend(m.add(at, 1.0, &Blind::default(), &none, &[], &seen));
        }
        assert_eq!(scores.len(), 1);
        let s = &scores[0];
        assert_eq!((s.observed, s.interval.1), (3, 0), "{s:?}");
        assert!(s.surprising() && s.above());
        assert!(s.bits > raise_bits(1), "{} bits", s.bits);
    }

    #[test]
    fn a_day_blocked_or_unseen_is_not_a_surprise() {
        let mut m = Model::new(T0);
        let t = [
            trial("a > lock:staging", SubKind::Lock),
            trial("b > c path", SubKind::Path),
        ];
        let blind = Blind {
            edges: BTreeSet::from(["b > c path".to_owned()]),
            ..Blind::default()
        };
        let mut scores = Vec::new();
        for h in 0..=24 {
            let seen = [start("a > lock:staging", T0)];
            scores.extend(m.add(T0 + h * H, 1.0, &blind, &t, &[], &seen));
        }
        // One block, in the one hour that was a trial; the edge nobody could
        // see is not scored and brings its kind no nearer to proven.
        assert_eq!(scores.len(), 1, "{scores:?}");
        assert_eq!(scores[0].observed, 1);
        assert!(!scores[0].surprising(), "{:?}", scores[0]);
        assert!(!m.coverage.contains_key(&SubKind::Path));
    }

    #[test]
    fn what_a_new_model_finds_already_blocked_is_not_counted() {
        let mut m = Model::new(T0);
        let key = "a > lock:staging";
        let t = [trial(key, SubKind::Lock)];
        m.add(T0, 0.0, &Blind::default(), &t, &[], &[start(key, T0)]);
        m.baseline();
        assert!(m.edges[key].open.is_some());
        assert_eq!(m.kind(SubKind::Lock), Counts::default());
        m.add(T0 + H, 1.0, &Blind::default(), &t, &[], &[end(key, T0 + H)]);
        assert_eq!(m.waits[&SubKind::Lock].len(), 1);
    }

    #[test]
    fn exchanges_are_scored_by_the_negative_binomial() {
        let mut m = Model::new(T0);
        let rate = Rate::prior(0.1);
        let live = [Live {
            key: pair_key("session:b", "session:a"),
            rate,
        }];
        assert_eq!(live[0].key, "session:a & session:b");
        let mut scores = Vec::new();
        for h in 0..=24 {
            let seen: Vec<Event> = (0..3).map(|_| exchange(&live[0].key)).collect();
            scores.extend(m.add(T0 + h * H, 1.0, &Blind::default(), &[], &live, &seen));
        }
        // 75 exchanges in a day where 0.1 an hour was expected.
        let s = scores.iter().find(|s| s.kind.is_none()).unwrap();
        assert_eq!(s.observed, 75);
        assert!(s.above(), "{s:?}");
        assert_eq!(
            m.talk_coverage,
            Coverage {
                scored: 1,
                inside: 0,
                days: 1,
                last_day: (T0 + 24 * H).div_euclid(SCORE_WINDOW),
            }
        );
        let r = m.rate(&live[0].key, rate);
        assert!(r.mean() > 2.0, "{r:?}");
    }

    #[test]
    fn events_round_trip_as_json_lines() {
        let e = Event::Block {
            at: T0,
            edge: "deploy-a > lock:staging".into(),
            kind: SubKind::Lock,
            mark: Mark::Start,
            source: "lock".into(),
            detail: String::new(),
        };
        let line = serde_json::to_string(&e).unwrap();
        assert_eq!(
            line,
            r#"{"type":"block","at":1800000000,"edge":"deploy-a > lock:staging","kind":"lock","mark":"start","source":"lock"}"#
        );
        assert_eq!(serde_json::from_str::<Event>(&line).unwrap(), e);
    }

    #[test]
    fn a_lost_model_is_rebuilt_from_its_events() {
        let mut m = Model::new(T0);
        let key = "a > lock:staging";
        let t = [trial(key, SubKind::Lock)];
        let mut log = Vec::new();
        for h in 1..=24 {
            let at = T0 + h * H;
            let seen = match h % 6 {
                0 => start(key, at),
                2 => end(key, at),
                _ => {
                    let s = m.add(at, 1.0, &Blind::default(), &t, &[], &[]);
                    log.extend(s.into_iter().map(Event::Scored));
                    continue;
                }
            };
            log.push(seen.clone());
            let s = m.add(at, 1.0, &Blind::default(), &t, &[], &[seen]);
            log.extend(s.into_iter().map(Event::Scored));
        }
        let at = T0 + 24 * H;
        let r = Model::rebuild(&log, at);
        assert_eq!(r.waits, m.waits);
        assert_eq!(r.coverage, m.coverage);
        assert_eq!(r.edges[key].open, m.edges[key].open);
        // Decay is applied at the end of a window, not within it.
        let (back, kept) = (r.kind(SubKind::Lock), m.kind(SubKind::Lock));
        assert!(
            close(back.blocks, kept.blocks, 0.1) && close(back.hours, kept.hours, 0.3),
            "{back:?} {kept:?}"
        );
    }

    #[test]
    fn a_kind_is_provisional_until_ten_scored_days_and_when_often_wrong() {
        let at = |day: i64, observed| Score {
            key: "a > b path".into(),
            kind: Some(SubKind::Path),
            from: T0 + (day - 1) * SCORE_WINDOW,
            to: T0 + day * SCORE_WINDOW,
            observed,
            interval: (0, 1),
            hours: 24.0,
            bits: 0.0,
        };
        assert!(Coverage::default().provisional());
        let mut c = Coverage::default();
        // Many edges on one day are one scored day.
        for _ in 0..50 {
            c.count(&at(1, 0));
        }
        assert!(c.provisional());
        for d in 2..=10 {
            c.count(&at(d, 0));
        }
        assert!(!c.provisional());
        for _ in 0..20 {
            c.count(&at(11, 5));
        }
        assert!(c.provisional());
        assert_eq!(chance_allows(25), 3);
    }
}
