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
}

impl PrFacts {
    /// The latest `PASS` or `BLOCK`, if any: a reviewer's current claim.
    fn latest_claim(&self) -> Option<&Verdict> {
        self.verdicts.iter().rev().find(|v| v.word != Word::Pending)
    }

    /// The differences between the claims and the facts.
    pub fn findings(&self) -> Vec<Finding> {
        let mut out = Vec::new();
        let head = self.head.to_ascii_lowercase();
        match self.state.as_str() {
            "OPEN" => {
                if let Some(v) = self.latest_claim().filter(|v| v.word == Word::Pass) {
                    if v.sha != head {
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
