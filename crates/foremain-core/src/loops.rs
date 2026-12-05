//! The keep/discard loop (design 15.3): the program file a person writes,
//! how a metric's output is scored, which paths an iteration may change,
//! the results table, whether a loop is running, and [`LoopView`], the
//! `loop.v1` record of one loop that the phone's Loops screen reads.
//!
//! A program file is `.foremain/loops/<name>.md`: YAML front matter, then
//! the goal in prose.
//!
//! ```text
//! ---
//! editable: [src/parse.rs]
//! metric: cargo bench --bench parse -- --quick | tail -1
//! direction: lower
//! guard: cargo test -p parser
//! timebox: 10m
//! max_iterations: 20
//! runner: codex
//! max_budget_usd: 0.5
//! max_turns: 30
//! ---
//! Make parsing faster without changing what it accepts.
//! ```

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Directory of program files and results, relative to the work tree.
pub const DIR: &str = ".foremain/loops";

/// Header of the results table.
pub const HEADER: &str = "iteration\trunner\tscore\toutcome\tcommit\tidea";

/// Which way the metric improves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    Higher,
    Lower,
}

/// Who makes each iteration's change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Runner {
    /// A session already open makes the change, then runs `foremain loop run`.
    Interactive,
    /// One fresh headless turn of this harness per iteration.
    Headless(String),
}

impl Runner {
    pub fn name(&self) -> &str {
        match self {
            Runner::Interactive => "interactive",
            Runner::Headless(h) => h,
        }
    }
}

/// Harnesses with a headless runner.
pub const HEADLESS: &[&str] = &["codex", "claude-code"];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Front {
    editable: Vec<String>,
    metric: String,
    direction: Direction,
    guard: String,
    timebox: String,
    max_iterations: Option<u32>,
    max_minutes: Option<u64>,
    runner: String,
    max_budget_usd: Option<f64>,
    max_turns: Option<u32>,
}

/// A parsed program file.
#[derive(Debug, Clone, PartialEq)]
pub struct Program {
    pub goal: String,
    pub editable: Vec<String>,
    pub metric: String,
    pub direction: Direction,
    pub guard: String,
    pub timebox_secs: u64,
    pub max_iterations: Option<u32>,
    pub max_minutes: Option<u64>,
    pub runner: Runner,
    pub max_budget_usd: Option<f64>,
    pub max_turns: Option<u32>,
}

/// Parse a program file. Every problem found is returned, each as one line.
pub fn parse(text: &str) -> Result<Program, Vec<String>> {
    let Some((front, goal)) = text
        .strip_prefix("---\n")
        .and_then(|t| t.split_once("\n---\n").or_else(|| t.split_once("\n---")))
    else {
        return Err(vec![
            "no front matter: the file starts with a line `---`, the settings, and another `---`"
                .to_owned(),
        ]);
    };
    let f: Front = serde_norway::from_str(front).map_err(|e| vec![e.to_string()])?;
    let mut bad = Vec::new();
    let goal = goal.trim().to_owned();
    if goal.is_empty() {
        bad.push("no goal: write it in prose after the front matter".to_owned());
    }
    let editable: Vec<String> = f
        .editable
        .iter()
        .map(|p| p.trim().trim_end_matches('/').to_owned())
        .collect();
    if editable.is_empty() {
        bad.push("editable is empty: name the paths an iteration may change".to_owned());
    }
    for p in &editable {
        if p.is_empty() || p == "." || p.starts_with('/') || p.split('/').any(|s| s == "..") {
            bad.push(format!(
                "editable `{p}` is not a path inside the work tree; name files or directories under it"
            ));
        } else if p == ".foremain" || p.starts_with(".foremain/") {
            bad.push(format!(
                "editable `{p}` covers the loop's own files; an iteration may not change them"
            ));
        }
    }
    for (k, v) in [("metric", &f.metric), ("guard", &f.guard)] {
        if v.trim().is_empty() {
            bad.push(format!("{k} is empty: give the command"));
        }
    }
    let timebox_secs = crate::track_rules::parse_duration(&f.timebox)
        .and_then(|s| u64::try_from(s).ok())
        .filter(|s| *s > 0);
    if timebox_secs.is_none() {
        bad.push(format!(
            "timebox `{}` is not a duration such as 10m or 1h",
            f.timebox
        ));
    }
    if f.max_iterations.unwrap_or(0) == 0 && f.max_minutes.unwrap_or(0) == 0 {
        bad.push("no cap: set max_iterations or max_minutes (above 0)".to_owned());
    }
    let runner = match f.runner.as_str() {
        "interactive" => Runner::Interactive,
        h if HEADLESS.contains(&h) => Runner::Headless(h.to_owned()),
        other => {
            bad.push(format!(
                "runner `{other}` has no runner; use interactive, {}",
                HEADLESS.join(" or ")
            ));
            Runner::Interactive
        }
    };
    if matches!(runner, Runner::Headless(_)) {
        if !f.max_budget_usd.is_some_and(|b| b > 0.0) {
            bad.push("a headless runner needs max_budget_usd (above 0)".to_owned());
        }
        if f.max_turns.unwrap_or(0) == 0 {
            bad.push("a headless runner needs max_turns (above 0)".to_owned());
        }
    }
    if !bad.is_empty() {
        return Err(bad);
    }
    Ok(Program {
        goal,
        editable,
        metric: f.metric,
        direction: f.direction,
        guard: f.guard,
        timebox_secs: timebox_secs.unwrap_or(0),
        max_iterations: f.max_iterations.filter(|n| *n > 0),
        max_minutes: f.max_minutes.filter(|n| *n > 0),
        runner,
        max_budget_usd: f.max_budget_usd,
        max_turns: f.max_turns,
    })
}

/// A new program file for `foremain loop new`.
pub fn template() -> String {
    "---\n\
     editable: [src/CHANGE-ME.rs]\n\
     metric: echo 0\n\
     direction: higher\n\
     guard: 'true'\n\
     timebox: 10m\n\
     max_iterations: 10\n\
     runner: interactive\n\
     # for runner: codex or claude-code, also\n\
     # max_budget_usd: 0.5\n\
     # max_turns: 30\n\
     ---\n\
     The goal, in prose: what better means, and what must not change.\n"
        .to_owned()
}

/// The score in a metric's output: the last number on its last non-empty
/// line.
pub fn score(output: &str) -> Option<f64> {
    let line = output.lines().rev().find(|l| !l.trim().is_empty())?;
    line.split(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-' || c == 'e' || c == 'E'))
        .filter_map(|w| {
            w.trim_matches(|c| c == '.' || c == 'e' || c == 'E')
                .parse::<f64>()
                .ok()
        })
        .rfind(|n| n.is_finite())
}

/// True when `new` beats `best` in direction `d`. Equal is not better.
pub fn better(d: Direction, new: f64, best: f64) -> bool {
    match d {
        Direction::Higher => new > best,
        Direction::Lower => new < best,
    }
}

/// True when `path` (relative to the work tree, `/`-separated) is one of
/// `editable` or under one of its directories.
pub fn in_scope(path: &str, editable: &[String]) -> bool {
    editable.iter().any(|e| {
        path == e
            || path
                .strip_prefix(e.as_str())
                .is_some_and(|r| r.starts_with('/'))
    })
}

/// What an iteration came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    /// The score of the starting commit, before any change.
    Baseline,
    /// Better than the best so far: committed.
    Kept,
    /// No better, the guard failed, or nothing changed: restored.
    Reverted,
    /// A path outside `editable`, or the program file, changed: the whole
    /// iteration was restored without scoring.
    Violation,
}

impl Outcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Outcome::Baseline => "baseline",
            Outcome::Kept => "kept",
            Outcome::Reverted => "reverted",
            Outcome::Violation => "violation",
        }
    }

    fn from_str(s: &str) -> Option<Self> {
        Some(match s {
            "baseline" => Outcome::Baseline,
            "kept" => Outcome::Kept,
            "reverted" => Outcome::Reverted,
            "violation" => Outcome::Violation,
            _ => return None,
        })
    }
}

/// One row of `.foremain/loops/<name>.results.tsv`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Row {
    /// 0 for the baseline, then 1, 2, ...
    pub iteration: u32,
    /// `interactive`, `codex` or `claude-code`.
    pub runner: String,
    /// The metric's score; none when the iteration was not scored.
    pub score: Option<f64>,
    pub outcome: Outcome,
    /// The kept commit, or the starting commit on the baseline row; empty
    /// otherwise.
    pub commit: String,
    /// What the iteration tried, in one line.
    pub idea: String,
}

fn cell(s: &str) -> String {
    s.replace(['\t', '\n', '\r'], " ")
}

impl Row {
    /// The row as one TSV line, without the newline.
    pub fn line(&self) -> String {
        format!(
            "{}\t{}\t{}\t{}\t{}\t{}",
            self.iteration,
            cell(&self.runner),
            self.score.map_or_else(|| "-".to_owned(), |s| s.to_string()),
            self.outcome.as_str(),
            cell(&self.commit),
            cell(&self.idea)
        )
    }
}

/// The rows of a results table; the header and unreadable lines are skipped.
pub fn rows(tsv: &str) -> Vec<Row> {
    tsv.lines()
        .filter(|l| *l != HEADER)
        .filter_map(|l| {
            let mut c = l.splitn(6, '\t');
            Some(Row {
                iteration: c.next()?.parse().ok()?,
                runner: c.next()?.to_owned(),
                score: c.next().map(|s| s.parse().ok())?,
                outcome: Outcome::from_str(c.next()?)?,
                commit: c.next()?.to_owned(),
                idea: c.next().unwrap_or("").to_owned(),
            })
        })
        .collect()
}

/// The best score so far: the baseline's, or the last kept one's.
pub fn best(rows: &[Row]) -> Option<f64> {
    rows.iter()
        .rev()
        .find(|r| matches!(r.outcome, Outcome::Kept | Outcome::Baseline))
        .and_then(|r| r.score)
}

/// The `loop.v1` format version.
pub const SCHEMA_VERSION: u32 = 1;

/// A loop's files, relative to the work tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Files {
    /// `<name>.md`, written by the person.
    pub program: String,
    /// `<name>.started.md`: the program as it was at the baseline; the loop
    /// runs by this copy, so an edit to the program mid-loop changes nothing.
    pub started: String,
    /// `<name>.results.tsv`.
    pub results: String,
    /// `<name>.lock`: present while `foremain loop run` runs; holds its pid
    /// and start time ([`lock_line`]).
    pub lock: String,
    /// `<name>.stop`: asks a running loop to end after its current
    /// iteration.
    pub stop: String,
}

/// The files of loop `name`.
pub fn files(name: &str) -> Files {
    let f = |ext: &str| format!("{DIR}/{name}{ext}");
    Files {
        program: f(".md"),
        started: f(".started.md"),
        results: f(".results.tsv"),
        lock: f(".lock"),
        stop: f(".stop"),
    }
}

/// True when `name` can name a loop: letters, digits, `-` and `_`.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// The lock file's text: the running process and when it started.
pub fn lock_line(pid: u32, started_unix: u64) -> String {
    format!("{pid} {started_unix}\n")
}

/// The pid and start time in a lock file's text.
pub fn parse_lock(text: &str) -> Option<(u32, u64)> {
    let mut w = text.split_whitespace();
    Some((w.next()?.parse().ok()?, w.next()?.parse().ok()?))
}

/// Whether a loop is running.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum State {
    /// No live process holds the lock.
    Idle,
    /// A live process holds the lock.
    Running,
    /// Running, and asked to end after its current iteration.
    Stopping,
}

/// The state from the lock file's text (if any), whether the stop file
/// exists, and a test for whether a pid is alive. A lock whose process is
/// gone is idle: the run ended without removing it.
pub fn state(
    lock: Option<&str>,
    stop: bool,
    alive: impl Fn(u32) -> bool,
) -> (State, Option<(u32, u64)>) {
    match lock.and_then(parse_lock) {
        Some((pid, at)) if alive(pid) => (
            if stop {
                State::Stopping
            } else {
                State::Running
            },
            Some((pid, at)),
        ),
        _ => (State::Idle, None),
    }
}

/// One loop: its program, results and state (`loop.v1`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct LoopView {
    /// Always 1.
    pub schema_version: u32,
    /// The loop's name (its program file is `.foremain/loops/<name>.md`).
    pub name: String,
    /// The goal, the program file's prose.
    pub goal: String,
    /// `interactive`, `codex` or `claude-code`.
    pub runner: String,
    pub direction: Direction,
    /// The metric command.
    pub metric: String,
    /// The guard command.
    pub guard: String,
    /// Paths an iteration may change.
    pub editable: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_iterations: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_minutes: Option<u64>,
    /// Iterations run, the baseline not counted.
    pub iterations: u32,
    /// The baseline score.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline: Option<f64>,
    /// The best score so far.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub best: Option<f64>,
    pub state: State,
    /// The running process, while running.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    /// When the running process started (Unix seconds), while running.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_unix: Option<u64>,
    /// Every row of the results table, oldest first.
    pub rows: Vec<Row>,
}

/// Iterations run: rows other than the baseline.
pub fn used(rows: &[Row]) -> u32 {
    u32::try_from(
        rows.iter()
            .filter(|r| r.outcome != Outcome::Baseline)
            .count(),
    )
    .unwrap_or(u32::MAX)
}

/// Build the view from a parsed program, its rows and its state.
pub fn view(
    name: &str,
    p: &Program,
    rows: Vec<Row>,
    state: (State, Option<(u32, u64)>),
) -> LoopView {
    LoopView {
        schema_version: SCHEMA_VERSION,
        name: name.to_owned(),
        goal: p.goal.clone(),
        runner: p.runner.name().to_owned(),
        direction: p.direction,
        metric: p.metric.clone(),
        guard: p.guard.clone(),
        editable: p.editable.clone(),
        max_iterations: p.max_iterations,
        max_minutes: p.max_minutes,
        iterations: used(&rows),
        baseline: rows
            .iter()
            .find(|r| r.outcome == Outcome::Baseline)
            .and_then(|r| r.score),
        best: best(&rows),
        state: state.0,
        pid: state.1.map(|s| s.0),
        started_unix: state.1.map(|s| s.1),
        rows,
    }
}

/// Read loop `name` through `read`, which returns a file's text by its
/// path relative to the work tree (`None` when it does not exist): the
/// program (its started copy when the loop has one), the results and the
/// state. `Err` carries the problems with the program file, one per line.
pub fn load(
    name: &str,
    read: impl Fn(&str) -> Option<String>,
    alive: impl Fn(u32) -> bool,
) -> Result<LoopView, Vec<String>> {
    let f = files(name);
    let text = read(&f.started)
        .or_else(|| read(&f.program))
        .ok_or_else(|| vec![format!("{} cannot be read", f.program)])?;
    let program = parse(&text)?;
    let rows = rows(&read(&f.results).unwrap_or_default());
    let st = state(read(&f.lock).as_deref(), read(&f.stop).is_some(), alive);
    Ok(view(name, &program, rows, st))
}

/// The loops among the file names in `.foremain/loops/`: each `<name>.md`
/// with a valid name that is not a started copy, sorted.
pub fn names<I: IntoIterator<Item = String>>(entries: I) -> Vec<String> {
    let mut out: Vec<String> = entries
        .into_iter()
        .filter_map(|n| {
            let stem = n.strip_suffix(".md")?;
            (!stem.ends_with(".started") && valid_name(stem)).then(|| stem.to_owned())
        })
        .collect();
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = "---\neditable: [src/a.rs, lib/]\nmetric: ./bench\ndirection: lower\nguard: make test\ntimebox: 5m\nmax_iterations: 3\nrunner: codex\nmax_budget_usd: 0.5\nmax_turns: 20\n---\nMake it faster.\n";

    #[test]
    fn parses_a_program() {
        let p = parse(GOOD).unwrap();
        assert_eq!(p.editable, ["src/a.rs", "lib"]);
        assert_eq!(p.direction, Direction::Lower);
        assert_eq!(p.timebox_secs, 300);
        assert_eq!(p.runner, Runner::Headless("codex".into()));
        assert_eq!(p.goal, "Make it faster.");
        assert!(parse(&template()).is_ok(), "{:?}", parse(&template()));
    }

    #[test]
    fn refuses_what_would_make_a_loop_unsafe() {
        let errs = |t: &str| parse(t).unwrap_err().join("\n");
        let e = errs(
            &GOOD
                .replace("max_budget_usd: 0.5\n", "")
                .replace("max_turns: 20\n", ""),
        );
        assert!(
            e.contains("max_budget_usd") && e.contains("max_turns"),
            "{e}"
        );
        let e = errs(&GOOD.replace("max_iterations: 3\n", ""));
        assert!(e.contains("no cap"), "{e}");
        let e = errs(&GOOD.replace("[src/a.rs, lib/]", "[../x, .foremain/loops]"));
        assert!(
            e.contains("`../x`") && e.contains("loop's own files"),
            "{e}"
        );
        let e = errs(&GOOD.replace("runner: codex", "runner: aider"));
        assert!(e.contains("runner `aider`"), "{e}");
        let e = errs(&GOOD.replace("timebox: 5m", "timebox: soon"));
        assert!(e.contains("timebox"), "{e}");
        assert!(errs(&GOOD.replace("runner", "runer")).contains("unknown field"));
        assert!(errs("no front matter").contains("front matter"));
    }

    #[test]
    fn scores_the_last_number_on_the_last_line() {
        assert_eq!(score("warming up 3\ntime: 41.5 ms\n\n"), Some(41.5));
        assert_eq!(score("passed 120 of 130"), Some(130.0));
        assert_eq!(score("-3.25"), Some(-3.25));
        assert_eq!(score("1e3"), Some(1000.0));
        assert_eq!(score("done."), None);
        assert_eq!(score(""), None);
        assert!(better(Direction::Lower, 1.0, 2.0) && !better(Direction::Lower, 2.0, 2.0));
        assert!(better(Direction::Higher, 3.0, 2.0) && !better(Direction::Higher, 1.0, 2.0));
    }

    #[test]
    fn scope_is_paths_and_directories() {
        let ed = vec!["src/a.rs".to_owned(), "lib".to_owned()];
        assert!(in_scope("src/a.rs", &ed));
        assert!(in_scope("lib/x/y.rs", &ed));
        assert!(!in_scope("src/a.rs.bak", &ed));
        assert!(!in_scope("library.rs", &ed));
        assert!(!in_scope("src/b.rs", &ed));
    }

    #[test]
    fn rows_round_trip_and_best_follows_kept() {
        let mk = |i, score, outcome| Row {
            iteration: i,
            runner: "codex".into(),
            score,
            outcome,
            commit: "abc".into(),
            idea: "tab\there".into(),
        };
        let all = [
            mk(0, Some(10.0), Outcome::Baseline),
            mk(1, Some(12.0), Outcome::Reverted),
            mk(2, Some(8.0), Outcome::Kept),
            mk(3, None, Outcome::Violation),
        ];
        let tsv: String = std::iter::once(HEADER.to_owned())
            .chain(all.iter().map(Row::line))
            .collect::<Vec<_>>()
            .join("\n");
        let back = rows(&tsv);
        assert_eq!(back.len(), 4);
        assert_eq!(back[3].score, None);
        assert_eq!(back[0].idea, "tab here");
        assert_eq!(best(&back), Some(8.0));
        assert_eq!(best(&back[..2]), Some(10.0));
    }

    #[test]
    fn state_needs_a_live_pid() {
        let lock = lock_line(42, 1_700_000_000);
        assert_eq!(parse_lock(&lock), Some((42, 1_700_000_000)));
        assert_eq!(state(Some(&lock), false, |p| p == 42).0, State::Running);
        assert_eq!(state(Some(&lock), true, |p| p == 42).0, State::Stopping);
        assert_eq!(state(Some(&lock), false, |_| false), (State::Idle, None));
        assert_eq!(state(Some("junk"), false, |_| true).0, State::Idle);
        assert_eq!(state(None, true, |_| true).0, State::Idle);
    }

    #[test]
    fn load_reads_program_results_and_state() {
        use std::collections::BTreeMap;
        let f = files("speed");
        let mut fs: BTreeMap<String, String> = BTreeMap::new();
        fs.insert(f.program.clone(), GOOD.to_owned());
        fs.insert(
            f.results.clone(),
            format!(
                "{HEADER}\n0\tcodex\t10\tbaseline\tabc\tstarting commit\n1\tcodex\t8\tkept\tdef\tinline\n2\tcodex\t-\tviolation\t\ttouched README\n"
            ),
        );
        fs.insert(f.lock.clone(), lock_line(7, 99));
        let reader = |fs: &BTreeMap<String, String>| {
            let fs = fs.clone();
            move |p: &str| fs.get(p).cloned()
        };

        let v = load("speed", reader(&fs), |p| p == 7).unwrap();
        assert_eq!(v.state, State::Running);
        assert_eq!((v.pid, v.started_unix), (Some(7), Some(99)));
        assert_eq!(
            (v.baseline, v.best, v.iterations),
            (Some(10.0), Some(8.0), 2)
        );
        assert_eq!(v.runner, "codex");
        assert_eq!(v.rows.len(), 3);

        let json = serde_json::to_value(&v).unwrap();
        assert_eq!(json["schema_version"], 1);
        assert_eq!(json["state"], "running");
        assert_eq!(json["direction"], "lower");
        assert_eq!(json["rows"][2]["outcome"], "violation");
        assert!(json["rows"][2]["score"].is_null());
        let back: LoopView = serde_json::from_value(json).unwrap();
        assert_eq!(back, v);

        fs.insert(f.stop.clone(), String::new());
        assert_eq!(
            load("speed", reader(&fs), |_| true).unwrap().state,
            State::Stopping
        );

        // The started copy is the program once the loop has begun.
        fs.insert(
            f.started.clone(),
            GOOD.replace("max_iterations: 3", "max_iterations: 9"),
        );
        assert_eq!(
            load("speed", reader(&fs), |_| false)
                .unwrap()
                .max_iterations,
            Some(9)
        );

        fs.insert(files("broken").program, "---\nrunner: x\n---\n".to_owned());
        assert!(load("broken", reader(&fs), |_| false).is_err());
        assert!(load("missing", reader(&fs), |_| false).unwrap_err()[0].contains("cannot be read"));

        let listed = [
            "speed.md",
            "speed.started.md",
            "speed.results.tsv",
            "bad name.md",
            "a-b.md",
        ];
        assert_eq!(names(listed.map(String::from)), ["a-b", "speed"]);
    }
}
