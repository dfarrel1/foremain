//! Coordination between nodes (design 51): what active nodes share, how
//! likely one is to wait because of another or of a shared queue, how long
//! that wait is, and how much their owners will need to talk.
//!
//! Every estimate is count-based: a Beta distribution over the hourly
//! chance that a block starts (51.3), a log-normal over block lengths
//! ([`Fit`]), and a Gamma distribution over exchanges per hour between two
//! owners. This module holds the priors and the predictions; the counts of
//! observed blocks and exchanges that update them are in
//! [`super::observe`].
//!
//! No I/O: the graph, the active nodes, their forecast windows and the
//! substrates read from their pull requests come in as arguments.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};

use foremain_core::track_rules::remote_slug;

use super::WorkGraph;
use super::dist::{Fit, inc_beta, ln_gamma};
use super::observe::{Live, Model, Trial, edge_key, pair_key, queue_key};

/// Hours of observation a kind's prior is worth.
pub const KIND_PRIOR_HOURS: f64 = 20.0;
/// Hours of observation an edge's prior (its kind's mean) is worth.
pub const EDGE_PRIOR_HOURS: f64 = 10.0;
/// Median length of a block before any is observed, hours.
pub const WAIT_MEDIAN_HOURS: f64 = 1.0;
/// 90th percentile of a block's length before any is observed, hours.
pub const WAIT_P90_HOURS: f64 = 6.0;
/// Observations the prior of block lengths counts as.
pub const WAIT_PRIOR_WEIGHT: f64 = super::DEFAULT_PRIOR_WEIGHT;
/// A node is separable when its chance of a block with each active node is
/// below this (`coupling.separable_below`).
pub const SEPARABLE_BELOW: f64 = 0.10;
/// Prior exchanges per hour between owners whose nodes share something.
pub const TALK_COUPLED: f64 = 1.0;
/// Prior exchanges per hour between owners whose nodes share nothing.
pub const TALK_LOOSE: f64 = 0.1;
/// Prior shape of the exchange rate.
pub const TALK_SHAPE: f64 = 1.0;

const HOUR: f64 = 3600.0;

/// The kind of a substrate (51.1, 51.2).
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum SubKind {
    /// Files or globs both change.
    Path,
    /// Different files of one crate, package or role.
    Component,
    /// A schema or contract one changes and the other reads.
    Schema,
    /// A lock both must hold.
    Lock,
    /// A key or person both need to sign.
    Signer,
    /// An approval or release record from one authority.
    Record,
    /// A branch both merge into or build from.
    Branch,
    /// A group whose review both wait for.
    Reviewers,
    /// Nothing known in common.
    None,
}

impl SubKind {
    /// Every kind, in the order of 51.2.
    pub const ALL: [SubKind; 9] = [
        SubKind::Path,
        SubKind::Component,
        SubKind::Schema,
        SubKind::Lock,
        SubKind::Signer,
        SubKind::Record,
        SubKind::Branch,
        SubKind::Reviewers,
        SubKind::None,
    ];

    /// The word written in `uses`.
    pub fn word(self) -> &'static str {
        match self {
            SubKind::Path => "path",
            SubKind::Component => "component",
            SubKind::Schema => "schema",
            SubKind::Lock => "lock",
            SubKind::Signer => "signer",
            SubKind::Record => "record",
            SubKind::Branch => "branch",
            SubKind::Reviewers => "reviewers",
            SubKind::None => "none",
        }
    }

    /// The kind a word names.
    pub fn parse(s: &str) -> Option<SubKind> {
        SubKind::ALL.into_iter().find(|k| k.word() == s)
    }

    /// Nodes take turns on it whoever else is there: the edge runs from
    /// the node to the substrate, not to a neighbour.
    pub fn is_queue(self) -> bool {
        matches!(
            self,
            SubKind::Lock
                | SubKind::Signer
                | SubKind::Record
                | SubKind::Branch
                | SubKind::Reviewers
        )
    }

    /// Only one holder at a time, or a person's act: sharing it rules out
    /// running separately (51.6, condition 2).
    pub fn is_exclusive(self) -> bool {
        matches!(self, SubKind::Lock | SubKind::Signer | SubKind::Record)
    }

    /// Its name is a thing inside one repository.
    fn is_in_repo(self) -> bool {
        matches!(self, SubKind::Path | SubKind::Component | SubKind::Branch)
    }

    /// Whether `substrates` may set a capacity for it: `branch` and
    /// `reviewers` have none.
    pub fn has_capacity(self) -> bool {
        self.is_exclusive()
    }

    /// The prior chance of a new block per hour (51.2).
    pub fn prior_rate(self) -> f64 {
        match self {
            SubKind::Path | SubKind::Reviewers => 0.05,
            SubKind::Component | SubKind::Branch => 0.02,
            SubKind::Schema | SubKind::Signer | SubKind::Record => 0.10,
            SubKind::Lock => 0.15,
            SubKind::None => 0.002,
        }
    }
}

impl fmt::Display for SubKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.word())
    }
}

/// A thing two nodes both need, `<kind>:<name>`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Substrate {
    /// Its kind.
    pub kind: SubKind,
    /// Its name: a path or glob for `path`, a folder for `component`, a
    /// branch for `branch`, each after `<owner/repo>:` when its repository is known; otherwise a free
    /// name.
    pub name: String,
}

impl Substrate {
    /// Parse `<kind>:<name>`. `none` is never written.
    pub fn parse(s: &str) -> Result<Substrate, String> {
        let (k, name) = s
            .split_once(':')
            .ok_or_else(|| format!("{s:?} is not <kind>:<name>"))?;
        let kind = SubKind::parse(k).ok_or_else(|| {
            format!(
                "{s:?}: kind {k:?} is not one of path, component, schema, lock, signer, record, branch, reviewers"
            )
        })?;
        if kind == SubKind::None {
            return Err(format!("{s:?}: `none` is what is left, never written"));
        }
        let name = name.trim();
        if name.is_empty() {
            return Err(format!("{s:?}: the name is empty"));
        }
        Ok(Substrate {
            kind,
            name: name.to_string(),
        })
    }

    /// The repository a `path`, `component` or `branch` names, and the rest.
    fn split_repo(&self) -> (Option<&str>, &str) {
        if !self.kind.is_in_repo() {
            return (None, &self.name);
        }
        match self.name.split_once(':') {
            Some((r, rest)) if is_slug(r) => (Some(r), rest),
            _ => (None, &self.name),
        }
    }

    /// This substrate in `repo`, when it is a `path`, `component` or
    /// `branch` that names no repository itself.
    #[must_use]
    pub fn in_repo(self, repo: Option<&str>) -> Substrate {
        match repo {
            Some(r) if self.kind.is_in_repo() && self.split_repo().0.is_none() => Substrate {
                kind: self.kind,
                name: format!("{r}:{}", self.name.trim_start_matches("./")),
            },
            _ => self,
        }
    }

    /// Whether two nodes using these share something: the same kind and
    /// name, or for `path`, a file or glob that covers the other. A path or
    /// branch never meets one in another repository; one whose repository is
    /// not known can be in any.
    pub fn meets(&self, other: &Substrate) -> bool {
        if self.kind != other.kind {
            return false;
        }
        let ((ra, a), (rb, b)) = (self.split_repo(), other.split_repo());
        if let (Some(x), Some(y)) = (ra, rb)
            && !x.eq_ignore_ascii_case(y)
        {
            return false;
        }
        if self.kind == SubKind::Path {
            paths_meet(a, b)
        } else {
            a == b
        }
    }
}

/// Whether this is `owner/repo`.
fn is_slug(s: &str) -> bool {
    let word = |w: &str| {
        !w.is_empty()
            && w.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    s.split_once('/').is_some_and(|(o, r)| word(o) && word(r))
}

impl fmt::Display for Substrate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.kind, self.name)
    }
}

impl Serialize for Substrate {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

/// The fixed part of a path or glob: everything before its first wildcard.
fn fixed_prefix(p: &str) -> (&str, bool) {
    match p.find(['*', '?', '[']) {
        Some(i) => (&p[..i], true),
        None => (p, false),
    }
}

/// Whether two paths or globs can name a common file. A glob is read by
/// its fixed prefix, so `crates/api/**` meets `crates/api/src/lib.rs` and
/// `crates/api/*.toml`, and two literal paths meet only when equal. A
/// prefix that ends inside a name matches that name's start, as a glob
/// does.
pub fn paths_meet(a: &str, b: &str) -> bool {
    let a = a.trim_start_matches("./");
    let b = b.trim_start_matches("./");
    let (pa, ga) = fixed_prefix(a);
    let (pb, gb) = fixed_prefix(b);
    match (ga, gb) {
        (false, false) => a == b,
        (true, false) => b.starts_with(pa),
        (false, true) => a.starts_with(pb),
        (true, true) => pa.starts_with(pb) || pb.starts_with(pa),
    }
}

/// `ln B(a, b)`.
fn ln_beta(a: f64, b: f64) -> f64 {
    ln_gamma(a) + ln_gamma(b) - ln_gamma(a + b)
}

/// A Beta distribution over the hourly chance of a block: `a` counts
/// blocks and `b` hours without one, prior included.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Beta {
    /// Blocks.
    pub a: f64,
    /// Hours without a block.
    pub b: f64,
}

impl Beta {
    /// A prior with mean `rate` worth `hours` hours.
    pub fn prior(rate: f64, hours: f64) -> Beta {
        let r = rate.clamp(1e-6, 1.0 - 1e-6);
        let h = hours.max(1e-3);
        Beta {
            a: r * h,
            b: (1.0 - r) * h,
        }
    }

    /// The mean hourly chance.
    pub fn mean(&self) -> f64 {
        self.a / (self.a + self.b)
    }

    /// The chance of at least one block in `w` hours, with the uncertainty
    /// in the hourly chance included: `1 − B(a, b + w) / B(a, b)`.
    pub fn p_within(&self, w: f64) -> f64 {
        if w <= 0.0 {
            return 0.0;
        }
        let r = (ln_beta(self.a, self.b + w) - ln_beta(self.a, self.b)).exp();
        (1.0 - r).clamp(0.0, 1.0)
    }

    /// The hourly chance below which a share `p` of the distribution lies.
    pub fn quantile(&self, p: f64) -> f64 {
        let p = p.clamp(0.0, 1.0);
        let (mut lo, mut hi) = (0.0_f64, 1.0_f64);
        for _ in 0..100 {
            let mid = f64::midpoint(lo, hi);
            if inc_beta(self.a, self.b, mid) < p {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        f64::midpoint(lo, hi)
    }
}

/// A Gamma distribution over exchanges per hour between two owners.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Rate {
    /// Shape: exchanges, prior included.
    pub shape: f64,
    /// Rate: hours both were live, prior included.
    pub rate: f64,
}

impl Rate {
    /// A prior with this mean per hour and [`TALK_SHAPE`].
    pub fn prior(mean_per_hour: f64) -> Rate {
        Rate {
            shape: TALK_SHAPE,
            rate: TALK_SHAPE / mean_per_hour.max(1e-6),
        }
    }

    /// The mean exchanges per hour.
    pub fn mean(&self) -> f64 {
        self.shape / self.rate
    }

    /// The expected number of exchanges in `w` hours.
    pub fn mean_over(&self, w: f64) -> f64 {
        self.mean() * w.max(0.0)
    }

    /// The count over `w` hours below or at which a share `q` of the
    /// negative binomial predictive lies.
    pub fn quantile_over(&self, hours: f64, share: f64) -> u64 {
        if hours <= 0.0 {
            return 0;
        }
        let odds = self.rate / (self.rate + hours);
        let mut pmf = (self.shape * odds.ln()).exp();
        let mut cdf = pmf;
        let mut count: u64 = 0;
        while cdf < share && count < 100_000 {
            #[allow(clippy::cast_precision_loss)]
            let c = count as f64;
            pmf *= (c + self.shape) / (c + 1.0) * (1.0 - odds);
            cdf += pmf;
            count += 1;
        }
        count
    }
}

/// The settings of 51.9 that predictions use.
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    /// Prior hourly chance per kind (`coupling.priors`).
    pub priors: BTreeMap<SubKind, f64>,
    /// `coupling.separable_below`.
    pub separable_below: f64,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            priors: SubKind::ALL.iter().map(|k| (*k, k.prior_rate())).collect(),
            separable_below: SEPARABLE_BELOW,
        }
    }
}

impl Settings {
    /// The kind's prior Beta, worth [`KIND_PRIOR_HOURS`].
    pub fn kind_beta(&self, k: SubKind) -> Beta {
        let rate = self.priors.get(&k).copied().unwrap_or(k.prior_rate());
        Beta::prior(rate, KIND_PRIOR_HOURS)
    }

    /// A new edge's prior: its kind's mean, worth [`EDGE_PRIOR_HOURS`].
    pub fn edge_beta(&self, k: SubKind) -> Beta {
        Beta::prior(self.kind_beta(k).mean(), EDGE_PRIOR_HOURS)
    }
}

/// The prior of block lengths, seconds.
pub fn wait_prior() -> Fit {
    Fit::prior(
        WAIT_MEDIAN_HOURS * HOUR,
        WAIT_P90_HOURS * HOUR,
        WAIT_PRIOR_WEIGHT,
    )
}

/// The chance that at least one of independent blocks happens.
pub fn combine(ps: impl IntoIterator<Item = f64>) -> f64 {
    1.0 - ps.into_iter().map(|p| 1.0 - p).product::<f64>()
}

/// When a node is forecast to be active, Unix seconds (51.1, overlap).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Window {
    /// P50 start.
    pub start: i64,
    /// P50 finish.
    pub finish: i64,
}

impl Window {
    /// Hours both windows cover, from `now` on.
    pub fn overlap_hours(&self, other: &Window, now: i64) -> f64 {
        let s = self.start.max(other.start).max(now);
        let e = self.finish.min(other.finish);
        #[allow(clippy::cast_precision_loss)]
        let secs = (e - s).max(0) as f64;
        secs / HOUR
    }

    /// Hours left from `now` to the finish.
    pub fn remaining_hours(&self, now: i64) -> f64 {
        #[allow(clippy::cast_precision_loss)]
        let secs = (self.finish - self.start.max(now)).max(0) as f64;
        secs / HOUR
    }
}

/// What a prediction is made from.
#[derive(Debug, Clone)]
pub struct Input<'a> {
    /// The graph, validated.
    pub graph: &'a WorkGraph,
    /// Ready-or-later nodes that are not done.
    pub active: BTreeSet<String>,
    /// Each active node's forecast window.
    pub windows: BTreeMap<String, Window>,
    /// Substrates found from the work itself (the files of each node's
    /// pull request, its base, its repository), added to `uses`.
    pub found: BTreeMap<String, Vec<Substrate>>,
    /// The repository (`owner/repo`) of each node's pull request.
    pub repos: BTreeMap<String, String>,
    /// Nodes whose pull request or changed files could not be read in full,
    /// and why. What they share is then not known.
    pub not_read: BTreeMap<String, String>,
    /// Remaining seconds of nodes others depend on.
    pub remaining: BTreeMap<String, i64>,
    /// The clock.
    pub now: i64,
    /// Priors and thresholds.
    pub settings: Settings,
    /// What was observed so far; empty before the first pass.
    pub model: Model,
}

/// An expected wait: its chance times the mean block, with the P10 to P90
/// length of one block beside it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Wait {
    /// Expected hours waited.
    pub expected_h: f64,
    /// Mean of one block's length, hours.
    pub mean_h: f64,
    /// P10 of one block's length, hours.
    pub p10_h: f64,
    /// P90 of one block's length, hours.
    pub p90_h: f64,
}

/// One direction of a pair edge: one node waiting on the other.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Way {
    /// The edge's key in the model.
    pub key: String,
    /// Its estimate: prior and counts.
    pub beta: Beta,
    /// Its 5th to 95th percentile hourly chance.
    pub interval: (f64, f64),
    /// Chance of a block over the overlap.
    pub p_block: f64,
}

impl Way {
    fn of(key: String, beta: Beta, hours: f64) -> Way {
        Way {
            key,
            beta,
            interval: interval(&beta),
            p_block: beta.p_within(hours),
        }
    }
}

impl Wait {
    fn of(p: f64, fit: &Fit) -> Wait {
        Wait {
            expected_h: p * fit.mean() / HOUR,
            mean_h: fit.mean() / HOUR,
            p10_h: fit.quantile(0.1) / HOUR,
            p90_h: fit.quantile(0.9) / HOUR,
        }
    }
}

/// One pair-substrate kind's part of a pair edge.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Part {
    /// The kind.
    pub kind: SubKind,
    /// The substrates of this kind the two share (empty for `none`).
    pub shared: Vec<Substrate>,
    /// The first node waiting on the second.
    pub ab: Way,
    /// The second node waiting on the first.
    pub ba: Way,
}

/// Two active nodes whose changes may meet, each direction counted
/// separately.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PairEdge {
    /// One node.
    pub a: String,
    /// The other.
    pub b: String,
    /// Hours both are forecast active.
    pub overlap_h: f64,
    /// Per kind of what they share; `none` when nothing.
    pub parts: Vec<Part>,
    /// Chance that `a` waits on `b` at least once.
    pub p_ab: f64,
    /// Chance that `b` waits on `a` at least once.
    pub p_ba: f64,
    /// Chance of a block in either direction.
    pub p_either: f64,
    /// Expected wait in the direction where it is longer.
    pub wait: Wait,
}

/// A node's turn on a queue substrate.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct QueueEdge {
    /// The edge's key in the model.
    pub key: String,
    /// The node.
    pub node: String,
    /// The substrate.
    pub substrate: Substrate,
    /// Its capacity, when it has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub capacity: Option<u32>,
    /// Other active nodes that use it.
    pub others: Vec<String>,
    /// Each other's share of a block, equal before any is observed.
    pub share: f64,
    /// Hours the node has left.
    pub remaining_h: f64,
    /// The edge's estimate: prior and counts.
    pub beta: Beta,
    /// Its 5th to 95th percentile hourly chance.
    pub interval: (f64, f64),
    /// Chance the node waits on it at least once in its remaining hours.
    pub p_block: f64,
    /// Expected wait.
    pub wait: Wait,
}

impl QueueEdge {
    /// A lock, signer or record that at least as many other active nodes
    /// use as may hold it at once, so this node may find no place.
    pub fn is_full(&self) -> bool {
        self.capacity
            .is_some_and(|c| !self.others.is_empty() && self.others.len() >= c as usize)
    }
}

/// A `depends_on` edge: the later node waits with certainty.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DepEdge {
    /// The node waited for.
    pub before: String,
    /// The node that waits.
    pub after: String,
    /// The earlier node's remaining hours.
    pub wait_h: f64,
}

/// Predicted exchanges between two owners.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Talk {
    /// One owner.
    pub a: String,
    /// The other.
    pub b: String,
    /// Whether any of their nodes share a pair substrate or a lock, signer
    /// or record.
    pub coupled: bool,
    /// The rate: prior and counts.
    pub rate: Rate,
    /// Hours both have active nodes at once.
    pub hours: f64,
    /// Expected exchanges over those hours.
    pub expected: f64,
    /// 95th percentile.
    pub p95: u64,
}

/// One node's summary.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NodeCoupling {
    /// The node.
    pub id: String,
    /// The highest pair chance, either direction, with any active node.
    pub max_pair: f64,
    /// Lock, signer or record substrates that at least as many other active
    /// nodes use as may hold them at once.
    pub exclusive: Vec<Substrate>,
    /// The highest expected wait on its branch or reviewers, hours. It does
    /// not decide whether the node is separable.
    pub queue_wait_h: f64,
    /// Why its changed files are not known, when they could not be read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub not_read: Option<String>,
    /// The conditions of 51.6 hold.
    pub separable: bool,
    /// The conditions that failed, in words.
    pub why_not: Vec<String>,
}

/// The predictions of one pass.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Prediction {
    /// Pairs, highest expected wait first.
    pub pairs: Vec<PairEdge>,
    /// Queue turns, highest expected wait first.
    pub queues: Vec<QueueEdge>,
    /// Dependencies between active or soon-active nodes.
    pub depends: Vec<DepEdge>,
    /// Owner pairs.
    pub talk: Vec<Talk>,
    /// Per active node.
    pub nodes: Vec<NodeCoupling>,
}

impl Prediction {
    /// The edges whose hours the next pass counts as trials.
    pub fn trials(&self) -> Vec<Trial> {
        let pairs = self.pairs.iter().flat_map(|e| {
            e.parts.iter().flat_map(|p| {
                [&p.ab, &p.ba].map(|w| Trial {
                    key: w.key.clone(),
                    kind: p.kind,
                    beta: w.beta,
                })
            })
        });
        let queues = self.queues.iter().map(|q| Trial {
            key: q.key.clone(),
            kind: q.substrate.kind,
            beta: q.beta,
        });
        pairs.chain(queues).collect()
    }

    /// The owner pairs whose exchanges the next pass counts.
    pub fn live(&self) -> Vec<Live> {
        self.talk
            .iter()
            .map(|t| Live {
                key: pair_key(&t.a, &t.b),
                rate: t.rate,
            })
            .collect()
    }

    /// The separable nodes.
    pub fn separable(&self) -> Vec<&str> {
        self.nodes
            .iter()
            .filter(|n| n.separable)
            .map(|n| n.id.as_str())
            .collect()
    }
}

/// Problems with `uses` and `substrates`, for validation.
pub fn problems(g: &WorkGraph) -> Vec<String> {
    let mut out = Vec::new();
    for n in &g.nodes {
        for u in &n.uses {
            if let Err(e) = Substrate::parse(u) {
                out.push(format!("node {}: uses {e}", n.id));
            }
        }
    }
    for (k, o) in &g.substrates {
        match Substrate::parse(k) {
            Err(e) => out.push(format!("substrates: {e}")),
            Ok(s) if !s.kind.has_capacity() && o.capacity.is_some() => {
                out.push(format!("substrates: {k}: a {} has no capacity", s.kind));
            }
            Ok(_) if o.capacity == Some(0) => {
                out.push(format!("substrates: {k}: capacity must be at least 1"));
            }
            Ok(_) => {}
        }
    }
    out
}

/// Each node's substrates: its `uses` and what was found, deduplicated.
/// Entries that do not parse are skipped (validation reports them). A path
/// or branch in `uses` that names no repository is in that of the node's
/// pull request, else the node's `repo`, else the graph's.
pub fn substrates_of(input: &Input<'_>) -> BTreeMap<String, BTreeSet<Substrate>> {
    let mut out: BTreeMap<String, BTreeSet<Substrate>> = BTreeMap::new();
    for n in &input.graph.nodes {
        let set = out.entry(n.id.clone()).or_default();
        let repo = input.repos.get(&n.id).cloned().or_else(|| {
            n.repo
                .as_deref()
                .or(input.graph.repo.as_deref())
                .and_then(remote_slug)
        });
        set.extend(
            n.uses
                .iter()
                .filter_map(|u| Substrate::parse(u).ok())
                .map(|s| s.in_repo(repo.as_deref())),
        );
        if let Some(f) = input.found.get(&n.id) {
            set.extend(f.iter().cloned());
        }
    }
    out
}

fn interval(b: &Beta) -> (f64, f64) {
    (b.quantile(0.05), b.quantile(0.95))
}

fn sort_by_wait<T>(v: &mut [T], wait: impl Fn(&T) -> f64) {
    v.sort_by(|x, y| wait(y).total_cmp(&wait(x)));
}

/// Predict blocks, waits and exchanges for the active nodes (51.3, 51.6).
#[allow(clippy::too_many_lines)]
pub fn predict(input: &Input<'_>) -> Prediction {
    let s = &input.settings;
    let subs = substrates_of(input);
    let fits: BTreeMap<SubKind, Fit> = SubKind::ALL
        .iter()
        .map(|k| (*k, input.model.wait_fit(*k, input.now)))
        .collect();
    let estimate = |key: &str, k: SubKind| {
        input
            .model
            .edge_beta(key, k, s.kind_beta(k), EDGE_PRIOR_HOURS)
    };
    let part = |kind: SubKind, shared: Vec<Substrate>, a: &str, b: &str, hours: f64| {
        let way = |from: &str, to: &str| {
            let key = edge_key(from, to, kind);
            let beta = estimate(&key, kind);
            Way::of(key, beta, hours)
        };
        Part {
            kind,
            shared,
            ab: way(a, b),
            ba: way(b, a),
        }
    };
    let active: Vec<&str> = input
        .graph
        .nodes
        .iter()
        .map(|n| n.id.as_str())
        .filter(|id| input.active.contains(*id) && input.windows.contains_key(*id))
        .collect();
    let empty = BTreeSet::new();
    let subs_of = |id: &str| subs.get(id).unwrap_or(&empty);
    let depends_between = |a: &str, b: &str| {
        let dep = |x: &str, y: &str| {
            input
                .graph
                .node(x)
                .is_some_and(|n| n.depends_on.iter().any(|d| d == y))
        };
        dep(a, b) || dep(b, a)
    };

    // How many may hold a lock, signer or record at once.
    let capacity_of = |q: &Substrate| {
        input
            .graph
            .substrates
            .get(&q.to_string())
            .and_then(|o| o.capacity)
            .unwrap_or(1)
    };

    // Pair edges.
    let mut pairs = Vec::new();
    for (i, a) in active.iter().enumerate() {
        for b in &active[i + 1..] {
            if depends_between(a, b) {
                continue;
            }
            let overlap = input.windows[*a].overlap_hours(&input.windows[*b], input.now);
            if overlap <= 0.0 {
                continue;
            }
            let (sa, sb) = (subs_of(a), subs_of(b));
            let shared_any = sa.iter().any(|x| sb.iter().any(|y| x.meets(y)));
            let mut parts = Vec::new();
            for kind in [SubKind::Path, SubKind::Component, SubKind::Schema] {
                let shared: Vec<Substrate> = sa
                    .iter()
                    .filter(|x| x.kind == kind && sb.iter().any(|y| x.meets(y)))
                    .chain(
                        sb.iter()
                            .filter(|y| y.kind == kind && sa.iter().any(|x| y.meets(x))),
                    )
                    .cloned()
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect();
                // `component` is for different files of one component: a
                // shared file already counts as `path`.
                if shared.is_empty() || (kind == SubKind::Component && !parts.is_empty()) {
                    continue;
                }
                parts.push(part(kind, shared, a, b, overlap));
            }
            if parts.is_empty() {
                if shared_any {
                    // Only queue substrates in common: the queue edges hold them.
                    continue;
                }
                parts.push(part(SubKind::None, Vec::new(), a, b, overlap));
            }
            let p_ab = combine(parts.iter().map(|p| p.ab.p_block));
            let p_ba = combine(parts.iter().map(|p| p.ba.p_block));
            // The likeliest kind's block lengths stand for the edge.
            let likeliest = parts
                .iter()
                .max_by(|x, y| {
                    let p = |z: &Part| z.ab.p_block.max(z.ba.p_block);
                    p(x).total_cmp(&p(y))
                })
                .map_or(SubKind::None, |p| p.kind);
            pairs.push(PairEdge {
                a: (*a).to_string(),
                b: (*b).to_string(),
                overlap_h: overlap,
                parts,
                p_ab,
                p_ba,
                p_either: combine([p_ab, p_ba]),
                wait: Wait::of(p_ab.max(p_ba), &fits[&likeliest]),
            });
        }
    }
    sort_by_wait(&mut pairs, |e| e.wait.expected_h);

    // Queue edges.
    let mut queues = Vec::new();
    for a in &active {
        for q in subs_of(a).iter().filter(|x| x.kind.is_queue()) {
            let others: Vec<String> = active
                .iter()
                .filter(|b| *b != a && subs_of(b).iter().any(|y| y.meets(q)))
                .map(|b| (*b).to_string())
                .collect();
            let capacity = if q.kind.has_capacity() {
                Some(capacity_of(q))
            } else {
                None
            };
            let remaining = input.windows[*a].remaining_hours(input.now);
            let key = queue_key(a, &q.to_string());
            let beta = estimate(&key, q.kind);
            let p = beta.p_within(remaining);
            #[allow(clippy::cast_precision_loss)]
            let share = if others.is_empty() {
                0.0
            } else {
                1.0 / others.len() as f64
            };
            queues.push(QueueEdge {
                key,
                node: (*a).to_string(),
                substrate: q.clone(),
                capacity,
                others,
                share,
                remaining_h: remaining,
                beta,
                interval: interval(&beta),
                p_block: p,
                wait: Wait::of(p, &fits[&q.kind]),
            });
        }
    }
    sort_by_wait(&mut queues, |e| e.wait.expected_h);

    // Dependencies into an active or soon-active node.
    let mut depends = Vec::new();
    for n in &input.graph.nodes {
        for d in &n.depends_on {
            if let Some(r) = input.remaining.get(d) {
                #[allow(clippy::cast_precision_loss)]
                let wait_h = (*r).max(0) as f64 / HOUR;
                depends.push(DepEdge {
                    before: d.clone(),
                    after: n.id.clone(),
                    wait_h,
                });
            }
        }
    }

    // Talk between owners.
    let owner = |id: &str| {
        input
            .graph
            .node(id)
            .map(|n| n.owner.trim().to_string())
            .filter(|o| !o.is_empty() && o != "unassigned")
    };
    let coupled_pair = |a: &str, b: &str| {
        pairs.iter().any(|e| {
            ((e.a == a && e.b == b) || (e.a == b && e.b == a))
                && e.parts.iter().any(|p| p.kind != SubKind::None)
        }) || subs_of(a)
            .iter()
            .filter(|x| x.kind.is_exclusive())
            .any(|x| {
                subs_of(b).iter().any(|y| y.meets(x))
                    && queues
                        .iter()
                        .any(|q| q.node == a && q.substrate == *x && q.is_full())
            })
    };
    let mut by_owner: BTreeMap<(String, String), (bool, f64)> = BTreeMap::new();
    for (i, a) in active.iter().enumerate() {
        for b in &active[i + 1..] {
            let (Some(oa), Some(ob)) = (owner(a), owner(b)) else {
                continue;
            };
            if oa == ob {
                continue;
            }
            let hours = input.windows[*a].overlap_hours(&input.windows[*b], input.now);
            if hours <= 0.0 {
                continue;
            }
            let key = if oa < ob { (oa, ob) } else { (ob, oa) };
            let e = by_owner.entry(key).or_insert((false, 0.0));
            e.0 |= coupled_pair(a, b);
            e.1 = e.1.max(hours);
        }
    }
    let talk = by_owner
        .into_iter()
        .map(|((a, b), (coupled, hours))| {
            let prior = Rate::prior(if coupled { TALK_COUPLED } else { TALK_LOOSE });
            let rate = input.model.rate(&pair_key(&a, &b), prior);
            Talk {
                a,
                b,
                coupled,
                rate,
                hours,
                expected: rate.mean_over(hours),
                p95: rate.quantile_over(hours, 0.95),
            }
        })
        .collect();

    // Per node: separable (51.6).
    let nodes = active
        .iter()
        .map(|id| {
            let max_pair = pairs
                .iter()
                .filter(|e| e.a == *id || e.b == *id)
                .map(|e| e.p_either)
                .fold(0.0, f64::max);
            let exclusive: Vec<Substrate> = queues
                .iter()
                .filter(|q| q.node == *id && q.is_full())
                .map(|q| q.substrate.clone())
                .collect();
            let queue_wait_h = queues
                .iter()
                .filter(|q| {
                    q.node == *id
                        && matches!(q.substrate.kind, SubKind::Branch | SubKind::Reviewers)
                })
                .map(|q| q.wait.expected_h)
                .fold(0.0, f64::max);
            let not_read = input.not_read.get(*id).cloned();
            let mut why_not = Vec::new();
            if max_pair >= s.separable_below {
                why_not.push(format!(
                    "a block with another active node is {:.0}% likely, at or above {:.0}%",
                    max_pair * 100.0,
                    s.separable_below * 100.0
                ));
            }
            if !exclusive.is_empty() {
                let names: Vec<String> = exclusive.iter().map(ToString::to_string).collect();
                why_not.push(format!("it shares {} with active work", names.join(", ")));
            }
            if let Some(e) = &not_read {
                why_not.push(format!("its changed files were not read: {e}"));
            }
            NodeCoupling {
                id: (*id).to_string(),
                max_pair,
                exclusive,
                queue_wait_h,
                not_read,
                separable: why_not.is_empty(),
                why_not,
            }
        })
        .collect();

    Prediction {
        pairs,
        queues,
        depends,
        talk,
        nodes,
    }
}

/// Percent, no decimals.
fn pct(p: f64) -> String {
    format!("{:.0}%", p * 100.0)
}

/// The prediction in lines: the top edges by expected wait, owner pairs
/// expected to talk most, and the separable list (51.9).
pub fn render(p: &Prediction, top: usize) -> String {
    let mut out = String::new();
    out.push_str("blocking edges, highest expected wait first:\n");
    let mut rows: Vec<(f64, String)> = Vec::new();
    for e in &p.pairs {
        let kinds: Vec<&str> = e.parts.iter().map(|x| x.kind.word()).collect();
        rows.push((
            e.wait.expected_h,
            format!(
                "  {} <-> {}  {}  {} and {} each way, {} either, over {:.1} h; wait {:.1} h (one block {:.1} to {:.1} h)",
                e.a,
                e.b,
                kinds.join("+"),
                pct(e.p_ab),
                pct(e.p_ba),
                pct(e.p_either),
                e.overlap_h,
                e.wait.expected_h,
                e.wait.p10_h,
                e.wait.p90_h
            ),
        ));
    }
    for q in &p.queues {
        let others = if q.others.is_empty() {
            "no other active user".to_string()
        } else {
            format!("with {}", q.others.join(", "))
        };
        rows.push((
            q.wait.expected_h,
            format!(
                "  {} -> {}  {} over {:.1} h, {}; wait {:.1} h (one block {:.1} to {:.1} h)",
                q.node,
                q.substrate,
                pct(q.p_block),
                q.remaining_h,
                others,
                q.wait.expected_h,
                q.wait.p10_h,
                q.wait.p90_h
            ),
        ));
    }
    rows.sort_by(|a, b| b.0.total_cmp(&a.0));
    // An edge whose expected wait rounds to zero is listed only in --json.
    let quiet = rows.iter().filter(|r| r.0 < 0.05).count();
    rows.retain(|r| r.0 >= 0.05);
    if rows.is_empty() {
        out.push_str("  none\n");
    }
    for (_, r) in rows.iter().take(top) {
        out.push_str(r);
        out.push('\n');
    }
    let more = rows.len().saturating_sub(top) + quiet;
    if more > 0 {
        out.push_str(&format!(
            "  ({more} more, {quiet} of them with no expected wait; --json for all)\n"
        ));
    }
    if !p.depends.is_empty() {
        out.push_str("dependencies (certain waits):\n");
        for d in &p.depends {
            out.push_str(&format!(
                "  {} waits for {}: {:.1} h\n",
                d.after, d.before, d.wait_h
            ));
        }
    }
    let mut talk: Vec<&Talk> = p.talk.iter().collect();
    talk.sort_by(|a, b| b.expected.total_cmp(&a.expected));
    if !talk.is_empty() {
        out.push_str("exchanges expected between owners:\n");
        for t in talk.iter().take(top) {
            out.push_str(&format!(
                "  {} and {}: {:.1} over {:.1} h (95% at most {}){}\n",
                t.a,
                t.b,
                t.expected,
                t.hours,
                t.p95,
                if t.coupled { ", they share work" } else { "" }
            ));
        }
    }
    render_nodes(p, &mut out);
    out
}

/// The nodes that were not read, and the separable list.
fn render_nodes(p: &Prediction, out: &mut String) {
    let not_read: Vec<&NodeCoupling> = p.nodes.iter().filter(|n| n.not_read.is_some()).collect();
    if !not_read.is_empty() {
        out.push_str("not read, so what they share is not known:\n");
        for n in not_read {
            out.push_str(&format!(
                "  {}: {}\n",
                n.id,
                n.not_read.as_deref().unwrap_or_default()
            ));
        }
    }
    let sep: Vec<String> = p
        .nodes
        .iter()
        .filter(|n| n.separable)
        .map(|n| {
            if n.queue_wait_h >= 0.05 {
                format!("{} (branch or review wait {:.1} h)", n.id, n.queue_wait_h)
            } else {
                n.id.clone()
            }
        })
        .collect();
    out.push_str(&format!(
        "separable, no coordination needed: {}\n",
        if sep.is_empty() {
            "none".to_string()
        } else {
            sep.join(", ")
        }
    ));
}

/// One node: what it shares, each estimate with its prior counts and
/// interval, and why it is or is not separable.
pub fn render_node(p: &Prediction, id: &str) -> Option<String> {
    let n = p.nodes.iter().find(|n| n.id == id)?;
    let mut out = format!(
        "{id}: {}\n",
        if n.separable { "separable" } else { "coupled" }
    );
    for w in &n.why_not {
        out.push_str(&format!("  because {w}\n"));
    }
    for e in p.pairs.iter().filter(|e| e.a == id || e.b == id) {
        let first = e.a == id;
        let (other, waits, makes_wait) = if first {
            (&e.b, e.p_ab, e.p_ba)
        } else {
            (&e.a, e.p_ba, e.p_ab)
        };
        out.push_str(&format!(
            "  with {other}: {} it waits, {} {other} waits, over {:.1} h\n",
            pct(waits),
            pct(makes_wait),
            e.overlap_h
        ));
        for part in &e.parts {
            let way = if first { &part.ab } else { &part.ba };
            let shared: Vec<String> = part.shared.iter().map(ToString::to_string).collect();
            out.push_str(&format!(
                "    {}{}: a {:.2} b {:.2}, hourly {:.3} (90% {:.3} to {:.3}), {}\n",
                part.kind,
                if shared.is_empty() {
                    String::new()
                } else {
                    format!(" {}", shared.join(", "))
                },
                way.beta.a,
                way.beta.b,
                way.beta.mean(),
                way.interval.0,
                way.interval.1,
                pct(way.p_block)
            ));
        }
    }
    for q in p.queues.iter().filter(|q| q.node == id) {
        out.push_str(&format!(
            "  on {}: a {:.2} b {:.2}, hourly {:.3} (90% {:.3} to {:.3}), {} over {:.1} h{}\n",
            q.substrate,
            q.beta.a,
            q.beta.b,
            q.beta.mean(),
            q.interval.0,
            q.interval.1,
            pct(q.p_block),
            q.remaining_h,
            if q.others.is_empty() {
                String::new()
            } else {
                format!(", shared with {}", q.others.join(", "))
            }
        ));
    }
    for d in p.depends.iter().filter(|d| d.after == id) {
        out.push_str(&format!("  waits for {}: {:.1} h\n", d.before, d.wait_h));
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const H: i64 = 3600;
    const T0: i64 = 1_800_000_000;

    fn close(a: f64, b: f64, tol: f64) -> bool {
        (a - b).abs() <= tol
    }

    #[test]
    fn substrates_parse_and_refuse() {
        let s = Substrate::parse("lock:staging").unwrap();
        assert_eq!((s.kind, s.name.as_str()), (SubKind::Lock, "staging"));
        assert_eq!(s.to_string(), "lock:staging");
        assert!(Substrate::parse("staging").is_err());
        assert!(Substrate::parse("door:staging").is_err());
        assert!(Substrate::parse("none:x").is_err());
        assert!(Substrate::parse("path: ").is_err());
    }

    #[test]
    fn paths_meet_by_glob_prefix() {
        assert!(paths_meet("crates/api/**", "crates/api/src/lib.rs"));
        assert!(paths_meet("crates/api/src/lib.rs", "crates/api/*"));
        assert!(paths_meet("crates/api/**", "crates/api/src/**"));
        assert!(paths_meet("README.md", "./README.md"));
        assert!(!paths_meet("crates/api/**", "crates/web/src/lib.rs"));
        assert!(!paths_meet("crates/api/a.rs", "crates/api/b.rs"));
    }

    #[test]
    fn the_design_check_values_hold_at_eight_hours() {
        // 51.3 and the hand-off check values: edge prior, 8 hours, one way.
        let s = Settings::default();
        let at8 = |k| s.edge_beta(k).p_within(8.0);
        assert!(
            close(at8(SubKind::None), 0.012, 0.002),
            "{}",
            at8(SubKind::None)
        );
        assert!(close(at8(SubKind::Branch), 0.116, 0.003));
        assert!(close(at8(SubKind::Component), 0.116, 0.003));
        assert!(close(at8(SubKind::Path), 0.268, 0.003));
        assert!(close(at8(SubKind::Reviewers), 0.268, 0.003));
        assert!(close(at8(SubKind::Schema), 0.471, 0.003));
        assert!(close(at8(SubKind::Lock), 0.623, 0.003));
        // Either way (51.6): 2% for nothing in common, 46% for one file.
        let either = |k| combine([at8(k), at8(k)]);
        assert!(close(either(SubKind::None), 0.024, 0.003));
        assert!(close(either(SubKind::Path), 0.464, 0.004));
    }

    #[test]
    fn beta_quantiles_bracket_the_mean_and_rates_predict_counts() {
        let b = Beta::prior(0.05, 10.0);
        let (lo, hi) = (b.quantile(0.05), b.quantile(0.95));
        assert!(lo < b.mean() && b.mean() < hi, "{lo} {hi}");
        assert!(close(inc_beta(b.a, b.b, hi), 0.95, 1e-6));
        // Gamma(1, 1) over 1 hour: geometric with p = 1/2; P(0) = 0.5.
        let r = Rate::prior(1.0);
        assert_eq!(r.quantile_over(1.0, 0.5), 0);
        assert_eq!(r.quantile_over(1.0, 0.75), 1);
        assert!(close(r.mean_over(8.0), 8.0, 1e-9));
        assert!(Rate::prior(TALK_LOOSE).quantile_over(8.0, 0.95) < r.quantile_over(8.0, 0.95));
    }

    fn graph(yaml: &str) -> WorkGraph {
        WorkGraph::parse(yaml).unwrap()
    }

    fn input<'a>(g: &'a WorkGraph, ids: &[&str]) -> Input<'a> {
        Input {
            graph: g,
            active: ids.iter().map(|s| (*s).to_string()).collect(),
            windows: ids
                .iter()
                .map(|s| {
                    (
                        (*s).to_string(),
                        Window {
                            start: T0,
                            finish: T0 + 8 * H,
                        },
                    )
                })
                .collect(),
            found: BTreeMap::new(),
            repos: BTreeMap::new(),
            not_read: BTreeMap::new(),
            remaining: BTreeMap::new(),
            now: T0,
            settings: Settings::default(),
            model: Model::default(),
        }
    }

    const DAY: &str = r"
schema_version: 1
program: test-day
substrates:
  lock:staging: {capacity: 1}
nodes:
  - {id: deploy-a, owner: 'session:one', uses: ['lock:staging']}
  - {id: deploy-b, owner: 'session:two', uses: ['lock:staging']}
  - {id: api-1, owner: 'session:three', uses: ['path:crates/api/**']}
  - {id: api-2, owner: 'session:four', uses: ['path:crates/api/src/lib.rs']}
  - {id: guide, owner: 'session:five', uses: ['path:docs/guide/**']}
  - {id: tool, owner: 'session:six', uses: ['path:tools/x/**']}
";

    #[test]
    fn separable_work_is_found_and_coupled_work_is_not() {
        let g = graph(DAY);
        assert!(problems(&g).is_empty(), "{:?}", problems(&g));
        let ids = ["deploy-a", "deploy-b", "api-1", "api-2", "guide", "tool"];
        let p = predict(&input(&g, &ids));
        assert_eq!(p.separable(), vec!["guide", "tool"]);
        let a = p.nodes.iter().find(|n| n.id == "deploy-a").unwrap();
        assert_eq!(a.exclusive[0].to_string(), "lock:staging");
        assert!(a.why_not.iter().any(|w| w.contains("lock:staging")));
        let api = p.nodes.iter().find(|n| n.id == "api-1").unwrap();
        assert!(close(api.max_pair, 0.464, 0.004), "{}", api.max_pair);
        // The lock is the top queue edge, at 62% over 8 hours.
        assert_eq!(p.queues[0].substrate.to_string(), "lock:staging");
        assert!(close(p.queues[0].p_block, 0.623, 0.003));
        assert_eq!(p.queues[0].capacity, Some(1));
        // The deployers share a queue substrate only: no pair edge for them.
        assert!(
            !p.pairs
                .iter()
                .any(|e| e.a == "deploy-a" && e.b == "deploy-b")
        );
        // Unrelated work talks little; the deployers and the api pair a lot.
        let t = |a: &str, b: &str| {
            p.talk
                .iter()
                .find(|t| t.a == a && t.b == b)
                .unwrap()
                .clone()
        };
        assert!(t("session:one", "session:two").coupled);
        assert!(t("session:four", "session:three").coupled);
        let loose = t("session:five", "session:six");
        assert!(!loose.coupled && close(loose.rate.mean(), 0.1, 1e-9));
    }

    #[test]
    fn found_substrates_couple_nodes_the_file_did_not() {
        let g = graph(DAY);
        let mut inp = input(&g, &["guide", "tool"]);
        assert_eq!(predict(&inp).separable(), vec!["guide", "tool"]);
        inp.found.insert(
            "tool".into(),
            vec![Substrate::parse("path:docs/guide/index.md").unwrap()],
        );
        let p = predict(&inp);
        assert_eq!(p.separable(), Vec::<&str>::new());
        assert_eq!(p.pairs[0].parts[0].kind, SubKind::Path);
    }

    #[test]
    fn one_file_name_in_two_repositories_is_not_shared() {
        let g = graph(
            r"
schema_version: 1
program: repos
repo: https://example.org/acme/app.git
nodes:
  - {id: app, owner: 'session:one', uses: ['path:README.md']}
  - {id: site, owner: 'session:two', repo: 'https://example.org/acme/site', uses: ['path:README.md']}
  - {id: both, owner: 'session:three', uses: ['path:acme/site:README.md']}
  - {id: moved, owner: 'session:four', uses: ['path:README.md', 'branch:main']}
",
        );
        assert!(problems(&g).is_empty(), "{:?}", problems(&g));
        let mut inp = input(&g, &["app", "site"]);
        assert_eq!(predict(&inp).separable(), vec!["app", "site"]);
        // A written repository wins over the node's and the graph's.
        inp = input(&g, &["app", "site", "both"]);
        assert_eq!(predict(&inp).separable(), vec!["app"]);
        // The repository of the node's pull request wins over the graph's.
        inp = input(&g, &["app", "site", "moved"]);
        inp.repos.insert("moved".into(), "acme/site".into());
        assert_eq!(predict(&inp).separable(), vec!["app"]);
        let moved = &substrates_of(&inp)["moved"];
        assert!(moved.contains(&Substrate::parse("branch:acme/site:main").unwrap()));
        // With no repository known, the same path may be the same file.
        let bare = Substrate::parse("path:README.md").unwrap();
        assert!(bare.meets(&Substrate::parse("path:acme/app:README.md").unwrap()));
    }

    #[test]
    fn a_node_that_was_not_read_is_never_separable() {
        let g = graph(DAY);
        let mut inp = input(&g, &["guide", "tool"]);
        inp.not_read
            .insert("tool".into(), "acme/app#3: no answer".into());
        let p = predict(&inp);
        assert_eq!(p.separable(), vec!["guide"]);
        let json = serde_json::to_value(&p).unwrap();
        let tool = json["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["id"] == "tool")
            .unwrap();
        assert_eq!(tool["not_read"], "acme/app#3: no answer");
        let t = render(&p, 10);
        assert!(t.contains("  tool: acme/app#3: no answer\n"), "{t}");
    }

    #[test]
    fn a_lock_with_room_for_both_is_not_shared() {
        let mut g = graph(DAY);
        let ids = ["deploy-a", "deploy-b"];
        assert_eq!(predict(&input(&g, &ids)).separable(), Vec::<&str>::new());
        g.substrates.get_mut("lock:staging").unwrap().capacity = Some(2);
        let p = predict(&input(&g, &ids));
        assert_eq!(p.separable(), ids);
        assert!(!p.talk[0].coupled);
    }

    #[test]
    fn busy_reviewers_do_not_make_unrelated_work_coupled() {
        let g = graph(DAY);
        let ids = ["guide", "tool"];
        let mut inp = input(&g, &ids);
        for id in ids {
            let r = Substrate::parse("reviewers:acme/app").unwrap();
            inp.found.insert(id.into(), vec![r]);
            let w = inp.windows.get_mut(id).unwrap();
            w.finish = T0 + 40 * H;
        }
        let p = predict(&inp);
        assert!(p.queues[0].p_block > 0.5);
        assert_eq!(p.separable(), ids);
        assert!(render(&p, 10).contains("guide (branch or review wait "));
    }

    #[test]
    fn the_expected_wait_is_the_chance_times_the_mean_block() {
        let g = graph(DAY);
        let p = predict(&input(&g, &["deploy-a", "deploy-b"]));
        let q = &p.queues[0];
        // Median 1 hour and P90 6 hours: a mean of 2.7 hours.
        assert!(close(q.wait.mean_h, 2.66, 0.01), "{}", q.wait.mean_h);
        assert!(close(q.wait.expected_h, q.p_block * q.wait.mean_h, 1e-9));
    }

    #[test]
    fn dependencies_are_certain_and_not_estimated() {
        let g = graph(
            r"
schema_version: 1
program: deps
nodes:
  - {id: first, owner: 'session:one', uses: ['path:a/**']}
  - {id: second, owner: 'session:two', depends_on: [first], uses: ['path:a/**']}
",
        );
        let mut inp = input(&g, &["first", "second"]);
        inp.remaining.insert("first".into(), 3 * H);
        let p = predict(&inp);
        assert_eq!(p.pairs, Vec::new());
        assert_eq!(p.depends.len(), 1);
        assert!(close(p.depends[0].wait_h, 3.0, 1e-9));
    }

    #[test]
    fn what_was_observed_moves_the_prediction_in_its_own_direction() {
        use crate::observe::{Blind, Event, Mark};
        let g = graph(DAY);
        let ids = ["guide", "tool", "api-1", "api-2"];
        let mut inp = input(&g, &ids);
        inp.model = Model::new(T0);
        let before = predict(&inp);
        assert!(before.separable().contains(&"guide"));
        // guide waits on tool three times in a day; tool never on guide.
        let key = edge_key("guide", "tool", SubKind::None);
        for h in 1..=24 {
            let at = T0 + h * H;
            let seen = match h % 8 {
                0 => vec![(Mark::Start, at)],
                1 if h > 1 => vec![(Mark::End, at)],
                _ => vec![],
            };
            let seen: Vec<Event> = seen
                .into_iter()
                .map(|(mark, at)| Event::Block {
                    at,
                    edge: key.clone(),
                    kind: SubKind::None,
                    mark,
                    source: "bus".into(),
                    detail: String::new(),
                })
                .collect();
            inp.model.add(
                at,
                1.0,
                &Blind::default(),
                &before.trials(),
                &before.live(),
                &seen,
            );
        }
        let after = predict(&inp);
        let pair = |p: &Prediction| {
            p.pairs
                .iter()
                .find(|e| e.a == "guide" && e.b == "tool")
                .unwrap()
                .clone()
        };
        let (was, is) = (pair(&before), pair(&after));
        assert!(is.p_ab > 0.3, "{}", is.p_ab);
        assert!(is.p_ba < 0.1, "{}", is.p_ba);
        assert!(is.wait.expected_h > was.wait.expected_h);
        assert!(!after.separable().contains(&"guide"));
    }

    #[test]
    fn bad_uses_and_capacities_are_problems() {
        let g = graph(
            r"
schema_version: 1
program: bad
substrates:
  branch:main: {capacity: 2}
  lock:x: {capacity: 0}
nodes:
  - {id: a, owner: 'session:one', uses: ['door:x']}
",
        );
        let p = problems(&g);
        assert_eq!(p.len(), 3, "{p:?}");
    }

    #[test]
    fn the_rendering_names_edges_and_the_separable_list() {
        let g = graph(DAY);
        let ids = ["deploy-a", "deploy-b", "api-1", "api-2", "guide", "tool"];
        let p = predict(&input(&g, &ids));
        let t = render(&p, 10);
        assert!(t.contains("deploy-a -> lock:staging  62%"), "{t}");
        assert!(t.contains("api-1 <-> api-2  path"), "{t}");
        assert!(
            t.ends_with("separable, no coordination needed: guide, tool\n"),
            "{t}"
        );
        let one = render_node(&p, "deploy-a").unwrap();
        assert!(
            one.starts_with("deploy-a: coupled\n  because it shares lock:staging"),
            "{one}"
        );
        assert!(one.contains("on lock:staging: a 1.50 b 8.50"), "{one}");
        assert!(render_node(&p, "nope").is_none());
    }
}
