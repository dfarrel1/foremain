//! `verify.check` (design 15.1): an agent does not end a turn on a red
//! check. The CLI runs the repo's `check:` and hashes the tree; these
//! functions decide whether to run it, and what the agent and the person
//! are told.

use serde::{Deserialize, Serialize};

/// Consecutive failures in one turn chain after which the turn may end
/// anyway, so a broken check cannot trap a session.
pub const MAX_FAILS: u32 = 3;

/// Lines of the check's output the agent is sent back with.
pub const TAIL_LINES: usize = 60;

/// One session's check state, kept between hook runs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    /// Tree hash when the session started: an unchanged tree needs no run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<String>,
    /// Tree hash after the last passing run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_pass: Option<String>,
    /// Consecutive failures in the current turn chain.
    #[serde(default)]
    pub fails: u32,
}

/// Whether the check runs for a tree with hash `tree`: only when the
/// session changed something since the last passing run (or, before any
/// run, since the session started).
pub fn should_run(state: &State, tree: &str) -> bool {
    match (&state.last_pass, &state.start) {
        (Some(p), _) => p != tree,
        (None, Some(s)) => s != tree,
        (None, None) => true,
    }
}

/// How one run of the check ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Run {
    /// Exit 0.
    Pass,
    /// Non-zero exit (`None` when killed by a signal), with its output.
    Fail { code: Option<i32>, output: String },
    /// Killed at `check_timeout`, with the output so far.
    TimedOut { limit: String, output: String },
    /// The check could not be started.
    NotStarted { why: String },
}

/// What the turn end does after a run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// The check passed; the turn ends.
    Pass,
    /// The agent is sent back with this text.
    SendBack(String),
    /// The check is still red after [`MAX_FAILS`] tries; the turn ends and
    /// the person is told.
    Release(String),
}

/// Record a run in `state` and decide. `tree` is the hash after the run;
/// `continuing` is true when the harness is already continuing because a
/// turn end sent the agent back, which keeps the chain's failure count.
pub fn after_run(
    state: &mut State,
    tree: &str,
    run: &Run,
    continuing: bool,
    check: &str,
) -> Verdict {
    let failed = match run {
        Run::Pass => {
            state.last_pass = Some(tree.to_owned());
            state.fails = 0;
            return Verdict::Pass;
        }
        Run::Fail { code, output } => {
            let how = code.map_or_else(|| "killed by a signal".to_owned(), |c| format!("exit {c}"));
            (how, output.as_str())
        }
        Run::TimedOut { limit, output } => (
            format!("timed out after {limit} (check_timeout)"),
            output.as_str(),
        ),
        Run::NotStarted { why } => (format!("could not start: {why}"), ""),
    };
    state.fails = if continuing { state.fails + 1 } else { 1 };
    let (how, output) = failed;
    if state.fails >= MAX_FAILS {
        let n = state.fails;
        state.fails = 0;
        return Verdict::Release(format!(
            "foremain verify.check: `{check}` is still red ({how}) after {n} tries in this turn; the turn ends anyway, so a broken check cannot hold the session.\nwhy: .foremain.yaml sets check:, and a turn should not end on a red check (design 15.1).\nfix: run `{check}` and make it pass; if the check itself is broken, fix check: in .foremain.yaml, or set FOREMAIN_STOP_CHECK=off for this session."
        ));
    }
    let tail = tail(output, TAIL_LINES);
    let shown = if tail.is_empty() {
        "(no output)".to_owned()
    } else {
        format!("Last {TAIL_LINES} lines of its output:\n{tail}")
    };
    Verdict::SendBack(format!(
        "foremain verify.check: the repo's check failed: `{check}` ({how}); try {} of {MAX_FAILS} in this turn.\nwhy: .foremain.yaml sets check:, and a turn does not end on a red check (design 15.1).\nfix: make `{check}` pass, then end the turn.\n{shown}",
        state.fails
    ))
}

/// The last `n` lines of `text`.
pub fn tail(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.trim_end().lines().collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

/// True when `FOREMAIN_STOP_CHECK` turns the check off.
pub fn off(knob: Option<&str>) -> bool {
    knob.is_some_and(|v| {
        matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "off" | "0" | "false" | "no"
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fail() -> Run {
        Run::Fail {
            code: Some(1),
            output: (1..=100)
                .map(|i| format!("line {i}"))
                .collect::<Vec<_>>()
                .join("\n"),
        }
    }

    #[test]
    fn runs_only_after_a_change() {
        let mut s = State::default();
        assert!(should_run(&s, "a"), "nothing known: run");
        s.start = Some("a".into());
        assert!(!should_run(&s, "a"), "unchanged since start");
        assert!(should_run(&s, "b"));
        s.last_pass = Some("b".into());
        assert!(!should_run(&s, "b"), "unchanged since the last pass");
        assert!(should_run(&s, "a"), "the last pass wins over the start");
    }

    #[test]
    fn three_failures_in_one_chain_release() {
        let mut s = State::default();
        let Verdict::SendBack(t) = after_run(&mut s, "x", &fail(), false, "make check") else {
            panic!()
        };
        assert!(t.contains("try 1 of 3"), "{t}");
        assert!(t.contains("line 41\n") && t.ends_with("line 100"), "{t}");
        assert!(!t.contains("line 40\n"), "only the last 60 lines: {t}");
        assert!(t.contains("why:") && t.contains("fix:"), "{t}");
        assert!(matches!(
            after_run(&mut s, "x", &fail(), true, "make check"),
            Verdict::SendBack(t) if t.contains("try 2 of 3")
        ));
        let Verdict::Release(r) = after_run(&mut s, "x", &fail(), true, "make check") else {
            panic!()
        };
        assert!(
            r.contains("after 3 tries") && r.contains("FOREMAIN_STOP_CHECK=off"),
            "{r}"
        );
        assert_eq!(s.fails, 0, "the next turn starts a new chain");
    }

    #[test]
    fn a_new_turn_starts_a_new_chain() {
        let mut s = State::default();
        after_run(&mut s, "x", &fail(), false, "c");
        after_run(&mut s, "x", &fail(), true, "c");
        assert!(matches!(
            after_run(&mut s, "x", &fail(), false, "c"),
            Verdict::SendBack(t) if t.contains("try 1 of 3")
        ));
    }

    #[test]
    fn a_pass_records_the_tree_and_resets() {
        let mut s = State {
            fails: 2,
            ..State::default()
        };
        assert_eq!(after_run(&mut s, "t", &Run::Pass, true, "c"), Verdict::Pass);
        assert_eq!(s.last_pass.as_deref(), Some("t"));
        assert_eq!(s.fails, 0);
    }

    #[test]
    fn timeout_and_start_failure_are_red() {
        let mut s = State::default();
        let to = Run::TimedOut {
            limit: "1s".into(),
            output: String::new(),
        };
        assert!(matches!(
            after_run(&mut s, "t", &to, false, "c"),
            Verdict::SendBack(t) if t.contains("timed out after 1s") && t.contains("(no output)")
        ));
        let ns = Run::NotStarted {
            why: "no sh".into(),
        };
        assert!(matches!(
            after_run(&mut s, "t", &ns, true, "c"),
            Verdict::SendBack(t) if t.contains("could not start: no sh")
        ));
    }

    #[test]
    fn knob() {
        assert!(off(Some("off")) && off(Some("0")) && off(Some(" OFF ")));
        assert!(!off(None) && !off(Some("on")));
    }
}
