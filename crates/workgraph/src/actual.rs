//! The actual layer's pull-request facts (docs/drift.md): what a node's pull
//! request shows, read from artifacts only, and the differences they give
//! against what reviewers claimed.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// A review verdict's word.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Word {
    /// Fit to merge at the sha named.
    Pass,
    /// Not fit to merge at the sha named.
    Block,
    /// Reviewed, waiting on something; not a claim.
    Pending,
}

/// One review verdict: a GitHub review on a commit, or a comment whose
/// first line is `<reviewer>: PASS|BLOCK|PENDING at <40-hex sha>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Verdict {
    /// The reviewer: the name before the colon, or the review's author.
    pub by: String,
    /// The word.
    pub word: Word,
    /// The full sha it names.
    pub sha: String,
    /// When (Unix seconds).
    pub at: i64,
}

/// A comment's verdict, from its first line.
pub fn parse_verdict(body: &str) -> Option<(String, Word, String)> {
    let first = body.lines().next()?.trim();
    let (by, rest) = first.split_once(": ")?;
    let by = by.trim();
    if by.is_empty() || by.contains(char::is_whitespace) {
        return None;
    }
    let mut it = rest.split_whitespace();
    let word = match it.next()? {
        "PASS" => Word::Pass,
        "BLOCK" => Word::Block,
        "PENDING" => Word::Pending,
        _ => return None,
    };
    if it.next()? != "at" {
        return None;
    }
    let sha: String = it
        .next()?
        .trim_end_matches(|c: char| !c.is_ascii_hexdigit())
        .to_owned();
    (sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| (by.to_owned(), word, sha.to_ascii_lowercase()))
}

/// A node's pull request as the artifacts show it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PrFacts {
    /// `owner/repo#n`.
    pub pr: String,
    /// `OPEN`, `MERGED` or `CLOSED`.
    pub state: String,
    /// When it was opened (Unix seconds).
    pub opened_at: i64,
    /// The head sha: the merged head once merged.
    pub head: String,
    /// The base branch.
    pub base: String,
    /// Required checks on the base branch; `None` when neither source could
    /// be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<Vec<String>>,
    /// Why the required checks are unknown.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub required_error: String,
    /// Required checks at the head that failed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed: Vec<String>,
    /// Required checks at the head not yet passed or failed, or missing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending: Vec<String>,
    /// Review verdicts, any head, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub verdicts: Vec<Verdict>,
    /// CI at the last pushed heads that have a result, oldest first; read
    /// for open pull requests only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub heads: Vec<HeadRun>,
    /// Why the pushed heads could not be read.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub heads_error: String,
    /// Pin files the pull request changes, and the ref each moves to.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pins: Vec<PinMove>,
    /// Why the checks at the head could not be read from the pull request;
    /// `failed` then comes from the workflow runs at the head, and
    /// `pending` is empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub checks_error: String,
    /// Its entry in the base branch's merge queue; read for open pull
    /// requests.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue: Option<QueueEntry>,
    /// Against its base branch: `clean`, `conflicting`, or `behind` a base
    /// that requires it up to date; empty when not known or not open.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub base_state: String,
    /// Why the merge queue could not be read.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub queue_error: String,
    /// An open draft: it does not ask for review yet.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub draft: bool,
    /// Why the pull request itself could not be read: every other field
    /// is then unknown, no finding is made from it and no claim on it is
    /// checked.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub error: String,
}

/// A pull request's place in its base branch's merge queue.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct QueueEntry {
    /// Its position, 1 first.
    pub position: i64,
    /// GitHub's state of the entry: `QUEUED`, `AWAITING_CHECKS`,
    /// `MERGEABLE`, `UNMERGEABLE` or `LOCKED`.
    pub state: String,
    /// When it was queued (Unix seconds).
    pub at: i64,
}

/// An order to a node's owner, as `foremain dag order` recorded it in
/// `claims.jsonl`. It is a claim: what was asked, never evidence.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Order {
    /// The node.
    pub node: String,
    /// Always `order`.
    pub claim: String,
    /// Who it went to (`session:w1`, `lane:fixers`, `person:ana`).
    pub to: String,
    /// When it was delivered (Unix seconds).
    pub at: i64,
    /// Who gave it.
    pub by: String,
    /// The text delivered.
    pub text: String,
    /// What delivery reported: the wake path's result, or `failed: <why>`.
    pub delivery: String,
    /// For an order the pass gave as a class's remedy: the classes and the
    /// red head it answers, `red_twice+refresh_unprobed@<sha>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remedy: Option<String>,
}

impl Order {
    /// Whether delivery reported success.
    pub fn delivered(&self) -> bool {
        !self.delivery.starts_with("failed")
    }
}

/// A person taking a node over, as `foremain dag take` recorded it in
/// `claims.jsonl`: they become its owner and the automatic remedies stop
/// for it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Take {
    /// The node.
    pub node: String,
    /// Always `take`.
    pub claim: String,
    /// Who took it (`person:<handle>`).
    pub by: String,
    /// When (Unix seconds).
    pub at: i64,
}

/// A root-cause item closed with its fix, as `foremain dag rootcause close`
/// recorded it in `claims.jsonl`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Fix {
    /// Always `fix`.
    pub claim: String,
    /// The class it fixes, as its status word.
    pub class: String,
    /// The fix: a pull request, commit or document.
    pub fix: String,
    /// Who closed it.
    pub by: String,
    /// When (Unix seconds).
    pub at: i64,
}

/// The stages a claim may name, in order; `done` is outside the order.
pub const STAGES: &[&str] = &[
    "waiting", "ready", "working", "review", "green", "queued", "merged", "released", "deployed",
    "done",
];

/// A stage claim, as `foremain dag claim` recorded it in `claims.jsonl`:
/// what someone said a node reached, checked against the artifacts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct StageClaim {
    /// The node.
    pub node: String,
    /// Always `stage`.
    pub claim: String,
    /// The stage claimed, one of [`STAGES`].
    pub stage: String,
    /// When it was made (Unix seconds).
    pub at: i64,
    /// Who made it.
    pub by: String,
    /// Where it was read: `foremain dag claim`, or `bus <message id>`.
    pub read: String,
    /// For a `green` claim from `READY FOR REVIEW`: the head it names.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub head: String,
}

impl StageClaim {
    /// Whether the artifacts bear the claim out: `Some(false)` for a `done`
    /// claim on a node whose done-predicate was read as not holding, a
    /// `green` claim whose head is not the pull request's or whose required
    /// checks at the head have not all passed, a `queued` claim on a pull
    /// request read as neither in the merge queue nor merged, or a `merged`
    /// claim on a pull request read as not merged. `None` (unknown) for a
    /// stage the pass does not check, and whenever the read it needs failed:
    /// the done-predicate (`done` is `None`), the pull request, its required
    /// checks, its checks at the head, or its merge queue. A failed read is
    /// never a fact (docs/drift.md).
    pub fn verified(&self, done: Option<bool>, pr: Option<&PrFacts>) -> Option<bool> {
        let pr = pr.filter(|p| p.error.is_empty());
        match self.stage.as_str() {
            "done" => done,
            "green" => pr.and_then(|p| self.green(p)),
            "queued" => pr.and_then(|p| {
                if p.state == "MERGED" || p.queue.is_some() {
                    Some(true)
                } else if p.queue_error.is_empty() {
                    Some(false)
                } else {
                    None
                }
            }),
            "merged" => pr.map(|p| p.state == "MERGED"),
            _ => None,
        }
    }

    fn green(&self, p: &PrFacts) -> Option<bool> {
        if p.state == "MERGED" {
            return Some(true);
        }
        if !self.head.is_empty() && !same_head(&p.head, &self.head) {
            return Some(false);
        }
        p.required.as_ref()?;
        if !p.failed.is_empty() {
            return Some(false);
        }
        if !p.checks_error.is_empty() {
            return None;
        }
        Some(p.pending.is_empty())
    }
}

/// Whether `named`, a sha as a person wrote it (7 to 40 hex digits), names
/// `head`, a full sha: the same sha, or a prefix of 7 or more, case ignored.
pub fn same_head(head: &str, named: &str) -> bool {
    let (head, named) = (head.to_ascii_lowercase(), named.to_ascii_lowercase());
    !named.is_empty() && (head == named || (named.len() >= 7 && head.starts_with(&named)))
}

/// CI at one pushed head: what the workflow runs for that sha show.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct HeadRun {
    /// The head sha.
    pub sha: String,
    /// When its first run started (Unix seconds).
    pub at: i64,
    /// Jobs that failed at this head, required or not.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed: Vec<String>,
}

/// A pin file the pull request changes (a file whose name ends `.ref`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PinMove {
    /// The file.
    pub path: String,
    /// The ref it moves to, as the diff writes it; empty when the diff
    /// does not show one.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub to: String,
}

/// How a pull request's facts differ from what its reviewers claimed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Finding {
    /// A `PASS` names a sha that is not the head, or a required check at
    /// the head failed: the claim is false.
    ReadyButRed(String),
    /// Merged while a `BLOCK` named the merged head, or, on a pull request
    /// that has verdicts, with no `PASS` naming it.
    MergedOverBlock(String),
    /// Open, and the last two pushed heads with a result each failed a
    /// check: the owner pushed again without running the gates.
    RedTwice(String),
    /// Open, the pull request moves a pin, and a check failed at the latest
    /// head with a result: the target was not probed before the commit.
    RefreshUnprobed(String),
}

impl Finding {
    /// What the artifacts show.
    pub fn text(&self) -> &str {
        match self {
            Finding::ReadyButRed(t)
            | Finding::MergedOverBlock(t)
            | Finding::RedTwice(t)
            | Finding::RefreshUnprobed(t) => t,
        }
    }

    /// The remedy the class carries (docs/drift.md, classes with no
    /// duration).
    pub fn remedy(&self) -> &'static str {
        match self {
            Finding::ReadyButRed(_) => "card to the claimant and the reviewer",
            Finding::MergedOverBlock(_) => "card; files its root-cause item",
            Finding::RedTwice(_) => {
                "order to the owner: no push until every required check has run \
                 locally, together, against the target"
            }
            Finding::RefreshUnprobed(_) => {
                "order to the owner: assemble, render and the security checks at \
                 the target ref before the next commit"
            }
        }
    }
}

impl PrFacts {
    /// Each reviewer's current claim: their latest `PASS` or `BLOCK`, in
    /// reviewer order.
    fn current_claims(&self) -> Vec<&Verdict> {
        let mut by: std::collections::BTreeMap<&str, &Verdict> = std::collections::BTreeMap::new();
        for v in self.verdicts.iter().filter(|v| v.word != Word::Pending) {
            by.insert(v.by.as_str(), v);
        }
        by.into_values().collect()
    }

    /// The jobs that failed at a pushed head, each required one marked.
    fn red_at(&self, h: &HeadRun) -> Vec<String> {
        h.failed
            .iter()
            .map(|f| match &self.required {
                Some(req) if req.contains(f) => format!("{f}, required"),
                _ => f.clone(),
            })
            .collect()
    }

    /// The differences between the claims and the facts.
    pub fn findings(&self) -> Vec<Finding> {
        let mut out = Vec::new();
        if !self.error.is_empty() {
            return out;
        }
        let head = self.head.to_ascii_lowercase();
        match self.state.as_str() {
            "OPEN" => {
                let red: Vec<(&HeadRun, Vec<String>)> =
                    self.heads.iter().map(|h| (h, self.red_at(h))).collect();
                if let [.., (a, ra), (b, rb)] = &red[..]
                    && !ra.is_empty()
                    && !rb.is_empty()
                {
                    out.push(Finding::RedTwice(format!(
                        "red at {} ({}) and then at {} ({})",
                        short(&a.sha),
                        ra.join("; "),
                        short(&b.sha),
                        rb.join("; ")
                    )));
                }
                if let Some((b, rb)) = red.last().filter(|(_, r)| !r.is_empty())
                    && !self.pins.is_empty()
                {
                    let moves: Vec<String> = self
                        .pins
                        .iter()
                        .map(|p| {
                            if p.to.is_empty() {
                                p.path.clone()
                            } else {
                                format!("{} to {}", p.path, short(&p.to))
                            }
                        })
                        .collect();
                    out.push(Finding::RefreshUnprobed(format!(
                        "moves {}; red at {} ({})",
                        moves.join(", "),
                        short(&b.sha),
                        rb.join("; ")
                    )));
                }
                for v in self
                    .current_claims()
                    .into_iter()
                    .filter(|v| v.word == Word::Pass)
                {
                    if !same_head(&head, &v.sha) {
                        out.push(Finding::ReadyButRed(format!(
                            "{} PASS at {} but the head is {}",
                            v.by,
                            short(&v.sha),
                            short(&head)
                        )));
                    } else if !self.failed.is_empty() {
                        out.push(Finding::ReadyButRed(format!(
                            "{} PASS at {} with required checks failed: {}",
                            v.by,
                            short(&v.sha),
                            self.failed.join(", ")
                        )));
                    }
                }
            }
            "MERGED" if !self.verdicts.is_empty() => {
                let at_head: Vec<&Verdict> = self
                    .verdicts
                    .iter()
                    .filter(|v| v.sha == head && v.word != Word::Pending)
                    .collect();
                if let Some(b) = at_head.iter().rev().find(|v| v.word == Word::Block)
                    && !at_head.iter().any(|v| v.word == Word::Pass && v.at > b.at)
                {
                    out.push(Finding::MergedOverBlock(format!(
                        "merged with {} BLOCK at {} and no PASS after it",
                        b.by,
                        short(&head)
                    )));
                } else if !at_head.iter().any(|v| v.word == Word::Pass) {
                    out.push(Finding::MergedOverBlock(format!(
                        "merged at {} with no PASS naming it",
                        short(&head)
                    )));
                }
            }
            _ => {}
        }
        out
    }
}

fn short(sha: &str) -> &str {
    sha.get(..10).unwrap_or(sha)
}

/// The required checks that failed and that have not passed, given every
/// check's result at the head (`name`, `SUCCESS`|`FAILURE`|... or empty
/// while running).
pub fn required_at_head(
    required: &[String],
    results: &[(String, String)],
) -> (Vec<String>, Vec<String>) {
    let mut failed = Vec::new();
    let mut pending = Vec::new();
    for r in required {
        let got: Vec<&str> = results
            .iter()
            .filter(|(n, _)| n == r)
            .map(|(_, v)| v.as_str())
            .collect();
        let ok = |v: &str| {
            matches!(
                v.to_ascii_uppercase().as_str(),
                "SUCCESS" | "SKIPPED" | "NEUTRAL"
            )
        };
        if got.iter().any(|v| {
            matches!(
                v.to_ascii_uppercase().as_str(),
                "FAILURE"
                    | "TIMED_OUT"
                    | "CANCELLED"
                    | "ACTION_REQUIRED"
                    | "ERROR"
                    | "STARTUP_FAILURE"
            )
        }) {
            failed.push(r.clone());
        } else if got.is_empty() || !got.iter().all(|v| ok(v)) {
            pending.push(r.clone());
        }
    }
    (failed, pending)
}

#[cfg(test)]
mod tests {
    use super::*;

    const H1: &str = "7594ff2cedbab75f8b223a8945f0b89898f61cfc";
    const H2: &str = "88209b2ea5a1aa039a4025e765faceb7c429006b";

    fn v(word: Word, sha: &str, at: i64) -> Verdict {
        Verdict {
            by: "fm-rev".into(),
            word,
            sha: sha.into(),
            at,
        }
    }

    fn hr(sha: &str, failed: &[&str]) -> HeadRun {
        HeadRun {
            sha: sha.into(),
            at: 0,
            failed: failed.iter().map(|f| (*f).to_owned()).collect(),
        }
    }

    #[test]
    fn two_red_heads_in_a_row_differ_and_a_green_head_between_clears_it() {
        let mut p = facts("OPEN", H2, vec![]);
        p.required = Some(vec!["render-diff".into()]);
        p.heads = vec![
            hr(H1, &["render-diff", "embargo"]),
            hr(H2, &["render-diff"]),
        ];
        let f = p.findings();
        assert!(matches!(f[..], [Finding::RedTwice(_)]), "{f:?}");
        assert_eq!(
            f[0].text(),
            "red at 7594ff2ced (render-diff, required; embargo) and then at 88209b2ea5 (render-diff, required)"
        );
        p.heads = vec![
            hr(H1, &["render-diff"]),
            hr(H2, &[]),
            hr(H1, &["render-diff"]),
        ];
        assert_eq!(p.findings(), vec![]);
        // A failed check that is not required still makes the head red.
        p.heads = vec![hr(H1, &["embargo"]), hr(H2, &["docs"])];
        assert!(matches!(p.findings()[..], [Finding::RedTwice(_)]));
        // Merged: history, not a current difference.
        p.state = "MERGED".into();
        assert!(
            !p.findings()
                .iter()
                .any(|f| matches!(f, Finding::RedTwice(_)))
        );
    }

    #[test]
    fn a_pin_move_red_at_the_latest_head_is_an_unprobed_refresh() {
        let mut p = facts("OPEN", H2, vec![]);
        p.required = Some(vec!["render-diff".into()]);
        p.pins = vec![PinMove {
            path: "goatcore.ref".into(),
            to: H1.into(),
        }];
        p.heads = vec![hr(H2, &["render-diff"])];
        let f = p.findings();
        assert!(matches!(f[..], [Finding::RefreshUnprobed(_)]), "{f:?}");
        assert_eq!(
            f[0].text(),
            "moves goatcore.ref to 7594ff2ced; red at 88209b2ea5 (render-diff, required)"
        );
        p.heads = vec![hr(H1, &["render-diff"]), hr(H2, &[])];
        assert_eq!(p.findings(), vec![]);
        p.pins.clear();
        p.heads = vec![hr(H2, &["render-diff"])];
        assert_eq!(p.findings(), vec![]);
    }

    fn facts(state: &str, head: &str, verdicts: Vec<Verdict>) -> PrFacts {
        PrFacts {
            pr: "acme/app#1".into(),
            state: state.into(),
            head: head.into(),
            verdicts,
            ..PrFacts::default()
        }
    }

    #[test]
    fn the_verdict_form_in_use_parses_and_short_shas_do_not() {
        assert_eq!(
            parse_verdict(&format!("fm-rev: PASS at {H1}. The review is above.\nmore")),
            Some(("fm-rev".into(), Word::Pass, H1.into()))
        );
        assert_eq!(
            parse_verdict(&format!("fm-rev: BLOCK at {H1}.")).map(|x| x.1),
            Some(Word::Block)
        );
        assert_eq!(
            parse_verdict(&format!("fm-rev: PENDING at {H1}")).map(|x| x.1),
            Some(Word::Pending)
        );
        assert_eq!(parse_verdict("fm-rev: PASS at 7594ff2"), None);
        assert_eq!(parse_verdict(&format!("PASS at {H1}")), None);
        assert_eq!(parse_verdict(&format!("looks good: PASS at {H1}")), None);
        assert_eq!(parse_verdict(&format!("\nfm-rev: PASS at {H1}")), None);
    }

    #[test]
    fn a_pass_on_an_old_head_or_on_red_checks_is_ready_but_red() {
        assert_eq!(
            facts("OPEN", H1, vec![v(Word::Pass, H1, 1)]).findings(),
            vec![]
        );
        assert!(matches!(
            facts("OPEN", H2, vec![v(Word::Pass, H1, 1)]).findings()[..],
            [Finding::ReadyButRed(_)]
        ));
        let mut red = facts("OPEN", H1, vec![v(Word::Pass, H1, 1)]);
        red.failed = vec!["test (linux)".into()];
        assert!(matches!(red.findings()[..], [Finding::ReadyButRed(_)]));
        // A BLOCK after the PASS withdraws the claim.
        assert_eq!(
            facts(
                "OPEN",
                H2,
                vec![v(Word::Pass, H1, 1), v(Word::Block, H2, 2)]
            )
            .findings(),
            vec![]
        );
    }

    #[test]
    fn a_merge_needs_a_pass_at_the_merged_head_when_the_pr_has_verdicts() {
        assert_eq!(
            facts(
                "MERGED",
                H1,
                vec![v(Word::Pending, H1, 1), v(Word::Pass, H1, 2)]
            )
            .findings(),
            vec![]
        );
        assert!(matches!(
            facts("MERGED", H2, vec![v(Word::Pass, H1, 1)]).findings()[..],
            [Finding::MergedOverBlock(_)]
        ));
        assert!(matches!(
            facts(
                "MERGED",
                H1,
                vec![v(Word::Pass, H1, 1), v(Word::Block, H1, 2)]
            )
            .findings()[..],
            [Finding::MergedOverBlock(_)]
        ));
        assert_eq!(
            facts(
                "MERGED",
                H1,
                vec![v(Word::Block, H1, 1), v(Word::Pass, H1, 2)]
            )
            .findings(),
            vec![]
        );
        // No verdicts at all: the repository does not use them.
        assert_eq!(facts("MERGED", H1, vec![]).findings(), vec![]);
    }

    #[test]
    fn required_checks_split_into_failed_and_pending() {
        let req = vec![
            "fmt".to_owned(),
            "test (linux)".to_owned(),
            "deny".to_owned(),
        ];
        let res = vec![
            ("fmt".to_owned(), "SUCCESS".to_owned()),
            ("test (linux)".to_owned(), "FAILURE".to_owned()),
            ("wasm".to_owned(), "FAILURE".to_owned()),
        ];
        assert_eq!(
            required_at_head(&req, &res),
            (vec!["test (linux)".to_owned()], vec!["deny".to_owned()])
        );
    }
}
