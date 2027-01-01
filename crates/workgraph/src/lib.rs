//! The work graph (design 43): a program's expected work as data, and the
//! deterministic reconciler that compares it with what can be observed.
//!
//! [`WorkGraph`] is the file a person or a lead writes (`work-graph.v1`).
//! [`validate`] refuses a file with a cycle, an unknown dependency, a node
//! with no predicate or owner, an orphan or a credential. [`plan`] gives
//! each node's earliest finish and slack and the critical path.
//! [`reconcile`] decides one outcome per ready node (met, diverged, silent)
//! and climbs the escalation ladder; its actions are data for the caller.
//!
//! [`dist`] is the duration model of a kind of work and [`forecast`] the
//! Monte Carlo forecast (docs/workgraph.md). [`predict`] is the contract a
//! duration model answers and the bake-off that scores models on a frozen
//! snapshot of history (docs/predict.md). [`surprise`] scores each node's
//! state in bits under that forecast and sums them into drift
//! (docs/drift.md). [`resources`] is what nodes take from their machines and
//! the free room planned per machine (design 53).
//!
//! No I/O: predicate answers, artifacts, live workers, duration history and
//! the clock come in as arguments.

pub mod actual;
pub mod coupling;
pub mod dist;
pub mod forecast;
pub mod goldilocks;
pub mod hold;
pub mod hunger;
pub mod moves;
pub mod observe;
pub mod plan;
pub mod predict;
pub mod reconcile;
pub mod resources;
pub mod signals;
pub mod surprise;
pub mod validate;
pub mod waits;

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use resources::takes::Takes;

/// `schema_version` of a graph file.
pub const SCHEMA_VERSION: u32 = 1;

/// Default expected length of a node.
pub const DEFAULT_EXPECT: &str = "2h";
/// Default longest gap between artifacts before a ready node is silent.
pub const DEFAULT_QUIET: &str = "45m";
/// Default wait after a wake before reassigning.
pub const DEFAULT_REASSIGN_AFTER: &str = "30m";
/// Default wait after the previous rung before raising.
pub const DEFAULT_RAISE_AFTER: &str = "30m";
/// Default time an owner has to acknowledge a delivered order.
pub const DEFAULT_ACK_WITHIN: &str = "2m";
/// Default observations a kind's prior counts as.
pub const DEFAULT_PRIOR_WEIGHT: f64 = 2.0;
/// Default staleness probabilities for wake, reassign and raise.
pub const DEFAULT_STALENESS: [f64; 3] = [0.10, 0.02, 0.005];
/// Default Monte Carlo passes of the forecast.
pub const DEFAULT_SAMPLES: u32 = 2000;

/// `work-graph.v1`: one program's expected work.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkGraph {
    /// Always 1.
    pub schema_version: u32,
    /// Short name, `[a-z0-9-]`: the state folder and the bus topic's subject.
    pub program: String,
    /// One-line title.
    #[serde(default)]
    pub title: String,
    /// The node the program ends at; every other node must lead to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<String>,
    /// Ask route for a raise: `self`, `person:<handle>`, `role:<name>` or
    /// `team`. Empty means `self`.
    #[serde(default)]
    pub escalate_to: String,
    /// The session that leads the program, `session:<name>`. When the
    /// session view shows it stalled or stopped, the pass counts
    /// `lead_down` and raises one card to `escalate_to`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lead: Option<String>,
    /// Named groups of sessions (`session:<name>`) a node may be handed to.
    #[serde(default)]
    pub lanes: BTreeMap<String, Vec<String>>,
    /// The actions the reconciler takes; anything else is a suggestion.
    #[serde(default = "default_grants")]
    pub grants: Vec<Grant>,
    /// Defaults for every node.
    #[serde(default)]
    pub defaults: Defaults,
    /// Kinds of work: a duration prior and where history comes from.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub kinds: BTreeMap<String, Kind>,
    /// Staleness probabilities the ladder climbs on, for nodes with a kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub staleness: Option<Staleness>,
    /// When a run kind is long and needs a probe.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inchworm: Option<Inchworm>,
    /// The Monte Carlo forecast.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forecast: Option<ForecastOpts>,
    /// Queue substrates (design 51.2) by `<kind>:<name>`, with how many
    /// may hold one at once.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub substrates: BTreeMap<String, SubstrateOpts>,
    /// The repository a lane started on this program's work clones: a
    /// remote URL or a path (design 46.7). A node may name its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    /// The work.
    pub nodes: Vec<Node>,
}

/// A kind of work: what its durations look like before any history, and
/// where its history comes from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Kind {
    /// The duration before any history.
    pub prior: Prior,
    /// Where samples of its duration come from.
    #[serde(default, skip_serializing_if = "History::is_empty")]
    pub history: History,
    /// Whether the work is a run (a job that executes) rather than waiting
    /// for a merge or a decision; default true when `history.relay` is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<bool>,
    /// What a run of it takes from its machine, before any measured run
    /// (design 53.1).
    #[serde(default, skip_serializing_if = "Takes::is_empty")]
    #[schemars(extend("propertyNames" = {"enum": ["disk", "memory", "processor"]}))]
    pub takes: Takes,
}

impl Kind {
    /// Whether the kind is a run.
    pub fn is_run(&self) -> bool {
        self.run.unwrap_or(self.history.relay.is_some())
    }
}

/// A kind's duration before any history.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Prior {
    /// Median duration (`6h`).
    pub median: String,
    /// 90th percentile (`2d`), above the median.
    pub p90: String,
    /// Observations the prior counts as (default 2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weight: Option<f64>,
}

/// Where a kind's duration samples come from.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct History {
    /// A relay job-name glob: lines of `runs.tsv` that exited 0, with their
    /// seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay: Option<String>,
    /// Merged pull requests of a repository, opened to merged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prs: Option<PrsHistory>,
    /// Successful runs of a workflow, created to last updated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ci: Option<CiHistory>,
}

impl History {
    /// No source.
    pub fn is_empty(&self) -> bool {
        self.relay.is_none() && self.prs.is_none() && self.ci.is_none()
    }
}

/// Merged pull requests as history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PrsHistory {
    /// `owner/repo`.
    pub repo: String,
}

/// Successful workflow runs as history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CiHistory {
    /// `owner/repo`.
    pub repo: String,
    /// Workflow file name or name.
    pub workflow: String,
}

/// Staleness probabilities, wake > reassign > raise.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Staleness {
    /// Wake the owner when `p` falls below this (0.10).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wake: Option<f64>,
    /// Reassign when `p` falls below this (0.02).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reassign: Option<f64>,
    /// Raise when `p` falls below this (0.005).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raise: Option<f64>,
}

/// When a run kind is long (design 38).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Inchworm {
    /// A run kind whose median is at least this is long (`30m`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub long_after: Option<String>,
}

/// The Monte Carlo forecast.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ForecastOpts {
    /// Passes (2000).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub samples: Option<u32>,
}

fn default_grants() -> Vec<Grant> {
    vec![Grant::Wake, Grant::Raise]
}

/// An action the reconciler may take without asking.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Grant {
    /// Message the owner, and type into its pane when it is idle.
    Wake,
    /// Hand a silent node to a live worker of its lane.
    Reassign,
    /// Raise an ask to a person.
    Raise,
    /// Let goldilocks, when acting, start a lane on a ready node (design
    /// 46.7).
    Start,
}

/// Defaults for every node.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Defaults {
    /// Expected length of a node (`2h`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expect: Option<String>,
    /// Longest gap between artifacts before a ready node is silent (`45m`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quiet: Option<String>,
    /// Wait after a wake before reassigning (`30m`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reassign_after: Option<String>,
    /// Wait after the previous rung before raising (`30m`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raise_after: Option<String>,
    /// Add a node for a pull request an artifact names and no node does.
    #[serde(default)]
    pub discover: bool,
    /// Time an owner has to acknowledge a delivered order (`2m`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ack_within: Option<String>,
}

/// One piece of work.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Node {
    /// `[A-Za-z0-9._-]`, unique in the graph.
    pub id: String,
    /// One line.
    #[serde(default)]
    pub title: String,
    /// `person:<handle>`, `session:<name>`, `lane:<name>` or `unassigned`.
    #[serde(default)]
    pub owner: String,
    /// Node ids this one waits for.
    #[serde(default)]
    pub depends_on: Vec<String>,
    /// The done-predicate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done: Option<Predicate>,
    /// What shows it released (a tag, a release record), for checking a
    /// `released` claim (docs/drift.md).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release: Option<Predicate>,
    /// What shows it deployed (a relay job, a deploy record, a command
    /// that checks the running version), for checking a `deployed` claim.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deploy: Option<Predicate>,
    /// Expected length, overriding the default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expect: Option<String>,
    /// Longest gap between artifacts, overriding the default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quiet: Option<String>,
    /// The artifact expected next; default from the predicate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<ArtifactKind>,
    /// The exact next step, sent in a wake.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<String>,
    /// Extra places activity for this node shows.
    #[serde(default, skip_serializing_if = "Watch::is_empty")]
    pub watch: Watch,
    /// The ladder may hand the node to a worker of its lane.
    #[serde(default)]
    pub reassign: bool,
    /// The lane a reassignment draws from, when the owner is not a lane.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lane: Option<String>,
    /// The kind of work, a name in `kinds`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// The seconds-long check that must pass before a long run starts and
    /// again when it overruns: any done-predicate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe: Option<Predicate>,
    /// What it shares with other work (design 51.2), `<kind>:<name>`:
    /// `path`, `component`, `schema`, `lock`, `signer`, `record`, `branch`
    /// or `reviewers`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub uses: Vec<String>,
    /// The repository a lane started on this node clones, when not the
    /// graph's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    /// The branch a lane started on this node works on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// What it takes from its machine, replacing its kind's part by part
    /// (design 53.1).
    #[serde(default, skip_serializing_if = "Takes::is_empty")]
    #[schemars(extend("propertyNames" = {"enum": ["disk", "memory", "processor"]}))]
    pub takes: Takes,
}

/// A queue substrate's settings.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SubstrateOpts {
    /// How many nodes may hold it at once (default 1); only for `lock`,
    /// `signer` and `record`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capacity: Option<u32>,
}

/// Extra places a node's activity shows.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Watch {
    /// Pull requests, `owner/repo#n`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prs: Vec<String>,
    /// Branches, `owner/repo:branch`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub branches: Vec<String>,
    /// A relay job-name glob.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub relay: Vec<String>,
    /// Words a bus message must contain to count for this node.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bus: Vec<String>,
}

impl Watch {
    /// Nothing watched.
    pub fn is_empty(&self) -> bool {
        self.prs.is_empty()
            && self.branches.is_empty()
            && self.relay.is_empty()
            && self.bus.is_empty()
    }
}

/// A machine-checkable test that a node is done (design 43.2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Predicate {
    /// The pull request is merged.
    PrMerged {
        /// `owner/repo#n`.
        pr: String,
    },
    /// Approved, and every check on its head passed or was skipped.
    PrGreenApproved {
        /// `owner/repo#n`.
        pr: String,
    },
    /// The newest completed run of the workflow succeeded.
    CiRunSuccess {
        /// `owner/repo`.
        repo: String,
        /// Workflow file name or name.
        workflow: String,
        /// Branch the run is on.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        branch: Option<String>,
        /// Commit the run is for.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sha: Option<String>,
    },
    /// A relay run whose job name matches the glob ended with exit 0.
    RelayJobExit0 {
        /// Job-name glob.
        job: String,
        /// Only runs that ended after this time (RFC 3339) count.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after: Option<String>,
    },
    /// The file at a ref matches the regex.
    FileContains {
        /// `owner/repo`, or an absolute path to a local repository.
        repo: String,
        /// Path in the repository.
        path: String,
        /// Regular expression.
        regex: String,
        /// Ref; default the default branch (`HEAD` locally).
        #[serde(default, rename = "ref", skip_serializing_if = "Option::is_none")]
        git_ref: Option<String>,
    },
    /// The tag exists.
    TagExists {
        /// `owner/repo`, or an absolute path to a local repository.
        repo: String,
        /// Tag name.
        tag: String,
    },
    /// The command exits 0, run read-only and offline in a sandbox.
    CommandExit0 {
        /// Program and arguments, no shell.
        argv: Vec<String>,
        /// Allow the network.
        #[serde(default)]
        network: bool,
        /// Time limit (`30s`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        timeout: Option<String>,
    },
    /// A named person approved it with `foremain dag approve`.
    Manual {
        /// `person:<handle>`.
        approver: String,
    },
}

impl Predicate {
    /// The artifact kind this predicate's work produces next.
    pub fn default_next(&self) -> ArtifactKind {
        match self {
            Predicate::PrMerged { .. } | Predicate::PrGreenApproved { .. } => ArtifactKind::Pr,
            Predicate::CiRunSuccess { .. } => ArtifactKind::CiRun,
            Predicate::RelayJobExit0 { .. } => ArtifactKind::RelayJob,
            Predicate::FileContains { .. } | Predicate::TagExists { .. } => ArtifactKind::Commit,
            Predicate::CommandExit0 { .. } | Predicate::Manual { .. } => ArtifactKind::Any,
        }
    }

    /// The predicate in words, the default next step of a wake.
    pub fn words(&self) -> String {
        match self {
            Predicate::PrMerged { pr } => format!("get {pr} merged"),
            Predicate::PrGreenApproved { pr } => format!("get {pr} green and approved"),
            Predicate::CiRunSuccess {
                repo,
                workflow,
                branch,
                sha,
            } => {
                let on = match (branch, sha) {
                    (_, Some(s)) => format!(" for {}", short(s)),
                    (Some(b), None) => format!(" on {b}"),
                    (None, None) => String::new(),
                };
                format!("a passing {workflow} run in {repo}{on}")
            }
            Predicate::RelayJobExit0 { job, .. } => format!("a relay run of {job} that exits 0"),
            Predicate::FileContains {
                repo, path, regex, ..
            } => format!("{repo}:{path} matching /{regex}/"),
            Predicate::TagExists { repo, tag } => format!("tag {tag} in {repo}"),
            Predicate::CommandExit0 { argv, .. } => format!("`{}` exiting 0", argv.join(" ")),
            Predicate::Manual { approver } => format!("approval by {approver}"),
        }
    }

    /// The pull request this predicate names, if any.
    pub fn pr(&self) -> Option<&str> {
        match self {
            Predicate::PrMerged { pr } | Predicate::PrGreenApproved { pr } => Some(pr),
            _ => None,
        }
    }
}

fn short(sha: &str) -> &str {
    sha.get(..12).unwrap_or(sha)
}

/// What kind of thing a node's work produced.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactKind {
    /// Activity on a pull request: a commit, comment, review or check.
    Pr,
    /// A commit on a branch.
    Commit,
    /// A CI workflow run.
    CiRun,
    /// A relay job queued, running or ended.
    RelayJob,
    /// A bus message.
    Bus,
    /// Any of these.
    Any,
}

impl ArtifactKind {
    /// The word in status lines.
    pub fn word(self) -> &'static str {
        match self {
            ArtifactKind::Pr => "pr",
            ArtifactKind::Commit => "commit",
            ArtifactKind::CiRun => "ci_run",
            ArtifactKind::RelayJob => "relay_job",
            ArtifactKind::Bus => "bus",
            ArtifactKind::Any => "any",
        }
    }
}

/// A node's owner, parsed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Owner {
    /// A person, by handle.
    Person(String),
    /// A session, by name, tab name or id prefix.
    Session(String),
    /// Any live worker of a lane.
    Lane(String),
    /// Explicitly nobody.
    Unassigned,
}

impl Owner {
    /// Parse an owner field.
    pub fn parse(s: &str) -> Result<Owner, String> {
        let s = s.trim();
        if s == "unassigned" {
            return Ok(Owner::Unassigned);
        }
        let (kind, name) = s
            .split_once(':')
            .ok_or_else(|| format!("owner {s:?} is not person:, session:, lane: or unassigned"))?;
        if name.is_empty() || name.chars().any(char::is_whitespace) {
            return Err(format!("owner {s:?} has no name"));
        }
        match kind {
            "person" => Ok(Owner::Person(name.to_owned())),
            "session" => Ok(Owner::Session(name.to_owned())),
            "lane" => Ok(Owner::Lane(name.to_owned())),
            _ => Err(format!(
                "owner {s:?} is not person:, session:, lane: or unassigned"
            )),
        }
    }

    /// The bare name an artifact's `by` is compared with.
    pub fn name(&self) -> &str {
        match self {
            Owner::Person(n) | Owner::Session(n) | Owner::Lane(n) => n,
            Owner::Unassigned => "",
        }
    }
}

/// A pull request reference, `owner/repo#n`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct PrRef {
    /// `owner/repo`.
    pub repo: String,
    /// Number.
    pub number: u64,
}

impl PrRef {
    /// Parse `owner/repo#n`.
    pub fn parse(s: &str) -> Option<PrRef> {
        let (repo, n) = s.trim().split_once('#')?;
        let number = n.parse().ok().filter(|&n| n > 0)?;
        valid_repo(repo).then(|| PrRef {
            repo: repo.to_owned(),
            number,
        })
    }
}

impl std::fmt::Display for PrRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}#{}", self.repo, self.number)
    }
}

/// `owner/repo` with GitHub's characters.
pub fn valid_repo(s: &str) -> bool {
    let ok = |p: &str| {
        !p.is_empty()
            && p.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    matches!(s.split_once('/'), Some((o, r)) if ok(o) && ok(r))
}

/// Pull requests a text names: `owner/repo#n`, and `#n` meaning `repo`.
pub fn refs_in(text: &str, repo: &str) -> Vec<String> {
    let re = regex::Regex::new(r"(?:\b([A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+))?#([0-9]+)\b")
        .expect("the reference pattern compiles");
    let mut out: Vec<String> = re
        .captures_iter(text)
        .filter_map(|c| {
            let r = c.get(1).map_or(repo, |m| m.as_str());
            PrRef::parse(&format!("{r}#{}", &c[2])).map(|p| p.to_string())
        })
        .collect();
    out.sort();
    out.dedup();
    out
}

/// Whether `text` matches `pattern` (a `file_contains` predicate).
pub fn text_matches(pattern: &str, text: &str) -> Result<bool, String> {
    regex::Regex::new(pattern)
        .map(|re| re.is_match(text))
        .map_err(|e| format!("regex {pattern:?}: {e}"))
}

/// A duration field in seconds (`90s`, `45m`, `2h`, `1h30m`).
pub fn secs(s: &str) -> Option<i64> {
    foremain_core::inchworm_gate::parse_duration(s)
        .filter(|&n| n > 0)
        .and_then(|n| i64::try_from(n).ok())
}

/// Node timing, resolved against the defaults.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timing {
    /// Expected length, seconds.
    pub expect: i64,
    /// Longest gap between artifacts, seconds.
    pub quiet: i64,
    /// Wait after a wake before reassigning, seconds.
    pub reassign_after: i64,
    /// Wait after the previous rung before raising, seconds.
    pub raise_after: i64,
    /// Time an owner has to acknowledge a delivered order, seconds.
    pub ack_within: i64,
}

impl WorkGraph {
    /// Parse a graph file (YAML, of which JSON is a subset).
    pub fn parse(text: &str) -> Result<WorkGraph, String> {
        serde_norway::from_str(text).map_err(|e| format!("the graph does not parse: {e}"))
    }

    /// The node with this id.
    pub fn node(&self, id: &str) -> Option<&Node> {
        self.nodes.iter().find(|n| n.id == id)
    }

    /// The name a node of this graph goes by outside it, `<program>/<id>`.
    pub fn full_id(&self, id: &str) -> String {
        format!("{}/{id}", self.program)
    }

    /// The lead session's name, from `lead: session:<name>`.
    pub fn lead_session(&self) -> Option<&str> {
        self.lead.as_deref()?.strip_prefix("session:")
    }

    /// Whether an action is granted.
    pub fn granted(&self, g: Grant) -> bool {
        self.grants.contains(&g)
    }

    /// A node's timing. Validation has refused unparseable durations; a bad
    /// one here falls to the built-in default.
    pub fn timing(&self, n: &Node) -> Timing {
        let pick = |own: Option<&String>, def: Option<&String>, builtin: &str| {
            own.or(def)
                .and_then(|s| secs(s))
                .or_else(|| secs(builtin))
                .unwrap_or(0)
        };
        let d = &self.defaults;
        Timing {
            expect: pick(n.expect.as_ref(), d.expect.as_ref(), DEFAULT_EXPECT),
            quiet: pick(n.quiet.as_ref(), d.quiet.as_ref(), DEFAULT_QUIET),
            reassign_after: pick(None, d.reassign_after.as_ref(), DEFAULT_REASSIGN_AFTER),
            raise_after: pick(None, d.raise_after.as_ref(), DEFAULT_RAISE_AFTER),
            ack_within: pick(None, d.ack_within.as_ref(), DEFAULT_ACK_WITHIN),
        }
    }

    /// Staleness thresholds `[wake, reassign, raise]`.
    pub fn staleness(&self) -> [f64; 3] {
        let s = self.staleness.clone().unwrap_or_default();
        let [w, re, ra] = DEFAULT_STALENESS;
        [
            s.wake.unwrap_or(w),
            s.reassign.unwrap_or(re),
            s.raise.unwrap_or(ra),
        ]
    }

    /// Seconds from which a run kind is long.
    pub fn long_after(&self) -> i64 {
        self.inchworm
            .as_ref()
            .and_then(|i| i.long_after.as_deref())
            .and_then(secs)
            .unwrap_or(i64::try_from(foremain_core::inchworm_gate::LONG_AFTER_SECS).unwrap_or(1800))
    }

    /// Monte Carlo passes of the forecast.
    pub fn samples(&self) -> u32 {
        self.forecast
            .as_ref()
            .and_then(|f| f.samples)
            .unwrap_or(DEFAULT_SAMPLES)
    }

    /// A kind's prior fit, when its durations parse.
    pub fn prior_fit(k: &Kind) -> Option<dist::Fit> {
        let median = secs(&k.prior.median)?;
        let p90 = secs(&k.prior.p90)?;
        #[allow(clippy::cast_precision_loss)]
        Some(dist::Fit::prior(
            median as f64,
            p90 as f64,
            k.prior.weight.unwrap_or(DEFAULT_PRIOR_WEIGHT),
        ))
    }

    /// The artifact kind a node expects next, before any divergence.
    pub fn expected_kind(n: &Node) -> ArtifactKind {
        n.next
            .or_else(|| n.done.as_ref().map(Predicate::default_next))
            .unwrap_or(ArtifactKind::Any)
    }

    /// Every pull request a node or its watch names.
    pub fn named_prs(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for n in &self.nodes {
            if let Some(p) = n.done.as_ref().and_then(Predicate::pr) {
                out.push(p.to_owned());
            }
            out.extend(n.watch.prs.iter().cloned());
        }
        out.sort();
        out.dedup();
        out
    }

    /// Node ids in an order where every dependency comes first. Only
    /// meaningful on a validated (acyclic) graph; nodes in a cycle are left
    /// out.
    pub fn topo_order(&self) -> Vec<String> {
        let mut indeg: BTreeMap<&str, usize> = BTreeMap::new();
        let mut users: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for n in &self.nodes {
            indeg.entry(n.id.as_str()).or_insert(0);
        }
        for n in &self.nodes {
            for d in &n.depends_on {
                if indeg.contains_key(d.as_str()) {
                    *indeg.entry(n.id.as_str()).or_insert(0) += 1;
                    users.entry(d.as_str()).or_default().push(n.id.as_str());
                }
            }
        }
        // Ready nodes in file order, so the order is stable.
        let pos: BTreeMap<&str, usize> = self
            .nodes
            .iter()
            .enumerate()
            .map(|(i, n)| (n.id.as_str(), i))
            .collect();
        let mut ready: Vec<&str> = indeg
            .iter()
            .filter(|(_, d)| **d == 0)
            .map(|(k, _)| *k)
            .collect();
        ready.sort_by_key(|k| pos[k]);
        let mut out = Vec::new();
        while !ready.is_empty() {
            let k = ready.remove(0);
            out.push(k.to_owned());
            for u in users.get(k).cloned().unwrap_or_default() {
                let e = indeg.get_mut(u).expect("every user is a node");
                *e -= 1;
                if *e == 0 {
                    ready.push(u);
                    ready.sort_by_key(|k| pos[k]);
                }
            }
        }
        out
    }
}

/// The graph file and the status file are versioned formats (design 12),
/// published as `schemas/work-graph.v1.json` and
/// `schemas/work-graph-status.v1.json`.
impl foremain_core::schema::Versioned for WorkGraph {
    const SCHEMA: &'static str = "work-graph";
    const VERSION: u32 = SCHEMA_VERSION;
}

impl foremain_core::schema::Versioned for reconcile::Status {
    const SCHEMA: &'static str = "work-graph-status";
    const VERSION: u32 = reconcile::STATE_SCHEMA_VERSION;
}

/// The drift report (docs/drift.md), published as
/// `schemas/work-graph-drift.v1.json`.
impl foremain_core::schema::Versioned for surprise::Report {
    const SCHEMA: &'static str = "work-graph-drift";
    const VERSION: u32 = surprise::REPORT_SCHEMA_VERSION;
}

/// The prediction seam's formats (docs/predict.md): the snapshot and report
/// files, and the request and response lines a model speaks.
impl foremain_core::schema::Versioned for predict::Snapshot {
    const SCHEMA: &'static str = "predict-snapshot";
    const VERSION: u32 = predict::SCHEMA_VERSION;
}

impl foremain_core::schema::Versioned for predict::Report {
    const SCHEMA: &'static str = "predict-report";
    const VERSION: u32 = predict::SCHEMA_VERSION;
}

impl foremain_core::schema::Versioned for predict::Request {
    const SCHEMA: &'static str = "predict-request";
    const VERSION: u32 = predict::WIRE_VERSION;
}

impl foremain_core::schema::Versioned for predict::Response {
    const SCHEMA: &'static str = "predict-response";
    const VERSION: u32 = predict::WIRE_VERSION;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_graph_with_every_predicate_kind() {
        let g = WorkGraph::parse(
            r#"
schema_version: 1
program: demo
nodes:
  - {id: a, owner: "session:w1", done: {kind: pr_merged, pr: "acme/app#12"}}
  - {id: b, owner: "person:ana", depends_on: [a], done: {kind: pr_green_approved, pr: "acme/app#13"}}
  - {id: c, owner: unassigned, depends_on: [b], done: {kind: ci_run_success, repo: acme/app, workflow: ci.yml, branch: main}}
  - {id: d, owner: "lane:l", depends_on: [c], done: {kind: relay_job_exit0, job: "soak-*"}}
  - {id: e, owner: unassigned, depends_on: [d], done: {kind: file_contains, repo: acme/app, path: docs/x.md, regex: "measured", ref: main}}
  - {id: f, owner: unassigned, depends_on: [e], done: {kind: tag_exists, repo: acme/app, tag: v1.0.0}}
  - {id: g, owner: unassigned, depends_on: [f], done: {kind: command_exit0, argv: [test, -f, /etc/hostname]}}
  - {id: h, owner: unassigned, depends_on: [g], done: {kind: manual, approver: "person:ana"}}
lanes: {l: ["session:w2"]}
"#,
        )
        .unwrap();
        assert_eq!(g.nodes.len(), 8);
        assert_eq!(g.grants, vec![Grant::Wake, Grant::Raise]);
        assert_eq!(
            g.nodes[4].done,
            Some(Predicate::FileContains {
                repo: "acme/app".into(),
                path: "docs/x.md".into(),
                regex: "measured".into(),
                git_ref: Some("main".into()),
            })
        );
        assert_eq!(g.topo_order(), ["a", "b", "c", "d", "e", "f", "g", "h"]);
        assert_eq!(
            WorkGraph::expected_kind(&g.nodes[3]),
            ArtifactKind::RelayJob
        );
    }

    #[test]
    fn an_unknown_field_or_predicate_kind_does_not_parse() {
        let base = "schema_version: 1\nprogram: p\nnodes:\n  - {id: a, owner: unassigned, done: ";
        assert!(
            WorkGraph::parse(&format!("{base}{{kind: pr_merged, pr: a/b#1, x: 1}}}}\n")).is_err()
        );
        assert!(WorkGraph::parse(&format!("{base}{{kind: merged_somehow}}}}\n")).is_err());
        assert!(
            WorkGraph::parse("schema_version: 1\nprogram: p\ngrants: [merge]\nnodes: []\n")
                .is_err()
        );
    }

    #[test]
    fn owners_and_pr_refs_parse() {
        assert_eq!(
            Owner::parse("session:fix-1"),
            Ok(Owner::Session("fix-1".into()))
        );
        assert_eq!(Owner::parse("unassigned"), Ok(Owner::Unassigned));
        assert!(Owner::parse("bob").is_err());
        assert!(Owner::parse("robot:x").is_err());
        assert!(Owner::parse("person:").is_err());
        assert_eq!(
            PrRef::parse("acme/app#12"),
            Some(PrRef {
                repo: "acme/app".into(),
                number: 12
            })
        );
        assert_eq!(PrRef::parse("acme#12"), None);
        assert_eq!(PrRef::parse("acme/app#0"), None);
        assert_eq!(PrRef::parse("acme/app#x"), None);
    }

    #[test]
    fn timing_falls_back_node_then_defaults_then_builtin() {
        let g = WorkGraph::parse(
            "schema_version: 1\nprogram: p\ndefaults: {quiet: 20m}\nnodes:\n  - {id: a, owner: unassigned, expect: 3h}\n",
        )
        .unwrap();
        let t = g.timing(&g.nodes[0]);
        assert_eq!(
            (t.expect, t.quiet, t.reassign_after, t.raise_after),
            (10_800, 1200, 1800, 1800)
        );
    }
}
