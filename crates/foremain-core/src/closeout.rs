//! `foremain closeout check`: the close-out verdict model.
//!
//! The verdict is only worth something if the checks ran. A check that could
//! not run (no `gh`, a timeout, a failed fetch) is [`CheckStatus::NotRun`],
//! and that is never a pass.

use schemars::JsonSchema;
use serde::Serialize;

/// Schema version of [`CloseoutReport`].
pub const REPORT_SCHEMA_VERSION: u32 = 1;

/// The result of one check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum CheckStatus {
    /// Ran and found nothing outstanding.
    Pass,
    /// Ran and found something outstanding.
    Outstanding,
    /// Could not run; not a pass.
    NotRun,
    /// Not applicable to this run (for example the track checks without
    /// `--track`).
    Skipped,
}

/// One cleanliness check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
pub struct CloseoutCheck {
    /// Stable identifier (`worktrees`, `uncommitted`, `open-prs`, ...).
    pub id: String,
    /// Heading printed above the lines.
    pub title: String,
    /// Result.
    pub status: CheckStatus,
    /// What was found, one item per line.
    pub lines: Vec<String>,
    /// The command or step that clears it (outstanding or not run only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fix: Option<String>,
}

impl CloseoutCheck {
    /// A check that passed.
    pub fn pass(id: &str, title: &str, lines: Vec<String>) -> Self {
        Self {
            id: id.to_owned(),
            title: title.to_owned(),
            status: CheckStatus::Pass,
            lines,
            fix: None,
        }
    }

    /// A check with something outstanding, and the fix.
    pub fn outstanding(id: &str, title: &str, lines: Vec<String>, fix: impl Into<String>) -> Self {
        Self {
            id: id.to_owned(),
            title: title.to_owned(),
            status: CheckStatus::Outstanding,
            lines,
            fix: Some(fix.into()),
        }
    }

    /// A check that could not run, and how to make it run.
    pub fn not_run(id: &str, title: &str, why: impl Into<String>, fix: impl Into<String>) -> Self {
        Self {
            id: id.to_owned(),
            title: title.to_owned(),
            status: CheckStatus::NotRun,
            lines: vec![why.into()],
            fix: Some(fix.into()),
        }
    }

    /// A check that does not apply to this run.
    pub fn skipped(id: &str, title: &str, why: &str) -> Self {
        Self {
            id: id.to_owned(),
            title: title.to_owned(),
            status: CheckStatus::Skipped,
            lines: vec![why.to_owned()],
            fix: None,
        }
    }
}

/// The `foremain closeout check --json` document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
pub struct CloseoutReport {
    /// Always [`REPORT_SCHEMA_VERSION`].
    pub schema_version: u32,
    /// The `owner/name` judged.
    pub repo: String,
    /// The track judged, when `--track` was given.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub track: Option<String>,
    /// Every check, in order.
    pub checks: Vec<CloseoutCheck>,
    /// True only when every check passed or was skipped.
    pub clean: bool,
}

impl CloseoutReport {
    /// Build the report and its verdict.
    pub fn new(repo: String, track: Option<String>, checks: Vec<CloseoutCheck>) -> Self {
        let clean = checks
            .iter()
            .all(|c| matches!(c.status, CheckStatus::Pass | CheckStatus::Skipped));
        Self {
            schema_version: REPORT_SCHEMA_VERSION,
            repo,
            track,
            checks,
            clean,
        }
    }
}

/// How the open items of a close-out are classified. Printed after the
/// checks: the repo checks cannot see the session's own open items.
pub const OPEN_ITEMS_RULES: &[&str] = &[
    "Every open item carries a scope, a class, an owner, and a resolution a reader can look up.",
    "  Scope: THIS SESSION | OUTSIDE THIS SESSION",
    "  Class: URGENT (needs a person now; listed first) | OPEN (this session's, tracked nowhere)",
    "         ASSIGNED (owner and a tracked home)       | BY DESIGN (a soak or phase gate; say what resolves it)",
    "URGENT and OPEN are only ever THIS SESSION, and either one makes the verdict NOT CLEAN.",
    "An item that cannot be classified is OPEN.",
];

/// Render a report for a terminal.
pub fn render(r: &CloseoutReport) -> String {
    let mut s = format!(
        "==> closeout check {}on {}\n",
        r.track
            .as_ref()
            .map_or_else(String::new, |t| format!("(track: {t}) ")),
        r.repo
    );
    for (i, c) in r.checks.iter().enumerate() {
        s.push_str(&format!("\n{}. {}\n", i + 1, c.title));
        let tag = match c.status {
            CheckStatus::Outstanding => "OUTSTANDING: ",
            CheckStatus::NotRun => "NOT RUN (not a pass): ",
            CheckStatus::Pass | CheckStatus::Skipped => "",
        };
        for (j, l) in c.lines.iter().enumerate() {
            if j == 0 && !tag.is_empty() {
                s.push_str(&format!("  {tag}{l}\n"));
            } else {
                s.push_str(&format!("  {l}\n"));
            }
        }
        if let Some(f) = &c.fix {
            s.push_str(&format!("  fix: {f}\n"));
        }
    }
    s.push_str(&format!("\n{}. open items\n", r.checks.len() + 1));
    for l in OPEN_ITEMS_RULES {
        s.push_str(&format!("  {l}\n"));
    }
    s.push('\n');
    if r.clean {
        s.push_str("==> REPO CLEAN. The verdict is Clean only if no THIS SESSION open item is URGENT or OPEN.\n");
    } else {
        s.push_str("==> REPO NOT CLEAN. Every OUTSTANDING and NOT RUN line above goes in the open-items table under its true scope.\n");
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn not_run_is_never_clean() {
        let r = CloseoutReport::new(
            "o/n".into(),
            None,
            vec![
                CloseoutCheck::pass("a", "A", vec!["fine".into()]),
                CloseoutCheck::not_run("prs", "open PRs", "gh not found", "install gh"),
            ],
        );
        assert!(!r.clean);
        let text = render(&r);
        assert!(text.contains("NOT RUN (not a pass): gh not found"));
        assert!(text.contains("fix: install gh"));
        assert!(text.contains("REPO NOT CLEAN"));
    }

    #[test]
    fn pass_and_skipped_are_clean() {
        let r = CloseoutReport::new(
            "o/n".into(),
            Some("t".into()),
            vec![
                CloseoutCheck::pass("a", "A", vec![]),
                CloseoutCheck::skipped("b", "B", "no --track"),
            ],
        );
        assert!(r.clean);
        let text = render(&r);
        assert!(text.starts_with("==> closeout check (track: t) on o/n"));
        assert!(text.contains("REPO CLEAN"));
    }

    #[test]
    fn outstanding_is_tagged_on_its_first_line() {
        let c = CloseoutCheck::outstanding(
            "u",
            "U",
            vec!["1 uncommitted".into(), "?? x".into()],
            "commit",
        );
        let r = CloseoutReport::new("o/n".into(), None, vec![c]);
        assert!(render(&r).contains("  OUTSTANDING: 1 uncommitted\n  ?? x\n"));
    }
}
