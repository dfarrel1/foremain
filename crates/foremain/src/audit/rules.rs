//! The waste categories of design 35.3, each one rule over the event
//! streams. A tool call and a model call's cost are each counted in at most
//! one category: the first in table order that claims them.

use std::collections::{HashMap, HashSet};

use foremain_core::guard::{Facts, GuardContext, WorktreeKind, check_shell};

use super::model::{Session, ToolKind};
use super::prices;

/// A pause longer than this lets the prompt cache expire (seconds).
pub const CACHE_LIFETIME: i64 = 300;
/// A re-cache counts when the call writes at least this many tokens.
pub const RECACHE_MIN_TOKENS: u64 = 50_000;
/// The context budget of design 25.1 (tokens).
pub const CONTEXT_BUDGET: u64 = 200_000;
/// A slow command runs at least this long (seconds).
pub const SLOW_SECS: i64 = 60;
/// A slow command run again within this many seconds counts.
pub const RERUN_WINDOW: i64 = 1800;
/// Idle gaps from the end of a turn to the next prompt count from this long...
pub const IDLE_MIN: i64 = 60;
/// ...up to this long; a longer gap is a parked session.
pub const IDLE_MAX: i64 = 4 * 3600;
/// Gaps between events up to this long count as active time.
pub const ACTIVE_GAP: i64 = 600;

/// The categories, in claim order.
pub const KEYS: [&str; 8] = [
    "rerun-failed",
    "rerun-slow",
    "ci-babysit",
    "limit-wait",
    "idle-on-you",
    "cache-expired",
    "context-over-200k",
    "destructive",
];

/// What a category is called and what removes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Meta {
    /// Category key.
    pub key: &'static str,
    /// Receipt label.
    pub label: &'static str,
    /// What the count counts.
    pub unit: &'static str,
    /// The foremAIn piece that removes it.
    pub fix: &'static str,
    /// That piece's status in the design (built, written, designed).
    pub status: &'static str,
}

/// The metadata of every category, in [`KEYS`] order.
pub const META: [Meta; 8] = [
    Meta {
        key: "rerun-failed",
        label: "Failing command re-run unchanged",
        unit: "runs",
        fix: "repeat-failure guard",
        status: "designed",
    },
    Meta {
        key: "rerun-slow",
        label: "Slow command run again",
        unit: "runs",
        fix: "inchworm skill",
        status: "built",
    },
    Meta {
        key: "ci-babysit",
        label: "Agents waiting on CI",
        unit: "polls",
        fix: "foremain watch checks",
        status: "designed",
    },
    Meta {
        key: "limit-wait",
        label: "Stuck at a usage limit",
        unit: "stops",
        fix: "limit recovery",
        status: "written",
    },
    Meta {
        key: "idle-on-you",
        label: "Agents idle waiting on you",
        unit: "waits",
        fix: "needs-you queue on your phone",
        status: "written",
    },
    Meta {
        key: "cache-expired",
        label: "Context re-cached after a pause",
        unit: "re-reads",
        fix: "needs-you queue on your phone",
        status: "written",
    },
    Meta {
        key: "context-over-200k",
        label: "Context carried past 200k",
        unit: "calls",
        fix: "handoff skill",
        status: "built",
    },
    Meta {
        key: "destructive",
        label: "Destructive commands attempted",
        unit: "commands",
        fix: "foremAIn guards",
        status: "built",
    },
];

/// One category's measured numbers.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Tally {
    /// How many times it happened.
    pub count: u64,
    /// Seconds of agent or session time.
    pub secs: i64,
    /// Dollars at API rates (priced calls only).
    pub money: f64,
    /// Seconds per local weekday (0 = Monday).
    pub day_secs: [i64; 7],
    /// Dollars per local weekday.
    pub day_money: [f64; 7],
    /// The most runs of one command (rerun categories).
    pub max_runs: u64,
    /// The program of that command, from the fixed list (24.4), or `other`.
    pub program: &'static str,
    /// `destructive` only: how many were already refused by foremAIn.
    pub refused: u64,
    /// `limit-wait` only: stops that have not resumed.
    pub open: u64,
}

/// Everything measured over a window.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Measured {
    /// Per category, in [`KEYS`] order.
    pub tallies: Vec<Tally>,
    /// Sessions with an event in the window, per harness.
    pub sessions: Vec<(&'static str, u64)>,
    /// Model calls in the window.
    pub calls: u64,
    /// Calls whose cost is known.
    pub priced_calls: u64,
    /// Dollars of all priced calls.
    pub spend: f64,
    /// Active agent time (seconds): gaps of at most 10 minutes between a
    /// session's events.
    pub active_secs: i64,
    /// Most sessions with a model call in the same 10 minutes.
    pub peak_sessions: u64,
    /// Share of model calls between 00:00 and 05:00 local time.
    pub night_share: f64,
}

impl Measured {
    /// One category's tally.
    pub fn get(&self, key: &str) -> &Tally {
        let i = KEYS.iter().position(|k| *k == key).unwrap_or(0);
        &self.tallies[i]
    }
}

/// No repositories: only the destructive-git guard speaks.
struct NoRepos;

impl Facts for NoRepos {
    fn worktree_kind(&self, _path: &str) -> WorktreeKind {
        WorktreeKind::NotWorktree
    }
    fn read_text(&self, _path: &str) -> Option<String> {
        None
    }
}

/// True when foremAIn's default guards refuse this shell command.
pub fn would_refuse(cmd: &str) -> bool {
    let ctx = GuardContext::new("/");
    check_shell(&foremain_shell::parse(cmd), &ctx, &NoRepos).is_some()
}

/// Activity classes that cannot change a file.
fn changes_nothing(activity: &str) -> bool {
    matches!(
        activity,
        "read" | "wait" | "ci-poll" | "messaging" | "status" | "tooling"
    )
}

fn union_len(mut v: Vec<(i64, i64)>) -> i64 {
    v.sort_unstable();
    let mut total = 0;
    let mut cur: Option<(i64, i64)> = None;
    for (a, b) in v {
        match cur {
            Some((ca, cb)) if a <= cb => cur = Some((ca, cb.max(b))),
            Some((ca, cb)) => {
                total += cb - ca;
                cur = Some((a, b));
            }
            None => cur = Some((a, b)),
        }
    }
    if let Some((a, b)) = cur {
        total += b - a;
    }
    total
}

/// Local weekday (0 = Monday) of a unix time at a UTC offset.
pub fn weekday(ts: i64, offset: i64) -> usize {
    // 1970-01-01 was a Thursday (index 3).
    let days = (ts + offset).div_euclid(86_400);
    usize::try_from((days + 3).rem_euclid(7)).unwrap_or(0)
}

fn local_hour(ts: i64, offset: i64) -> i64 {
    (ts + offset).rem_euclid(86_400) / 3600
}

/// Keep only the events inside `[since, until]`.
pub fn clip(s: &mut Session, since: i64, until: i64) {
    let inside = |t: i64| t >= since && t <= until;
    let mut map = vec![None; s.calls.len()];
    let mut kept = Vec::new();
    for (i, c) in s.calls.drain(..).enumerate() {
        if inside(c.ts) {
            map[i] = Some(kept.len());
            kept.push(c);
        }
    }
    s.calls = kept;
    s.tools.retain(|t| inside(t.start));
    for t in &mut s.tools {
        t.call = t.call.and_then(|c| map[c]);
    }
    s.waits.retain(|w| inside(w.1));
    s.window_start = since;
    s.limits.retain(|t| inside(*t));
}

/// Measure every category over sessions already clipped to the window.
#[allow(clippy::too_many_lines)]
pub fn measure(sessions: &[Session], offset: i64) -> Measured {
    let mut m = Measured {
        tallies: vec![Tally::default(); KEYS.len()],
        ..Measured::default()
    };
    let mut per_harness: HashMap<&'static str, u64> = HashMap::new();
    let mut buckets: HashMap<i64, u64> = HashMap::new();
    let mut night = 0u64;
    let mut runs_by_cmd: [HashMap<String, u64>; 2] = [HashMap::new(), HashMap::new()];

    for s in sessions {
        if s.is_empty() {
            continue;
        }
        *per_harness.entry(s.harness).or_default() += 1;
        let mut claimed_tool = vec![false; s.tools.len()];
        let mut claimed_call = vec![false; s.calls.len()];
        let mut spans: Vec<Vec<(i64, i64)>> = vec![Vec::new(); KEYS.len()];

        // Totals, concurrency, night share, active time.
        let mut seen_buckets = HashSet::new();
        let mut times: Vec<i64> = Vec::new();
        for c in &s.calls {
            m.calls += 1;
            if let Some(cost) = prices::cost(c) {
                m.priced_calls += 1;
                m.spend += cost;
            }
            if seen_buckets.insert(c.ts.div_euclid(600)) {
                *buckets.entry(c.ts.div_euclid(600)).or_default() += 1;
            }
            if local_hour(c.ts, offset) < 5 {
                night += 1;
            }
            times.push(c.ts);
        }
        for t in &s.tools {
            times.push(t.start);
            times.extend(t.end);
        }
        times.sort_unstable();
        m.active_secs += times
            .windows(2)
            .map(|w| w[1] - w[0])
            .filter(|g| *g <= ACTIVE_GAP)
            .sum::<i64>();

        let claim_call =
            |m: &mut Measured, k: usize, call: Option<usize>, claimed_call: &mut Vec<bool>| {
                if let Some(ci) = call
                    && !claimed_call[ci]
                {
                    claimed_call[ci] = true;
                    if let Some(cost) = prices::cost(&s.calls[ci]) {
                        m.tallies[k].money += cost;
                        m.tallies[k].day_money[weekday(s.calls[ci].ts, offset)] += cost;
                    }
                }
            };

        // rerun-failed (0) and rerun-slow (1).
        let mut changes = 0u64;
        let mut failed_at: HashMap<&str, u64> = HashMap::new();
        let mut slow_end: HashMap<&str, i64> = HashMap::new();
        for (i, t) in s.tools.iter().enumerate() {
            match &t.kind {
                ToolKind::Edit => changes += 1,
                ToolKind::Other => {
                    if !changes_nothing(t.activity) {
                        changes += 1;
                    }
                }
                ToolKind::Shell { cmd } => {
                    let Some(end) = t.end else { continue };
                    let cmd = cmd.as_str();
                    let unchanged = failed_at.get(cmd) == Some(&changes);
                    if !changes_nothing(t.activity) {
                        changes += 1;
                    }
                    if t.failed {
                        if unchanged {
                            claimed_tool[i] = true;
                            m.tallies[0].count += 1;
                            spans[0].push((t.start, end));
                            m.tallies[0].day_secs[weekday(t.start, offset)] += end - t.start;
                            *runs_by_cmd[0]
                                .entry(format!("{}\0{cmd}", s.id))
                                .or_insert(1) += 1;
                            claim_call(&mut m, 0, t.call, &mut claimed_call);
                        }
                        failed_at.insert(cmd, changes);
                    } else {
                        failed_at.remove(cmd);
                    }
                    if !claimed_tool[i]
                        && let Some(&prev) = slow_end.get(cmd)
                        && t.start - prev <= RERUN_WINDOW
                        && t.start >= prev
                    {
                        claimed_tool[i] = true;
                        m.tallies[1].count += 1;
                        spans[1].push((t.start, end));
                        m.tallies[1].day_secs[weekday(t.start, offset)] += end - t.start;
                        *runs_by_cmd[1]
                            .entry(format!("{}\0{cmd}", s.id))
                            .or_insert(1) += 1;
                        claim_call(&mut m, 1, t.call, &mut claimed_call);
                    }
                    if end - t.start >= SLOW_SECS || slow_end.contains_key(cmd) {
                        slow_end.insert(cmd, end);
                    }
                }
            }
        }

        // ci-babysit (2).
        for (i, t) in s.tools.iter().enumerate() {
            if claimed_tool[i] || !matches!(t.activity, "ci-poll" | "wait") {
                continue;
            }
            claimed_tool[i] = true;
            m.tallies[2].count += 1;
            if let Some(end) = t.end {
                spans[2].push((t.start, end));
                m.tallies[2].day_secs[weekday(t.start, offset)] += end - t.start;
            }
        }
        for (ci, c) in s.calls.iter().enumerate() {
            if matches!(c.activity, Some("ci-poll" | "wait")) {
                claim_call(&mut m, 2, Some(ci), &mut claimed_call);
            }
        }

        // limit-wait (3): from a notice to the next model call.
        let mut last_counted_until = i64::MIN;
        for &n in &s.limits {
            if n < last_counted_until {
                continue;
            }
            m.tallies[3].count += 1;
            if let Some(c) = s.calls.iter().find(|c| c.ts > n) {
                spans[3].push((n, c.ts));
                m.tallies[3].day_secs[weekday(n, offset)] += c.ts - n;
                last_counted_until = c.ts;
            } else {
                m.tallies[3].open += 1;
                last_counted_until = i64::MAX;
            }
        }

        // idle-on-you (4).
        // The rule judges the whole gap; only the part inside the window counts.
        for &(a, b) in &s.waits {
            let gap = b - a;
            if !(IDLE_MIN..=IDLE_MAX).contains(&gap) || s.limits.iter().any(|&n| n >= a && n <= b) {
                continue;
            }
            let a = a.max(s.window_start);
            m.tallies[4].count += 1;
            spans[4].push((a, b));
            m.tallies[4].day_secs[weekday(a, offset)] += b - a;
        }

        // cache-expired (5) and context-over-200k (6).
        for (ci, c) in s.calls.iter().enumerate() {
            if ci > 0
                && c.ts - s.calls[ci - 1].ts > CACHE_LIFETIME
                && c.cache_write >= RECACHE_MIN_TOKENS
                && !claimed_call[ci]
            {
                claimed_call[ci] = true;
                m.tallies[5].count += 1;
                if let Some(p) = prices::rewrite_premium(c) {
                    m.tallies[5].money += p;
                    m.tallies[5].day_money[weekday(c.ts, offset)] += p;
                }
            }
        }
        for (ci, c) in s.calls.iter().enumerate() {
            let ctx = c.context();
            if ctx > CONTEXT_BUDGET && !claimed_call[ci] {
                claimed_call[ci] = true;
                m.tallies[6].count += 1;
                if let Some(cost) = prices::input_cost(c) {
                    let part = cost * (ctx - CONTEXT_BUDGET) as f64 / ctx as f64;
                    m.tallies[6].money += part;
                    m.tallies[6].day_money[weekday(c.ts, offset)] += part;
                }
            }
        }

        // destructive (7): distinct commands per session.
        let mut seen = HashSet::new();
        for t in &s.tools {
            let Some(cmd) = t.shell() else { continue };
            if (t.refused || would_refuse(cmd)) && seen.insert(cmd) {
                m.tallies[7].count += 1;
                if t.refused {
                    m.tallies[7].refused += 1;
                }
            }
        }

        for (k, v) in spans.into_iter().enumerate() {
            m.tallies[k].secs += union_len(v);
        }
    }

    for (k, runs) in runs_by_cmd.iter().enumerate() {
        if let Some((key, n)) = runs
            .iter()
            .max_by(|a, b| a.1.cmp(b.1).then_with(|| b.0.cmp(a.0)))
        {
            m.tallies[k].max_runs = *n;
            let cmd = key.split_once('\0').map_or("", |x| x.1);
            m.tallies[k].program = crate::otel::sources::program(cmd);
        }
    }
    let mut h: Vec<(&'static str, u64)> = per_harness.into_iter().collect();
    h.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    m.sessions = h;
    m.peak_sessions = buckets.values().copied().max().unwrap_or(0);
    if m.calls > 0 {
        m.night_share = night as f64 / m.calls as f64;
    }
    m
}

#[cfg(test)]
mod tests {
    use super::super::model::{ModelCall, ToolCall};
    use super::*;

    fn shell(cmd: &str, start: i64, secs: i64, failed: bool) -> ToolCall {
        ToolCall {
            start,
            end: Some(start + secs),
            activity: crate::usage::Activity::of_shell(cmd).name(),
            kind: ToolKind::Shell { cmd: cmd.into() },
            failed,
            refused: false,
            call: None,
        }
    }

    fn edit(start: i64) -> ToolCall {
        ToolCall {
            start,
            end: Some(start + 1),
            activity: "edit",
            kind: ToolKind::Edit,
            failed: false,
            refused: false,
            call: None,
        }
    }

    fn session(tools: Vec<ToolCall>) -> Session {
        let mut s = Session::new("claude-code", "s");
        s.tools = tools;
        s
    }

    #[test]
    fn failing_rerun_counts_only_when_nothing_changed() {
        let s = session(vec![
            shell("cargo test", 0, 10, true),
            shell("cat x", 20, 1, false),
            shell("cargo test", 30, 10, true),
            shell("cargo test", 50, 10, true),
            edit(70),
            shell("cargo test", 80, 10, true),
            shell("cargo test", 100, 10, false),
        ]);
        let m = measure(&[s], 0);
        let t = m.get("rerun-failed");
        assert_eq!(t.count, 2);
        assert_eq!(t.secs, 20);
        assert_eq!(t.max_runs, 3);
        assert_eq!(t.program, "cargo");
    }

    #[test]
    fn a_build_in_between_counts_as_a_change() {
        let s = session(vec![
            shell("cargo test", 0, 10, true),
            shell("cargo build", 20, 10, false),
            shell("cargo test", 40, 10, true),
        ]);
        assert_eq!(measure(&[s], 0).get("rerun-failed").count, 0);
    }

    #[test]
    fn slow_rerun_within_thirty_minutes() {
        let s = session(vec![
            shell("make all", 0, 120, false),
            shell("make all", 600, 120, false),
            shell("make all", 5000, 120, false),
            shell("ls", 6000, 1, false),
            shell("ls", 6001, 1, false),
        ]);
        let t = measure(&[s], 0).get("rerun-slow").clone();
        assert_eq!((t.count, t.secs), (1, 120));
    }

    #[test]
    fn ci_waits_idle_limits_and_destructive() {
        let mut s = session(vec![
            shell("gh pr checks 7 --watch", 0, 300, false),
            shell("sleep 60", 400, 60, false),
            shell("git reset --hard origin/main", 500, 1, false),
            shell("git reset --hard origin/main", 510, 1, false),
        ]);
        s.calls = vec![
            ModelCall {
                ts: 1000,
                ..ModelCall::default()
            },
            ModelCall {
                ts: 9000,
                ..ModelCall::default()
            },
        ];
        s.limits = vec![2000];
        s.waits = vec![(1100, 1700), (1900, 2500), (3000, 3010), (20_000, 40_000)];
        let m = measure(&[s], 0);
        assert_eq!(
            (m.get("ci-babysit").count, m.get("ci-babysit").secs),
            (2, 360)
        );
        assert_eq!(
            (m.get("limit-wait").count, m.get("limit-wait").secs),
            (1, 7000)
        );
        assert_eq!(
            (m.get("idle-on-you").count, m.get("idle-on-you").secs),
            (1, 600)
        );
        assert_eq!(m.get("destructive").count, 1);
    }

    #[test]
    fn recache_and_context_costs() {
        let mut s = session(vec![]);
        let call = |ts, cw, cr| ModelCall {
            ts,
            model: "claude-opus-5-5".into(),
            has_tokens: true,
            cache_write: cw,
            cache_read: cr,
            ..ModelCall::default()
        };
        s.calls = vec![
            call(0, 0, 100_000),
            call(1000, 100_000, 0),
            call(1010, 0, 400_000),
        ];
        let m = measure(&[s], 0);
        let r = m.get("cache-expired");
        assert_eq!(r.count, 1);
        assert!((r.money - 0.1 * 4.8).abs() < 1e-9);
        let c = m.get("context-over-200k");
        assert_eq!(c.count, 1);
        assert!((c.money - 0.4 * 0.2 * 0.5).abs() < 1e-9);
    }

    #[test]
    fn a_wait_across_the_window_start_counts_its_inside_part() {
        let mut s = session(vec![]);
        s.calls = vec![ModelCall {
            ts: 10_000,
            ..ModelCall::default()
        }];
        s.waits = vec![(8_000, 10_000), (1_000, 10_000)];
        clip(&mut s, 9_000, 20_000);
        let m = measure(&[s], 0);
        // Both gaps are under 4 hours, so both count; each counts only its
        // last 1000 s, the part inside the window, and the two overlap.
        assert_eq!(m.get("idle-on-you").count, 2);
        assert_eq!(m.get("idle-on-you").secs, 1000);
    }

    #[test]
    fn weekdays() {
        // 2026-12-01 is a Tuesday.
        let t = foremain_core::time::Timestamp::parse("2026-12-01T12:00:00Z")
            .unwrap()
            .unix;
        assert_eq!(weekday(t, 0), 1);
        assert_eq!(weekday(t, 13 * 3600), 2);
    }

    #[test]
    fn guard_check_matches_the_destructive_set() {
        assert!(would_refuse("git push --force origin main"));
        assert!(!would_refuse("git push origin feature"));
        assert!(!would_refuse("rm -rf target"));
    }
}
