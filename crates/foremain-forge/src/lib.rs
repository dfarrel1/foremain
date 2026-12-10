//! The forge interface (design 21.3) and its implementations.
//!
//! foremAIn asks a forge a small set of questions: which pull requests
//! exist, whether a branch was merged, who reviewed, which checks passed and
//! which are required, what the branch protection says, and what an issue
//! holds. Each implementation answers what its forge can and declares the
//! rest, so `foremain forge status` can say what degrades:
//!
//! | Implementation | How |
//! |---|---|
//! | [`github::GitHub`] | The person's own `gh` login |
//! | [`forgejo::Forgejo`] | Forgejo or Gitea REST API v1, token from an environment variable |
//! | [`plain::PlainGit`] | No forge API: branches, `Reviewed-by:` trailers and signed notes under `refs/notes/review` and `refs/notes/checks` |
//!
//! Every forge call runs on the controller (design 23.1): the machine that
//! holds the person's `gh` login and the token variable. Nothing here runs
//! on, or sends a credential to, a remote worker; a worker job's result is
//! never read as a forge check (23.10).
//!
//! A forge that cannot be asked (not installed, not reachable, refused) is
//! an error, never an empty answer: an empty list from a failed call would
//! read as "no open pull requests". Callers decide what an error means.

use std::fmt;
use std::path::PathBuf;

use serde::Serialize;

pub mod claims;
pub mod forgejo;
pub mod github;
pub mod http;
pub mod plain;

/// Which forge answers for a repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    /// GitHub (or GitHub Enterprise) through `gh`.
    GitHub,
    /// Forgejo through REST API v1.
    Forgejo,
    /// Gitea through REST API v1 (the API Forgejo shares).
    Gitea,
    /// No forge API: plain git over SSH, HTTP or a local path.
    Git,
}

impl Kind {
    /// The word used in `.foremain.yaml` and in output.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::GitHub => "github",
            Self::Forgejo => "forgejo",
            Self::Gitea => "gitea",
            Self::Git => "none",
        }
    }
}

impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::GitHub => "GitHub",
            Self::Forgejo => "Forgejo",
            Self::Gitea => "Gitea",
            Self::Git => "plain git",
        })
    }
}

/// One operation of the interface (design 21.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Op {
    /// `pr.create`.
    PrCreate,
    /// `pr.list`.
    PrList,
    /// `pr.get`.
    PrGet,
    /// `pr.merged_proof`.
    MergedProof,
    /// `reviews.list`.
    ReviewsList,
    /// `reviews.request`.
    ReviewsRequest,
    /// `checks.list`.
    ChecksList,
    /// `protection.get`.
    ProtectionGet,
    /// `issues.get`.
    IssuesGet,
    /// `issues.list`.
    IssuesList,
    /// `issues.comment`.
    IssuesComment,
    /// `issues.assign` (set exactly these assignees).
    IssuesAssign,
    /// `events.poll`.
    EventsPoll,
    /// `identity.login`.
    IdentityLogin,
}

impl Op {
    /// Every operation, in the design's order.
    pub const ALL: &[Op] = &[
        Op::PrCreate,
        Op::PrList,
        Op::PrGet,
        Op::MergedProof,
        Op::ReviewsList,
        Op::ReviewsRequest,
        Op::ChecksList,
        Op::ProtectionGet,
        Op::IssuesGet,
        Op::IssuesList,
        Op::IssuesComment,
        Op::IssuesAssign,
        Op::EventsPoll,
        Op::IdentityLogin,
    ];

    /// The design's name for it.
    pub fn as_str(self) -> &'static str {
        match self {
            Op::PrCreate => "pr.create",
            Op::PrList => "pr.list",
            Op::PrGet => "pr.get",
            Op::MergedProof => "pr.merged_proof",
            Op::ReviewsList => "reviews.list",
            Op::ReviewsRequest => "reviews.request",
            Op::ChecksList => "checks.list",
            Op::ProtectionGet => "protection.get",
            Op::IssuesGet => "issues.get",
            Op::IssuesList => "issues.list",
            Op::IssuesComment => "issues.comment",
            Op::IssuesAssign => "issues.assign",
            Op::EventsPoll => "events.poll",
            Op::IdentityLogin => "identity.login",
        }
    }
}

/// How well an implementation supports an operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "support", content = "how", rename_all = "kebab-case")]
pub enum Support {
    /// Answered by the forge.
    Full,
    /// Answered by a replacement (design 21.4), described.
    Degraded(&'static str),
    /// Not answered, with the reason.
    Unavailable(&'static str),
}

/// Why a forge question went unanswered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ErrorKind {
    /// The program (`gh`) is not installed.
    NotInstalled,
    /// The implementation does not do this operation.
    Unsupported,
    /// The forge refused the credentials, or none were given.
    Auth,
    /// The repository, pull request, branch or issue does not exist.
    NotFound,
    /// The call failed for another reason (network, timeout, bad answer).
    Failed,
}

/// A forge error: what failed, why, and the command that fixes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ForgeError {
    /// The class of failure.
    pub kind: ErrorKind,
    /// What failed.
    pub what: String,
    /// Why.
    pub why: String,
    /// What to run or change.
    pub fix: String,
}

impl ForgeError {
    /// A new error.
    pub fn new(
        kind: ErrorKind,
        what: impl Into<String>,
        why: impl Into<String>,
        fix: impl Into<String>,
    ) -> Self {
        Self {
            kind,
            what: what.into(),
            why: why.into(),
            fix: fix.into(),
        }
    }

    /// The operation is not done by this forge.
    pub fn unsupported(kind: Kind, op: Op, why: &str) -> Self {
        Self::new(
            ErrorKind::Unsupported,
            format!("{} is not available on {kind}", op.as_str()),
            why,
            "run `foremain forge status` to see what this forge supports and what replaces the rest",
        )
    }
}

impl fmt::Display for ForgeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}\n  why: {}\n  fix: {}", self.what, self.why, self.fix)
    }
}

impl std::error::Error for ForgeError {}

/// Result of a forge call.
pub type Result<T> = std::result::Result<T, ForgeError>;

/// A pull request's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum PrState {
    /// Open.
    Open,
    /// Closed without merging.
    Closed,
    /// Merged.
    Merged,
}

/// Which pull requests to list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum StateFilter {
    /// Open only.
    Open,
    /// Closed without merging.
    Closed,
    /// Merged only.
    Merged,
    /// Every state.
    All,
}

impl StateFilter {
    /// Whether `s` passes the filter.
    pub fn admits(self, s: PrState) -> bool {
        matches!(
            (self, s),
            (Self::All, _)
                | (Self::Open, PrState::Open)
                | (Self::Closed, PrState::Closed)
                | (Self::Merged, PrState::Merged)
        )
    }
}

/// A pull request (or merge request).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Pr {
    /// Number on the forge; 0 for a plain-git branch standing in for one.
    pub number: u64,
    /// Title.
    pub title: String,
    /// State.
    pub state: PrState,
    /// Head branch name.
    pub head: String,
    /// Head commit, when the forge reports it.
    pub head_sha: Option<String>,
    /// Base branch name.
    pub base: String,
    /// Web address.
    pub url: Option<String>,
    /// Author's login.
    pub author: Option<String>,
    /// Whether the forge says it can merge cleanly, when it says.
    pub mergeable: Option<bool>,
    /// The merge commit, for a merged pull request.
    pub merge_commit: Option<String>,
    /// When it was opened (RFC 3339), when the forge says.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    /// What holds its merge for a person; read only when the query asks
    /// ([`PrQuery::holds`]).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub holds: Vec<Hold>,
}

/// A hold older than this many hours is an ask: the person it waits on is
/// asked, not left to notice.
pub const ASK_AFTER_HOURS: i64 = 24;

/// What a pull request's merge waits on: a person, never a machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Hold {
    /// Where the hold was read.
    pub kind: HoldKind,
    /// What it waits on, in the author's words or the job's name.
    pub what: String,
    /// When it started (RFC 3339): the pull request's opening for a body
    /// line, the job's start for an environment approval.
    pub since: Option<String>,
}

/// Where a [`Hold`] was read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum HoldKind {
    /// A `Held on: <what>` line in the pull request's body.
    Body,
    /// A job on the head waiting for a person to approve its environment.
    Environment,
}

impl Hold {
    /// Whole hours since the hold started, or `None` when its start is unknown.
    pub fn age_hours(&self, now_unix: i64) -> Option<i64> {
        let since = foremain_core::time::Timestamp::parse(self.since.as_deref()?)?.unix;
        Some((now_unix - since).max(0) / 3600)
    }

    /// Whether the hold is old enough to ask about ([`ASK_AFTER_HOURS`]).
    pub fn is_ask(&self, now_unix: i64) -> bool {
        self.age_hours(now_unix)
            .is_some_and(|h| h >= ASK_AFTER_HOURS)
    }
}

/// The holds a pull request's body names: one per line of the form
/// `Held on: <what>` (case ignored; a list marker, quote or bold label around
/// it is fine; the colon is required, so prose such as "held on the
/// registry" is not a hold).
pub fn body_holds(body: &str, since: Option<&str>) -> Vec<Hold> {
    body.lines()
        .filter_map(|line| {
            let l = line.trim_start_matches(|c: char| {
                c.is_whitespace() || matches!(c, '>' | '*' | '_' | '-')
            });
            let head = l.get(..7)?;
            if !head.eq_ignore_ascii_case("held on") {
                return None;
            }
            let rest = l[7..].trim_start_matches(['*', '_']).trim_start();
            let what = rest
                .strip_prefix(':')?
                .trim()
                .trim_matches(['*', '_'])
                .trim();
            (!what.is_empty()).then(|| Hold {
                kind: HoldKind::Body,
                what: what.to_owned(),
                since: since.map(str::to_owned),
            })
        })
        .collect()
}

/// What to list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrQuery {
    /// Which states.
    pub state: StateFilter,
    /// Only pull requests from this head branch.
    pub head: Option<String>,
    /// Only pull requests authored by the forge login in use.
    pub mine: bool,
    /// At most this many.
    pub limit: u32,
    /// Also read what holds each one for a person ([`Pr::holds`]).
    pub holds: bool,
}

impl PrQuery {
    /// Pull requests in `state`, up to 100.
    pub fn new(state: StateFilter) -> Self {
        Self {
            state,
            head: None,
            mine: false,
            limit: 100,
            holds: false,
        }
    }

    /// Only from `branch`.
    #[must_use]
    pub fn head(mut self, branch: &str) -> Self {
        self.head = Some(branch.to_owned());
        self
    }

    /// Only the caller's own.
    #[must_use]
    pub fn mine(mut self) -> Self {
        self.mine = true;
        self
    }

    /// At most `n`.
    #[must_use]
    pub fn limit(mut self, n: u32) -> Self {
        self.limit = n;
        self
    }

    /// Also read each one's holds ([`Pr::holds`]): the body and the head's
    /// waiting jobs, which a plain list does not fetch.
    #[must_use]
    pub fn holds(mut self) -> Self {
        self.holds = true;
        self
    }
}

/// A pull request to open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewPr {
    /// Head branch, already pushed.
    pub head: String,
    /// Base branch.
    pub base: String,
    /// Title.
    pub title: String,
    /// Body.
    pub body: String,
}

/// What `pr.create` produced.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "created", rename_all = "kebab-case")]
pub enum Created {
    /// A pull request on the forge.
    Pr(Pr),
    /// Plain git has no pull requests: the branch is pushed, and the caller
    /// posts this review request on the bus (design 21.4).
    ReviewRequest(ReviewRequest),
}

/// A review request for the bus, the plain-git stand-in for a pull request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReviewRequest {
    /// The remote the branch is on.
    pub remote: String,
    /// Head branch.
    pub head: String,
    /// Its tip.
    pub head_sha: String,
    /// Base branch.
    pub base: String,
    /// Title.
    pub title: String,
    /// Body.
    pub body: String,
}

impl ReviewRequest {
    /// The one-line bus message.
    pub fn message(&self) -> String {
        format!(
            "review requested: {} ({}) onto {} on {}: {}",
            self.head,
            short(&self.head_sha),
            self.base,
            self.remote,
            self.title
        )
    }
}

/// Proof that a branch was merged through a pull request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MergedProof {
    /// The merged pull request.
    pub number: u64,
    /// Its merge commit, when the forge reports it.
    pub merge_commit: Option<String>,
    /// Its head commit at merge, when the forge reports it.
    pub head_sha: Option<String>,
}

/// A review's verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ReviewState {
    /// Approved.
    Approved,
    /// Changes requested.
    ChangesRequested,
    /// Commented only.
    Commented,
    /// Not yet submitted, or requested and not given.
    Pending,
    /// Dismissed.
    Dismissed,
}

impl ReviewState {
    /// Parse a forge's or a note's word for it.
    pub fn parse(s: &str) -> Option<Self> {
        Some(
            match s.to_ascii_lowercase().replace(['-', ' '], "_").as_str() {
                "approved" | "approve" => Self::Approved,
                "changes_requested" | "request_changes" => Self::ChangesRequested,
                "commented" | "comment" => Self::Commented,
                "pending" | "request_review" => Self::Pending,
                "dismissed" => Self::Dismissed,
                _ => return None,
            },
        )
    }

    /// The word used in notes and output.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Approved => "approved",
            Self::ChangesRequested => "changes-requested",
            Self::Commented => "commented",
            Self::Pending => "pending",
            Self::Dismissed => "dismissed",
        }
    }
}

/// Where a review or check result came from, which says how far to trust it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Source {
    /// The forge reported it.
    Forge,
    /// A note under `refs/notes/...` whose signature verified against the
    /// allowed signers.
    SignedNote,
    /// A note whose signature did not verify, or that no allowed-signers
    /// file could check. Shown, never counted.
    UnverifiedNote,
    /// A `Reviewed-by:` trailer: a claim in a commit message, never counted
    /// as an approval on its own.
    Trailer,
}

impl Source {
    /// Whether foremAIn may count this result (an approval, a passing check).
    pub fn trusted(self) -> bool {
        matches!(self, Self::Forge | Self::SignedNote)
    }
}

/// One review.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Review {
    /// Reviewer's login, or the signer's principal for a note.
    pub author: String,
    /// Verdict.
    pub state: ReviewState,
    /// The commit reviewed, when known.
    pub commit: Option<String>,
    /// Where it came from.
    pub source: Source,
}

/// A check's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum CheckState {
    /// Queued or running.
    Pending,
    /// Passed.
    Success,
    /// Failed.
    Failure,
    /// Errored (never a pass).
    Error,
    /// Skipped or neutral (never a pass for a required check).
    Skipped,
    /// Required but never reported for this commit.
    Missing,
}

impl CheckState {
    /// Parse a forge's or a note's word for it.
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.to_ascii_lowercase().as_str() {
            "pending" | "queued" | "in_progress" | "waiting" | "requested" | "expected" => {
                Self::Pending
            }
            "success" | "passed" | "pass" => Self::Success,
            "failure" | "failed" | "fail" | "timed_out" | "action_required" | "startup_failure" => {
                Self::Failure
            }
            "error" | "cancelled" | "warning" | "stale" => Self::Error,
            "skipped" | "neutral" => Self::Skipped,
            _ => return None,
        })
    }

    /// The word used in notes and output.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Success => "success",
            Self::Failure => "failure",
            Self::Error => "error",
            Self::Skipped => "skipped",
            Self::Missing => "missing",
        }
    }
}

/// One check on a commit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Check {
    /// Its name (context).
    pub name: String,
    /// State.
    pub state: CheckState,
    /// Whether branch protection requires it.
    pub required: bool,
    /// Where it came from.
    pub source: Source,
}

/// Branch protection, as far as the forge reports it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Protection {
    /// The branch asked about.
    pub branch: String,
    /// Whether any protection rule applies.
    pub protected: bool,
    /// Approving reviews required.
    pub required_approvals: u32,
    /// Checks that must pass.
    pub required_checks: Vec<String>,
    /// Whether commits must be signed.
    pub require_signed: bool,
    /// Who may push directly, when the forge restricts it; `None` means the
    /// forge reports no restriction beyond repository write access.
    pub push_allowed: Option<Vec<String>>,
}

/// An issue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Issue {
    /// Number.
    pub number: u64,
    /// Title.
    pub title: String,
    /// `open` or `closed`.
    pub state: String,
    /// Labels.
    pub labels: Vec<String>,
    /// Assignees' forge logins.
    pub assignees: Vec<String>,
    /// When the issue last changed (RFC 3339), when the forge reports it:
    /// a comment, a label, an assignment or a linked pull request.
    pub updated_at: Option<String>,
    /// Web address.
    pub url: Option<String>,
}

/// Every question foremAIn asks a forge. Implementations return
/// [`ErrorKind::Unsupported`] for what [`Forge::support`] says they lack.
pub trait Forge: fmt::Debug {
    /// Which forge this is.
    fn kind(&self) -> Kind;
    /// The repository, as the forge names it (`owner/name`), or the remote
    /// for plain git.
    fn target(&self) -> String;
    /// How well an operation is supported.
    fn support(&self, op: Op) -> Support;
    /// Open a pull request from an already pushed branch.
    fn pr_create(&self, new: &NewPr) -> Result<Created>;
    /// List pull requests.
    fn pr_list(&self, q: &PrQuery) -> Result<Vec<Pr>>;
    /// One pull request.
    fn pr_get(&self, number: u64) -> Result<Pr>;
    /// A merged pull request from `branch`; with `tip`, only one whose head
    /// commit is exactly `tip` (so a branch reused after a merge is not
    /// taken as merged).
    fn merged_proof(&self, branch: &str, tip: Option<&str>) -> Result<Option<MergedProof>>;
    /// Reviews of a pull request.
    fn reviews_list(&self, pr: &Pr) -> Result<Vec<Review>>;
    /// Ask `reviewer` to review.
    fn reviews_request(&self, pr: &Pr, reviewer: &str) -> Result<()>;
    /// Checks on `commit`, with the required ones of `base` marked and the
    /// required ones never reported added as [`CheckState::Missing`].
    fn checks_list(&self, commit: &str, base: Option<&str>) -> Result<Vec<Check>>;
    /// Branch protection of `branch`.
    fn protection_get(&self, branch: &str) -> Result<Protection>;
    /// One issue.
    fn issues_get(&self, number: u64) -> Result<Issue>;
    /// Issues in a state (`open`, `closed`, `all`).
    fn issues_list(&self, state: &str, limit: u32) -> Result<Vec<Issue>>;
    /// Comment on an issue.
    fn issues_comment(&self, number: u64, body: &str) -> Result<()>;
    /// Make `logins` exactly the issue's assignees (empty clears them).
    fn issues_assign(&self, number: u64, logins: &[&str]) -> Result<()>;
    /// The forge login in use.
    fn identity_login(&self) -> Result<String>;
}

/// Mark required checks and add the required ones never reported.
pub fn mark_required(mut checks: Vec<Check>, required: &[String]) -> Vec<Check> {
    for c in &mut checks {
        c.required = required.iter().any(|r| r == &c.name);
    }
    for r in required {
        if !checks.iter().any(|c| &c.name == r) {
            checks.push(Check {
                name: r.clone(),
                state: CheckState::Missing,
                required: true,
                source: Source::Forge,
            });
        }
    }
    checks
}

/// Whether every required check passed. A missing, pending, skipped or
/// untrusted required check is not a pass.
pub fn required_checks_pass(checks: &[Check]) -> bool {
    checks
        .iter()
        .filter(|c| c.required)
        .all(|c| c.state == CheckState::Success && c.source.trusted())
}

/// The first 12 characters of a commit id.
pub fn short(sha: &str) -> &str {
    sha.get(..12).unwrap_or(sha)
}

/// Where a forge setting came from, for `forge status`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum DetectedBy {
    /// `FOREMAIN_FORGE` in the environment.
    Environment,
    /// `forge.kind` in `.foremain.yaml`.
    Marker,
    /// The remote's host.
    RemoteHost,
    /// The remote is a local path or `file://` URL.
    LocalRemote,
}

/// What detection needs to know about a repository.
#[derive(Debug, Clone)]
pub struct Context {
    /// The main worktree, where `git` and `gh` run.
    pub dir: PathBuf,
    /// The remote's name.
    pub remote: String,
    /// The remote's URL.
    pub remote_url: String,
    /// The trunk branch.
    pub trunk: String,
    /// `forge:` from the marker.
    pub setting: foremain_core::marker::ForgeSetting,
}

/// The outcome of detection.
#[derive(Debug)]
pub struct Detected {
    /// The forge.
    pub forge: Box<dyn Forge>,
    /// How it was chosen.
    pub by: DetectedBy,
}

/// Public forge hosts recognised without a declaration, and their kind.
pub const KNOWN_HOSTS: &[(&str, &str)] = &[
    ("github.com", "github"),
    ("codeberg.org", "forgejo"), // no-personal: allow (a public forge host)
];

/// Which kind of forge answers for `ctx`, and why.
fn choose_kind(
    ctx: &Context,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<(String, DetectedBy)> {
    Ok(
        if let Some(k) = env("FOREMAIN_FORGE").filter(|k| !k.is_empty()) {
            (k, DetectedBy::Environment)
        } else if let Some(k) = ctx.setting.kind.clone() {
            (k, DetectedBy::Marker)
        } else if is_local(&ctx.remote_url) {
            ("none".to_owned(), DetectedBy::LocalRemote)
        } else {
            let host = host_of(&ctx.remote_url);
            let Some((_, kind)) = KNOWN_HOSTS
                .iter()
                .find(|(h, _)| host.as_deref() == Some(*h))
            else {
                return Err(ForgeError::new(
                    ErrorKind::Unsupported,
                    format!(
                        "no forge is declared for remote {} ({})",
                        ctx.remote,
                        host.as_deref().unwrap_or("unknown host")
                    ),
                    "foremAIn does not guess which forge serves a host it does not know",
                    "add to .foremain.yaml: `forge: {kind: forgejo, url: https://<host>}` (or github, gitea, none)",
                ));
            };
            ((*kind).to_owned(), DetectedBy::RemoteHost)
        },
    )
}

/// Choose the forge for one remote. Order: `FOREMAIN_FORGE` (a one-run
/// override, design 8.2), `forge.kind` in the marker, a local remote is
/// plain git, a remote on one of [`KNOWN_HOSTS`]. A hosted remote on any
/// other host is not guessed: the error says to declare `forge.kind`.
pub fn detect(ctx: &Context, env: &dyn Fn(&str) -> Option<String>) -> Result<Detected> {
    let (kind, by) = choose_kind(ctx, env)?;
    let repo = || -> Result<String> {
        ctx.setting
            .repo
            .clone()
            .or_else(|| foremain_core::git_text::slug_from_url(&ctx.remote_url))
            .ok_or_else(|| {
                ForgeError::new(
                    ErrorKind::NotFound,
                    format!(
                        "cannot read owner/name from remote URL {:?}",
                        ctx.remote_url
                    ),
                    "the forge names a repository as owner/name",
                    "set `forge: {repo: owner/name}` in .foremain.yaml",
                )
            })
    };
    let forge: Box<dyn Forge> = match kind.as_str() {
        "github" => {
            let mut slug = repo()?;
            // GitHub Enterprise: `gh --repo HOST/OWNER/REPO`.
            if let Some(h) = ctx
                .setting
                .url
                .as_deref()
                .and_then(host_of)
                .filter(|h| h != "github.com")
            {
                slug = format!("{h}/{slug}");
            }
            Box::new(github::GitHub::new(&slug, &ctx.dir))
        }
        "forgejo" | "gitea" => {
            let base = match ctx.setting.url.clone() {
                Some(u) => u,
                None => web_base(&ctx.remote_url).ok_or_else(|| {
                    ForgeError::new(
                        ErrorKind::NotFound,
                        format!(
                            "cannot tell the {kind} web address from {:?}",
                            ctx.remote_url
                        ),
                        "the REST API lives at <web address>/api/v1",
                        "set `forge: {url: https://<host>}` in .foremain.yaml",
                    )
                })?,
            };
            let var = ctx
                .setting
                .token_env
                .clone()
                .unwrap_or_else(|| forgejo::DEFAULT_TOKEN_ENV.to_owned());
            let token = env(&var).filter(|t| !t.is_empty());
            let k = if kind == "gitea" {
                Kind::Gitea
            } else {
                Kind::Forgejo
            };
            Box::new(forgejo::Forgejo::new(
                k,
                &base,
                &repo()?,
                token,
                &var,
                Box::new(http::Ureq::new()),
            ))
        }
        "none" => Box::new(plain::PlainGit::new(&ctx.dir, &ctx.remote, &ctx.trunk)),
        "gitlab" => {
            return Err(ForgeError::new(
                ErrorKind::Unsupported,
                "the GitLab implementation is designed, not built",
                "GitLab lands after launch (design 17, phase F1)",
                "set `forge: {kind: none}` to use the plain-git floor meanwhile",
            ));
        }
        other => {
            return Err(ForgeError::new(
                ErrorKind::Unsupported,
                format!("forge kind {other:?} is not known"),
                "known kinds: github, forgejo, gitea, gitlab, none",
                "fix FOREMAIN_FORGE or forge.kind in .foremain.yaml",
            ));
        }
    };
    Ok(Detected { forge, by })
}

/// Whether a remote URL is a local path or `file://` URL.
pub fn is_local(url: &str) -> bool {
    let u = url.trim();
    if u.starts_with("file://") {
        return true;
    }
    if u.contains("://") {
        return false;
    }
    // scp-like `host:path` has a colon before any slash.
    match u.find(':') {
        Some(c) => u[..c].contains('/') || c == 1 && u.len() > 2 && u.as_bytes()[2] == b'\\',
        None => true,
    }
}

/// The host of a hosted remote URL (`https://host/...`, `ssh://user@host:port/...`,
/// `user@host:path`), lowercased.
pub fn host_of(url: &str) -> Option<String> {
    let u = url.trim();
    let rest = if let Some((_, r)) = u.split_once("://") {
        r.split('/').next()?
    } else {
        u.split(':').next()?
    };
    let host = rest.rsplit('@').next()?;
    let host = host.split(':').next()?;
    (!host.is_empty() && !host.contains('/')).then(|| host.to_ascii_lowercase())
}

/// The web address of a Forgejo or Gitea remote: `https://host[:port]` for
/// an `http(s)` remote (keeping the scheme and port), `https://host` for SSH.
pub fn web_base(url: &str) -> Option<String> {
    let u = url.trim();
    for scheme in ["https://", "http://"] {
        if let Some(r) = u.strip_prefix(scheme) {
            let authority = r.split('/').next()?;
            let authority = authority.rsplit('@').next()?;
            return Some(format!("{scheme}{authority}"));
        }
    }
    host_of(u).map(|h| format!("https://{h}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_and_hosted_remotes() {
        for local in [
            "/srv/x.git",
            "./x",
            "../x.git",
            "file:///srv/x.git",
            "x",
            "C:\\x",
        ] {
            assert!(is_local(local), "{local}");
        }
        for hosted in [
            "https://github.com/o/r.git",
            "git@example.com:o/r.git",
            "ssh://git@example.com:2222/o/r.git",
            "example.com:o/r",
        ] {
            assert!(!is_local(hosted), "{hosted}");
        }
    }

    #[test]
    fn hosts_and_web_bases() {
        assert_eq!(
            host_of("https://GitHub.com/o/r").as_deref(),
            Some("github.com")
        );
        assert_eq!(
            host_of("git@codeberg.org:o/r.git").as_deref(), // no-personal: allow (a public forge host)
            Some("codeberg.org") // no-personal: allow (a public forge host)
        );
        assert_eq!(
            host_of("ssh://git@example.com:2222/o/r").as_deref(),
            Some("example.com")
        );
        assert_eq!(
            web_base("http://user@127.0.0.1:3000/o/r.git").as_deref(),
            Some("http://127.0.0.1:3000")
        );
        assert_eq!(
            web_base("git@example.com:o/r.git").as_deref(),
            Some("https://example.com")
        );
    }

    fn ctx(url: &str, kind: Option<&str>) -> Context {
        Context {
            dir: PathBuf::from("."),
            remote: "origin".into(),
            remote_url: url.into(),
            trunk: "main".into(),
            setting: foremain_core::marker::ForgeSetting {
                kind: kind.map(str::to_owned),
                ..Default::default()
            },
        }
    }

    #[test]
    fn detection_order() {
        let none = |_: &str| None;
        let d = detect(&ctx("https://github.com/o/r", None), &none).unwrap();
        assert_eq!(
            (d.forge.kind(), d.by),
            (Kind::GitHub, DetectedBy::RemoteHost)
        );
        assert_eq!(d.forge.target(), "o/r");
        let d = detect(&ctx("https://codeberg.org/o/r", None), &none).unwrap(); // no-personal: allow (a public forge host)
        assert_eq!(d.forge.kind(), Kind::Forgejo);
        let d = detect(&ctx("/srv/r.git", None), &none).unwrap();
        assert_eq!((d.forge.kind(), d.by), (Kind::Git, DetectedBy::LocalRemote));
        let d = detect(&ctx("/srv/r.git", Some("gitea")), &none).unwrap_err();
        assert_eq!(
            d.kind,
            ErrorKind::NotFound,
            "a local path has no web address"
        );
        let env = |k: &str| (k == "FOREMAIN_FORGE").then(|| "github".to_owned());
        let d = detect(&ctx("/srv/o/r.git", Some("none")), &env).unwrap();
        assert_eq!(
            (d.forge.kind(), d.by),
            (Kind::GitHub, DetectedBy::Environment)
        );
        let e = detect(&ctx("git@example.com:o/r.git", None), &none).unwrap_err();
        assert!(e.fix.contains("forge: {kind: forgejo"), "{e}");
        let e = detect(&ctx("https://github.com/o/r", Some("gitlab")), &none).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Unsupported);
    }

    #[test]
    fn enterprise_host_goes_to_gh() {
        let mut c = ctx("git@ghe.example.com:o/r.git", Some("github"));
        c.setting.url = Some("https://ghe.example.com".into());
        let d = detect(&c, &|_| None).unwrap();
        assert_eq!(d.forge.target(), "ghe.example.com/o/r");
    }

    #[test]
    fn required_checks_never_pass_on_missing_pending_or_untrusted() {
        let c = |n: &str, s, src| Check {
            name: n.into(),
            state: s,
            required: false,
            source: src,
        };
        let req = vec!["ci".to_owned(), "lint".to_owned()];
        let all = mark_required(vec![c("ci", CheckState::Success, Source::Forge)], &req);
        assert_eq!(all.len(), 2);
        assert_eq!(all[1].state, CheckState::Missing);
        assert!(!required_checks_pass(&all));
        let ok = mark_required(
            vec![
                c("ci", CheckState::Success, Source::Forge),
                c("lint", CheckState::Success, Source::SignedNote),
                c("extra", CheckState::Failure, Source::Forge),
            ],
            &req,
        );
        assert!(
            required_checks_pass(&ok),
            "an optional failure does not block"
        );
        let bad = mark_required(
            vec![
                c("ci", CheckState::Success, Source::Forge),
                c("lint", CheckState::Success, Source::UnverifiedNote),
            ],
            &req,
        );
        assert!(!required_checks_pass(&bad));
        let pend = mark_required(vec![c("ci", CheckState::Pending, Source::Forge)], &req[..1]);
        assert!(!required_checks_pass(&pend));
    }

    #[test]
    fn words_parse() {
        assert_eq!(
            ReviewState::parse("REQUEST_CHANGES"),
            Some(ReviewState::ChangesRequested)
        );
        assert_eq!(
            ReviewState::parse("CHANGES_REQUESTED"),
            Some(ReviewState::ChangesRequested)
        );
        assert_eq!(ReviewState::parse("APPROVED"), Some(ReviewState::Approved));
        assert_eq!(CheckState::parse("in_progress"), Some(CheckState::Pending));
        assert_eq!(CheckState::parse("cancelled"), Some(CheckState::Error));
        assert_eq!(CheckState::parse("whatever"), None);
    }

    #[test]
    fn a_held_on_line_is_a_hold_and_prose_is_not() {
        let body = "## What\n\n**Held on:** ADR 1278 accepted\n- Held on: environment approval for release\n> held on : a person\nHeld on the registry, where intents carry no ports.\nHeld on:\n";
        let holds = body_holds(body, Some("2026-12-09T12:00:00Z"));
        let what: Vec<&str> = holds.iter().map(|h| h.what.as_str()).collect();
        assert_eq!(
            what,
            [
                "ADR 1278 accepted",
                "environment approval for release",
                "a person"
            ]
        );
        assert!(holds.iter().all(
            |h| h.kind == HoldKind::Body && h.since.as_deref() == Some("2026-12-09T12:00:00Z")
        ));
    }

    #[test]
    fn a_hold_is_an_ask_from_24_hours() {
        let now = unix("2026-12-10T12:00:00Z");
        let hold = |since: Option<&str>| Hold {
            kind: HoldKind::Body,
            what: "x".into(),
            since: since.map(str::to_owned),
        };
        assert_eq!(hold(Some("2026-12-10T06:00:00Z")).age_hours(now), Some(6));
        assert!(!hold(Some("2026-12-09T12:00:01Z")).is_ask(now));
        assert!(hold(Some("2026-12-09T12:00:00Z")).is_ask(now));
        assert_eq!(hold(None).age_hours(now), None);
        assert!(!hold(None).is_ask(now));
    }

    fn unix(t: &str) -> i64 {
        foremain_core::time::Timestamp::parse(t).unwrap().unix
    }

    #[test]
    fn holds_are_left_out_of_json_when_there_are_none() {
        let pr = Pr {
            number: 1,
            title: "t".into(),
            state: PrState::Open,
            head: "h".into(),
            head_sha: None,
            base: "main".into(),
            url: None,
            author: None,
            mergeable: None,
            merge_commit: None,
            created_at: None,
            holds: Vec::new(),
        };
        let v = serde_json::to_value(&pr).unwrap();
        assert!(v.get("holds").is_none() && v.get("created_at").is_none());
    }
}
