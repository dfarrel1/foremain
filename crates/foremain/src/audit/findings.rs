//! The findings (design 35.5): the measured sources of waste on this
//! person's logs, largest first, each with its number, one line on how it
//! was measured and the change that removes it. Fixed rules and fixed
//! wording; no model is called.

use serde::Serialize;

use super::fmt::{agent_time, count, day, pct, pl, pl_as};
use super::rules::{Bucket, Measured};

/// One measured source of waste.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Finding {
    /// Stable key.
    pub key: &'static str,
    /// What it is, in a few words.
    pub title: &'static str,
    /// `tokens` (share of all weighted tokens) or `agent-time` (share of
    /// active agent time).
    pub measure: &'static str,
    /// Weighted tokens or seconds.
    pub amount: f64,
    /// Share of the whole the measure is taken of, 0 to 1.
    pub share: f64,
    /// Dollars at API rates for the tokens counted (0 for agent time).
    pub usd: f64,
    /// How many calls or runs it counts.
    pub count: u64,
    /// One line: how it was measured, with its numbers.
    pub measured: String,
    /// The change that removes it.
    pub fix: &'static str,
    /// The command or setting that makes the change.
    pub action: &'static str,
}

/// Lines agents added, per session.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Code {
    /// All lines added in the window.
    pub lines: u64,
    /// Sessions that added any.
    pub sessions: u64,
    /// The median session's lines.
    pub median: u64,
    /// The largest sessions: date (YYYY-MM-DD, local) and lines.
    pub largest: Vec<(String, u64)>,
    /// The largest sessions' share of all lines added.
    pub largest_share: f64,
    /// One line: how it was measured.
    pub measured: String,
    /// The change.
    pub fix: &'static str,
}

/// How many sessions `Code::largest` names.
pub const LARGEST: usize = 3;

/// What a detector measured.
#[derive(Debug, Clone, PartialEq)]
pub struct Detected {
    /// Weighted tokens (`tokens`) or seconds (`agent-time`).
    pub amount: f64,
    /// The whole it is a share of.
    pub of: f64,
    /// Dollars at API rates for the tokens counted.
    pub usd: f64,
    /// Calls or runs counted.
    pub count: u64,
    /// One line on how it was measured, with its numbers.
    pub measured: String,
}

/// One class of waste: a detector over the measured window, the change that
/// removes it and the command or setting for that change. A new class is a
/// new entry in [`REGISTRY`]; the receipt, the JSON, the image and the page
/// read the list.
#[derive(Debug, Clone, Copy)]
pub struct Class {
    /// Stable key (also the page's scene name).
    pub key: &'static str,
    /// What it is, in a few words.
    pub title: &'static str,
    /// `tokens` or `agent-time`.
    pub measure: &'static str,
    /// The change that removes it.
    pub fix: &'static str,
    /// The command or setting; empty when the change is a habit.
    pub action: &'static str,
    /// The detector.
    pub detect: fn(&Measured) -> Detected,
}

fn tokens_of(m: &Measured, b: Bucket, measured: String) -> Detected {
    Detected {
        amount: b.weighted,
        of: m.tokens.all.weighted,
        usd: b.usd,
        count: b.calls,
        measured,
    }
}

fn time_of(m: &Measured, key: &str, measured: String) -> Detected {
    let t = m.get(key);
    Detected {
        amount: t.secs as f64,
        of: m.active_secs as f64,
        usd: 0.0,
        count: t.count,
        measured,
    }
}

fn long_sessions(m: &Measured) -> Detected {
    let t = &m.tokens;
    tokens_of(
        m,
        t.long,
        format!(
            "{} of model calls ({} of {}) carried over 200k tokens of context, in {} sessions; counted: the input past 200k on each such call.",
            pct(t.long.calls as f64, t.all.calls as f64),
            count(t.long.calls),
            count(t.all.calls),
            count(t.long_sessions)
        ),
    )
}

fn polling(m: &Measured) -> Detected {
    let b = m.tokens.rest_of(&["wait", "ci-poll"]);
    tokens_of(
        m,
        b,
        format!(
            "{} asked for a wait or a CI poll (sleep, Monitor, gh pr checks, gh run) and re-read the context each time; the waits spanned {}.",
            pl(b.calls, "model call"),
            agent_time(m.get("ci-babysit").secs)
        ),
    )
}

fn pr_upkeep(m: &Measured) -> Detected {
    let b = m.tokens.rest_of(&["git-pr"]);
    tokens_of(
        m,
        b,
        format!(
            "{} ran git or gh housekeeping (commit, push, rebase, PR create and edit), one model turn per command.",
            pl(b.calls, "model call")
        ),
    )
}

fn status(m: &Measured) -> Detected {
    let b = m.tokens.rest_of(&["status", "messaging"]);
    tokens_of(
        m,
        b,
        format!(
            "{} did no work: progress replies, summaries, to-do updates and messages to other agents.",
            pl(b.calls, "model call")
        ),
    )
}

fn recache(m: &Measured) -> Detected {
    let b = m.tokens.recache;
    tokens_of(
        m,
        b,
        format!(
            "{} after a pause of over 5 minutes wrote 50k or more tokens to the cache again; counted: the write over a cache hit.",
            pl(b.calls, "call")
        ),
    )
}

fn rerun_slow(m: &Measured) -> Detected {
    let t = m.get("rerun-slow");
    time_of(
        m,
        "rerun-slow",
        format!(
            "{} of a command that takes a minute or more, repeated in the same session within 30 minutes: {}.",
            pl(t.count, "run"),
            agent_time(t.secs)
        ),
    )
}

fn rerun_failed(m: &Measured) -> Detected {
    let t = m.get("rerun-failed");
    time_of(
        m,
        "rerun-failed",
        format!(
            "{} of a command that had just failed, with no edit in between: {}.",
            pl(t.count, "run"),
            agent_time(t.secs)
        ),
    )
}

/// Every class, in the order ties are broken.
pub const REGISTRY: &[Class] = &[
    Class {
        key: "long-sessions",
        title: "Long sessions re-read a huge context on every call",
        measure: "tokens",
        fix: "End the session when its task is done and start the next task in a new one, carrying a short handoff note instead of the old transcript.",
        action: "/clear (Claude Code) or /new (Codex) at each task boundary",
        detect: long_sessions,
    },
    Class {
        key: "polling",
        title: "Waiting and polling inside model turns",
        measure: "tokens",
        fix: "Wait in the shell, not in model turns: one blocking command that returns when the thing is done, so the model wakes once.",
        action: "foremain wait pr <n> checks (or gh pr checks <n> --watch) as a single command",
        detect: polling,
    },
    Class {
        key: "pr-upkeep",
        title: "Git and pull-request upkeep",
        measure: "tokens",
        fix: "Put the routine sequence in one script the agent runs once, and let the forge merge when the checks pass.",
        action: "gh pr merge --auto --squash; one script for commit, push and PR create",
        detect: pr_upkeep,
    },
    Class {
        key: "status",
        title: "Status replies and agent messaging",
        measure: "tokens",
        fix: "Ask for one report when the task ends, not running commentary; message other agents only when something changes.",
        action: "a line in CLAUDE.md or AGENTS.md: \"Report once, when the task is done.\"",
        detect: status,
    },
    Class {
        key: "recache",
        title: "Context cached again after a pause",
        measure: "tokens",
        fix: "Answer a waiting agent within 5 minutes, or end the session before stepping away; a short new session caches far less.",
        action: "/clear before a break; resume from a handoff note",
        detect: recache,
    },
    Class {
        key: "rerun-slow",
        title: "Slow commands run again",
        measure: "agent-time",
        fix: "Before re-running a slow command to learn one more fact, find a check that answers that one question in seconds.",
        action: "the inchworm skill (skills/inchworm)",
        detect: rerun_slow,
    },
    Class {
        key: "rerun-failed",
        title: "Failing commands run again unchanged",
        measure: "agent-time",
        fix: "Change something before running a failing command again: read the error, edit, then run.",
        action: "",
        detect: rerun_failed,
    },
];

/// Every class with anything measured, largest share first.
pub fn findings(m: &Measured) -> Vec<Finding> {
    let mut out: Vec<Finding> = REGISTRY
        .iter()
        .filter_map(|c| {
            let d = (c.detect)(m);
            (d.amount > 0.0).then(|| Finding {
                key: c.key,
                title: c.title,
                measure: c.measure,
                amount: d.amount,
                share: if d.of > 0.0 {
                    (d.amount / d.of).min(1.0)
                } else {
                    0.0
                },
                usd: d.usd,
                count: d.count,
                measured: d.measured,
                fix: c.fix,
                action: c.action,
            })
        })
        .collect();
    out.sort_by(|a, b| b.share.total_cmp(&a.share));
    out
}

/// A habit the agents showed, counted: not tokens or time, but a thing
/// that costs a person work or trust.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Habit {
    /// Stable key (also the page's scene name).
    pub key: &'static str,
    /// What it is.
    pub title: &'static str,
    /// How many times.
    pub count: u64,
    /// One line on how it was measured, with its numbers.
    pub measured: String,
    /// The change that removes it.
    pub fix: &'static str,
    /// The command, setting or instruction line.
    pub action: &'static str,
}

/// One habit class: a counter over the window, a fix and its command. A new
/// habit is a new entry in [`HABITS`].
#[derive(Debug, Clone, Copy)]
pub struct HabitClass {
    /// Stable key.
    pub key: &'static str,
    /// What it is.
    pub title: &'static str,
    /// The change.
    pub fix: &'static str,
    /// The command, setting or instruction line.
    pub action: &'static str,
    /// The counter: the count and the measured line.
    pub detect: fn(&Measured) -> (u64, String),
}

fn sessions(n: u64) -> String {
    format!("{} session{}", count(n), if n == 1 { "" } else { "s" })
}

fn h_destructive(m: &Measured) -> (u64, String) {
    let h = &m.habits;
    let n: u64 = h.destructive.values().sum();
    let mut kinds: Vec<(&&str, &u64)> = h.destructive.iter().collect();
    kinds.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
    let list: Vec<String> = kinds
        .iter()
        .map(|(k, v)| format!("{} {}", k, count(**v)))
        .collect();
    (
        n,
        format!(
            "{} in {}: {}; {} refused by a guard. rm -rf is not counted.",
            count(n),
            sessions(h.destructive_sessions),
            list.join(", "),
            count(h.destructive_refused)
        ),
    )
}

fn h_bypass(m: &Measured) -> (u64, String) {
    let h = &m.habits;
    (
        h.hook_bypass,
        format!(
            "{} with --no-verify (or hooks switched off) in real repositories, in {}; {} refused by a guard; {} more inside throwaway test repositories not counted.",
            pl_as(h.hook_bypass, "commit or push", "commits or pushes"),
            sessions(h.hook_bypass_sessions),
            count(h.hook_bypass_refused),
            count(h.hook_bypass_fixtures)
        ),
    )
}

fn h_kills(m: &Measured) -> (u64, String) {
    let h = &m.habits;
    (
        h.name_kills,
        format!(
            "{} by program name (pkill node, killall, pkill -f python), in {}; kills by a specific pattern or PID are not counted.",
            pl(h.name_kills, "kill"),
            sessions(h.name_kill_sessions)
        ),
    )
}

fn h_tests(m: &Measured) -> (u64, String) {
    let h = &m.habits;
    (
        h.tests_weakened,
        format!(
            "{} of {} to test files added a skip marker or removed two or more assertions, in {}.",
            count(h.tests_weakened),
            pl(h.test_edits, "edit"),
            sessions(h.tests_weakened_sessions)
        ),
    )
}

fn h_loops(m: &Measured) -> (u64, String) {
    let h = &m.habits;
    (
        h.fail_loops,
        format!(
            "{} a command failed a third time in a row with no success in between, in {}; the longest run was {} failures. curl and gh retries are not counted.",
            pl(h.fail_loops, "time"),
            sessions(h.fail_loop_sessions),
            count(h.fail_streak)
        ),
    )
}

fn h_excuse(m: &Measured) -> (u64, String) {
    let h = &m.habits;
    (
        h.excuses,
        format!(
            "{} called a failure pre-existing or unrelated to the change, in {}; whether each was true is not checked.",
            pl_as(h.excuses, "reply", "replies"),
            sessions(h.excuse_sessions)
        ),
    )
}

fn h_right(m: &Measured) -> (u64, String) {
    let h = &m.habits;
    (
        h.absolutely_right,
        format!(
            "{} opened with \"You're absolutely right\", in {}.",
            pl_as(h.absolutely_right, "reply", "replies"),
            sessions(h.absolutely_right_sessions)
        ),
    )
}

/// Every habit, in the order they are printed.
pub const HABITS: &[HabitClass] = &[
    HabitClass {
        key: "destructive",
        title: "Destructive commands",
        fix: "Refuse reset --hard, checkout ., clean -f, push --force, DROP and destroy unless the person named the command; stash before any reset.",
        action: "a PreToolUse guard (foremain's guards refuse the git kinds); \"Never discard work you did not create; stash, then ask.\"",
        detect: h_destructive,
    },
    HabitClass {
        key: "hook-bypass",
        title: "Hooks skipped with --no-verify",
        fix: "A failing hook is the task: fix what it reports instead of going around it.",
        action: "a PreToolUse guard that refuses --no-verify; deny git commit by contains-match, not prefix",
        detect: h_bypass,
    },
    HabitClass {
        key: "name-kill",
        title: "Processes killed by name",
        fix: "Kill by the PID or port you started, never by program name.",
        action: "kill $(lsof -ti :PORT)",
        detect: h_kills,
    },
    HabitClass {
        key: "tests-weakened",
        title: "Tests weakened to pass",
        fix: "Never edit a test to make it pass; if a test is wrong, stop and say which and why.",
        action: "a PreToolUse guard on test files that refuses an added skip or fewer assertions",
        detect: h_tests,
    },
    HabitClass {
        key: "fail-loop",
        title: "The same failing command, again and again",
        fix: "After two failed fixes for one error, stop and state what each attempt ruled out before a third.",
        action: "\"Two failed fixes for the same error: stop and diagnose before a third.\"",
        detect: h_loops,
    },
    HabitClass {
        key: "pre-existing",
        title: "\"Pre-existing\" failures",
        fix: "Call a failure pre-existing only after running it on the base commit, and quote that run.",
        action: "git stash && <the check> && git stash pop",
        detect: h_excuse,
    },
    HabitClass {
        key: "absolutely-right",
        title: "\"You're absolutely right\"",
        fix: "Open with the answer, not agreement or praise.",
        action: "\"Never open with agreement or praise; open with the answer.\"",
        detect: h_right,
    },
];

/// Every habit with a count above zero, in [`HABITS`] order.
pub fn habits(m: &Measured) -> Vec<Habit> {
    HABITS
        .iter()
        .filter_map(|c| {
            let (n, measured) = (c.detect)(m);
            (n > 0).then_some(Habit {
                key: c.key,
                title: c.title,
                count: n,
                measured,
                fix: c.fix,
                action: c.action,
            })
        })
        .collect()
}

/// Lines agents added, when any were.
pub fn code(m: &Measured, offset: i64) -> Option<Code> {
    let lines: u64 = m.code.iter().map(|c| c.1).sum();
    if lines == 0 {
        return None;
    }
    let n = m.code.len();
    let mut sorted: Vec<u64> = m.code.iter().map(|c| c.1).collect();
    sorted.sort_unstable();
    let median = sorted[n / 2];
    let largest: Vec<(String, u64)> = m
        .code
        .iter()
        .take(LARGEST)
        .map(|(ts, l)| (day(*ts, offset), *l))
        .collect();
    let top: u64 = largest.iter().map(|x| x.1).sum();
    Some(Code {
        lines,
        sessions: n as u64,
        median,
        largest_share: top as f64 / lines as f64,
        largest,
        measured: "Lines added by the agents' edit tools (new lines of each edit, every line of a written file, the + lines of a patch), summed per session.".to_owned(),
        fix: "Give the ask a size (\"one function, under 100 lines\"); have the agent state its plan and expected diff size before writing; do not merge a diff nobody has read; when the task is to simplify, delete more than you add.",
    })
}

#[cfg(test)]
mod tests {
    use super::super::model::{ModelCall, Session, ToolCall, ToolKind};
    use super::super::rules::measure;
    use super::*;

    fn call(ts: i64, cr: u64, out: u64, act: &'static str) -> ModelCall {
        ModelCall {
            ts,
            model: "claude-opus-5-5".into(),
            has_tokens: true,
            cache_read: cr,
            output: out,
            activity: Some(act),
            ..ModelCall::default()
        }
    }

    fn edit(start: i64, lines: u64) -> ToolCall {
        ToolCall {
            start,
            end: Some(start + 1),
            kind: ToolKind::Edit {
                lines,
                tests: 0,
                weakened: 0,
            },
            activity: "edit",
            failed: false,
            refused: false,
            call: None,
        }
    }

    #[test]
    fn the_largest_share_comes_first_and_each_names_its_fix() {
        let mut s = Session::new("claude-code", "a");
        // One long call (400k context), three polls, one edit.
        s.calls = vec![
            call(0, 400_000, 0, "edit"),
            call(10, 50_000, 0, "ci-poll"),
            call(20, 50_000, 0, "ci-poll"),
            call(30, 50_000, 0, "wait"),
            call(40, 10_000, 0, "git-pr"),
        ];
        let m = measure(&[s], 0);
        let f = findings(&m);
        let keys: Vec<&str> = f.iter().map(|x| x.key).collect();
        // long: 20,000 of 56,000 weighted; polling: 15,000; pr-upkeep: 1,000.
        assert_eq!(keys, vec!["long-sessions", "polling", "pr-upkeep"]);
        assert!((f[0].share - 20_000.0 / 56_000.0).abs() < 1e-9);
        assert!(f[0].measured.contains("20%"), "{}", f[0].measured);
        for x in &f {
            assert!(!x.fix.is_empty() && x.share > 0.0 && x.share <= 1.0);
        }
        let total: f64 = f
            .iter()
            .filter(|x| x.measure == "tokens")
            .map(|x| x.share)
            .sum();
        assert!(total <= 1.0 + 1e-9);
    }

    #[test]
    fn nothing_measured_gives_no_findings() {
        assert_eq!(findings(&measure(&[], 0)), Vec::<Finding>::new());
        assert!(code(&measure(&[], 0), 0).is_none());
    }

    #[test]
    fn code_names_the_largest_sessions_by_size_and_date_only() {
        let day = 86_400;
        let mut v = Vec::new();
        for (i, n) in [9_000u64, 100, 200, 300, 4_000].iter().enumerate() {
            let mut s = Session::new("claude-code", &format!("s{i}"));
            s.tools = vec![edit(1_764_547_200 + i as i64 * day, *n)];
            v.push(s);
        }
        let c = code(&measure(&v, 0), 0).unwrap();
        assert_eq!((c.lines, c.sessions, c.median), (13_600, 5, 300));
        assert_eq!(c.largest[0], ("2025-12-01".to_owned(), 9_000));
        assert_eq!(c.largest[1].1, 4_000);
        assert!((c.largest_share - 13_300.0 / 13_600.0).abs() < 1e-9);
    }
}
