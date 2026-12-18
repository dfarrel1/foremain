//! The hunt log, the trend and the recurring causes (design 49.5, 49.6):
//! what one dry run adds to the log, and what the log says over the weeks.
//! The files are read and written by `foremain hunt`.

use std::collections::{BTreeMap, BTreeSet};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::hunt::Finding;
use crate::schema::Versioned;

/// How long a finding a pass saw stays seen: one that is missing from a
/// pass or two, because a source could not be read, is not logged again
/// when it comes back; one gone longer is a new finding.
pub const SEEN_KEEP: i64 = 3600;

/// One line of the hunt log, `hunt-finding.v1` (49.6): a finding the first
/// time a dry run saw it, with when, where and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct LogLine {
    /// Always 1.
    pub schema_version: u32,
    /// When it was seen (Unix seconds).
    pub at: i64,
    /// The finding: its kind, subject, machine, evidence, source and what a
    /// clean would do.
    #[serde(flatten)]
    pub finding: Finding,
    /// Its cause, kind and source, as the trend counts it (49.5).
    pub cause: String,
    /// A dry run saw it: nothing was changed.
    pub dry_run: bool,
}

/// The lines a dry run at `now` logs (49.6): each finding whose key is not
/// in `seen`, the keys earlier passes saw with when each was last seen.
/// `seen` comes back with this pass's keys at `now`, without the keys last
/// seen more than [`SEEN_KEEP`] ago. Keys are dropped after this pass's are
/// added, so a finding that is still there after a day without a pass is
/// the same one. Credentials are withheld from the text, because the lines
/// go to the fleet store.
pub fn to_log(found: &[Finding], seen: &mut BTreeMap<String, i64>, now: i64) -> Vec<LogLine> {
    let mut out = Vec::new();
    for f in found {
        if seen.insert(f.key(), now).is_none() {
            let mut finding = f.clone();
            for e in &mut finding.evidence {
                *e = crate::redact::secrets(e);
            }
            out.push(LogLine {
                schema_version: LogLine::VERSION,
                at: now,
                finding,
                cause: f.cause(),
                dry_run: true,
            });
        }
    }
    seen.retain(|_, at| now - *at <= SEEN_KEEP);
    out
}

/// One line of the hunt's session record, `hunt-session.v1` (49.6): a
/// session foremAIn started that a pass saw, once per week. The rate
/// divides by these, so it counts the machines and weeks the findings
/// come from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionLine {
    /// Always 1.
    pub schema_version: u32,
    /// The Monday, 00:00 UTC, of the week (Unix seconds).
    pub week: i64,
    /// The machine it ran on.
    pub machine: String,
    /// The session's id.
    pub session: String,
}

/// The lines a pass at `now` adds for the sessions of `machine` it saw this
/// week; `have` is the machine's record so far.
pub fn new_sessions(
    ids: &[String],
    have: &[SessionLine],
    machine: &str,
    now: i64,
) -> Vec<SessionLine> {
    let week = week_start(now);
    let known: BTreeSet<&str> = have
        .iter()
        .filter(|l| l.week == week && l.machine == machine)
        .map(|l| l.session.as_str())
        .collect();
    ids.iter()
        .map(String::as_str)
        .collect::<BTreeSet<_>>()
        .difference(&known)
        .map(|s| SessionLine {
            schema_version: SessionLine::VERSION,
            week,
            machine: machine.to_owned(),
            session: (*s).to_owned(),
        })
        .collect()
}

/// The lines of one file, with the number of each line that did not parse.
/// A bad line is left out and named: every other line still counts.
pub fn parse_lines<T: serde::de::DeserializeOwned>(text: &str) -> (Vec<T>, Vec<usize>) {
    let mut lines = Vec::new();
    let mut bad = Vec::new();
    for (i, l) in text.lines().enumerate() {
        if l.trim().is_empty() {
            continue;
        }
        match serde_json::from_str::<T>(l) {
            Ok(x) => lines.push(x),
            Err(_) => bad.push(i + 1),
        }
    }
    (lines, bad)
}

/// The Monday 00:00 UTC that starts the week of `t` (Unix seconds).
pub fn week_start(t: i64) -> i64 {
    let d = t.div_euclid(86_400);
    // 1970-01-01 was a Thursday: three days after a Monday.
    (d - (d + 3).rem_euclid(7)) * 86_400
}

/// One week of the trend (49.6).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Week {
    /// Its Monday, 00:00 UTC (Unix seconds).
    pub start: i64,
    /// Sessions foremAIn started that a pass saw in it.
    pub sessions: u32,
    /// Distinct findings first seen in it.
    pub findings: u32,
    /// Distinct findings first seen in it, by cause.
    pub by_cause: BTreeMap<String, u32>,
    /// Nodes of the `dag.graphs` programs done in it, when a program is
    /// configured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done_nodes: Option<u32>,
}

impl Week {
    /// `n` findings per 100 of its sessions (49.1); `None` when no session
    /// was seen in it.
    pub fn rate(&self, n: u32) -> Option<f64> {
        (self.sessions > 0).then(|| f64::from(n) * 100.0 / f64::from(self.sessions))
    }
}

/// The last `weeks` weeks up to `now`, oldest first: the sessions seen and
/// the distinct findings per week, overall and by cause, and beside them
/// the `done` times of work graph nodes when there are any. A finding logged twice in one week (by
/// a dry run, then by a clean) counts once.
pub fn trend(
    lines: &[LogLine],
    sessions: &[SessionLine],
    done: Option<&[i64]>,
    now: i64,
    weeks: u32,
) -> Vec<Week> {
    let last = week_start(now);
    let first = last - i64::from(weeks.max(1) - 1) * 7 * 86_400;
    let mut out: Vec<Week> = (0..weeks.max(1))
        .map(|i| Week {
            start: first + i64::from(i) * 7 * 86_400,
            sessions: 0,
            findings: 0,
            by_cause: BTreeMap::new(),
            done_nodes: done.map(|_| 0),
        })
        .collect();
    let index = |t: i64| {
        let w = week_start(t);
        (w >= first && w <= last).then(|| usize::try_from((w - first) / (7 * 86_400)).ok())?
    };
    let mut counted = BTreeSet::new();
    for l in lines {
        let Some(i) = index(l.at) else { continue };
        if counted.insert((i, l.finding.key())) {
            out[i].findings += 1;
            *out[i].by_cause.entry(l.cause.clone()).or_default() += 1;
        }
    }
    let distinct: BTreeSet<(i64, &str, &str)> = sessions
        .iter()
        .map(|s| (s.week, s.machine.as_str(), s.session.as_str()))
        .collect();
    for (week, _, _) in distinct {
        if let Some(i) = index(week) {
            out[i].sessions += 1;
        }
    }
    for t in done.unwrap_or_default() {
        if let Some(n) = index(*t).and_then(|i| out[i].done_nodes.as_mut()) {
            *n += 1;
        }
    }
    out
}

/// A cause seen at least `count` times in the `days` days up to `now`
/// (49.5), with its findings there, oldest first. Each finding counts once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Recurring {
    /// The cause.
    pub cause: String,
    /// Its distinct findings in the window, oldest first.
    pub findings: Vec<LogLine>,
}

/// Every cause that recurs: seen `count` times or more in `days` days up to
/// `now`, most findings first.
pub fn recurring(lines: &[LogLine], count: u32, days: u32, now: i64) -> Vec<Recurring> {
    let from = now - i64::from(days) * 86_400;
    let mut by: BTreeMap<&str, Vec<&LogLine>> = BTreeMap::new();
    let mut counted = BTreeSet::new();
    let mut sorted: Vec<&LogLine> = lines
        .iter()
        .filter(|l| l.at > from && l.at <= now)
        .collect();
    sorted.sort_by_key(|l| l.at);
    for l in sorted {
        if counted.insert(l.finding.key()) {
            by.entry(&l.cause).or_default().push(l);
        }
    }
    let mut out: Vec<Recurring> = by
        .into_iter()
        .filter(|(_, v)| v.len() >= usize::try_from(count.max(1)).unwrap_or(usize::MAX))
        .map(|(c, v)| Recurring {
            cause: c.to_owned(),
            findings: v.into_iter().cloned().collect(),
        })
        .collect();
    out.sort_by(|a, b| {
        b.findings
            .len()
            .cmp(&a.findings.len())
            .then_with(|| a.cause.cmp(&b.cause))
    });
    out
}

/// The machine that raises the proposal for a recurring cause: of the
/// machines with a finding of it in the window, the first by name, so a
/// fleet that shares its log raises one ask, not one per machine.
pub fn proposer(r: &Recurring) -> Option<&str> {
    r.findings.iter().map(|l| l.finding.machine.as_str()).min()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hunt::Kind;

    const NOW: i64 = 1_800_000_000;

    fn finding(kind: Kind, subject: &str, machine: &str, source: &str) -> Finding {
        Finding {
            kind,
            subject: subject.into(),
            machine: machine.into(),
            evidence: vec!["seen".into()],
            source: source.into(),
            clean: "stop it".into(),
            reset: None,
        }
    }

    fn at(s: &str) -> i64 {
        crate::time::parse_utc_seconds(s).unwrap()
    }

    #[test]
    fn a_dry_run_logs_a_finding_once_and_again_after_it_was_gone() {
        let f = finding(Kind::OrphanProcess, "pid 42", "m1", "review");
        let mut seen = BTreeMap::new();
        assert_eq!(to_log(std::slice::from_ref(&f), &mut seen, NOW).len(), 1);
        assert!(to_log(std::slice::from_ref(&f), &mut seen, NOW + 600).is_empty());
        // Missing from one pass, back within the hour: still the same one.
        assert!(to_log(&[], &mut seen, NOW + 1200).is_empty());
        assert!(to_log(std::slice::from_ref(&f), &mut seen, NOW + 1800).is_empty());
        // Gone for longer than SEEN_KEEP: a new finding.
        assert!(to_log(&[], &mut seen, NOW + 1800 + SEEN_KEEP + 1).is_empty());
        assert!(seen.is_empty());
        let again = to_log(&[f], &mut seen, NOW + 1800 + SEEN_KEEP + 2);
        assert_eq!(again.len(), 1);
        assert_eq!(again[0].cause, "orphan-process · review");
        assert!(again[0].dry_run);
        // Still there after a day with no pass: the same one.
        let day = NOW + 86_400;
        let g = finding(Kind::DeadLock, "/s/x.lock", "m1", "lock");
        assert_eq!(to_log(std::slice::from_ref(&g), &mut seen, day).len(), 1);
        assert!(to_log(&[g], &mut seen, day + 86_400).is_empty());
    }

    #[test]
    fn a_credential_in_the_evidence_is_not_logged() {
        let key = format!("AK{}", "IAIOSFODNN7EXAMPLE");
        let mut f = finding(Kind::OrphanProcess, "pid 1", "m1", "curl");
        f.evidence = vec![format!("command curl -H {key}")];
        let l = to_log(&[f], &mut BTreeMap::new(), NOW);
        assert!(!l[0].finding.evidence[0].contains(&key), "{l:?}");
        assert!(
            l[0].finding.evidence[0].starts_with("command curl"),
            "{l:?}"
        );
    }

    #[test]
    fn a_session_is_recorded_once_a_week() {
        let now = at("2026-12-18T12:00:00Z");
        let ids = ["a".to_owned(), "b".to_owned(), "a".to_owned()];
        let first = new_sessions(&ids, &[], "m1", now);
        assert_eq!(first.len(), 2);
        assert_eq!(first[0].week, at("2026-12-14T00:00:00Z"));
        assert!(new_sessions(&ids, &first, "m1", now + 600).is_empty());
        assert_eq!(new_sessions(&ids, &first, "m2", now).len(), 2);
        assert_eq!(new_sessions(&ids, &first, "m1", now + 7 * 86_400).len(), 2);
    }

    #[test]
    fn a_log_line_round_trips_and_a_bad_line_is_named() {
        let mut seen = BTreeMap::new();
        let l = to_log(
            &[finding(Kind::DeadLock, "/s/x.lock", "m1", "lock")],
            &mut seen,
            NOW,
        );
        let text = format!("{}\nnot json\n", serde_json::to_string(&l[0]).unwrap());
        let (lines, bad) = parse_lines::<LogLine>(&text);
        assert_eq!(lines, l);
        assert_eq!(bad, vec![2]);
        let v: serde_json::Value = serde_json::to_value(&l[0]).unwrap();
        assert_eq!(v["kind"], "dead-lock");
        assert_eq!(v["schema_version"], 1);
    }

    #[test]
    fn a_week_starts_on_monday_utc() {
        let monday = at("2026-12-14T00:00:00Z");
        assert_eq!(week_start(at("2026-12-18T12:06:31Z")), monday);
        assert_eq!(week_start(monday), monday);
        assert_eq!(
            week_start(at("2026-12-13T23:59:59Z")),
            at("2026-12-07T00:00:00Z")
        );
    }

    #[test]
    fn the_trend_counts_each_finding_once_a_week_with_done_nodes_beside_it() {
        let now = at("2026-12-18T12:00:00Z");
        let mut seen = BTreeMap::new();
        let a = finding(Kind::OrphanProcess, "pid 1", "m1", "review");
        let b = finding(Kind::StaleClaim, "claim x", "m2", "fm-drift");
        let mut lines = to_log(&[a.clone()], &mut seen, at("2026-12-08T10:00:00Z"));
        lines.extend(to_log(
            &[a.clone(), b],
            &mut BTreeMap::new(),
            at("2026-12-15T10:00:00Z"),
        ));
        // The same finding again in the same week counts once.
        lines.extend(to_log(
            &[a],
            &mut BTreeMap::new(),
            at("2026-12-16T10:00:00Z"),
        ));
        let done = [at("2026-12-09T00:00:00Z"), at("2026-11-01T00:00:00Z")];
        let mut sessions = new_sessions(&["a".into(), "b".into()], &[], "m1", now);
        sessions.extend(new_sessions(&["a".into(), "c".into()], &[], "m2", now));
        // The same record read from the fleet store too counts once.
        sessions.extend(sessions.clone());
        let w = trend(&lines, &sessions, Some(&done), now, 3);
        assert_eq!(w.len(), 3);
        assert_eq!(w[0].start, at("2026-11-30T00:00:00Z"));
        assert_eq!((w[0].findings, w[0].done_nodes), (0, Some(0)));
        assert_eq!((w[1].findings, w[1].done_nodes), (1, Some(1)));
        assert_eq!((w[1].sessions, w[1].rate(w[1].findings)), (0, None));
        assert_eq!((w[2].findings, w[2].sessions), (2, 4));
        assert_eq!(w[2].rate(w[2].findings), Some(50.0));
        assert_eq!(w[2].by_cause["orphan-process · review"], 1);
        assert_eq!(w[2].by_cause["stale-claim · fm-drift"], 1);
        assert_eq!(trend(&lines, &[], None, now, 1)[0].done_nodes, None);
    }

    #[test]
    fn a_cause_seen_three_times_in_seven_days_recurs_and_one_machine_raises_it() {
        let now = at("2026-12-18T12:00:00Z");
        let mut lines = Vec::new();
        for (i, (m, day)) in [("m2", "11"), ("m1", "14"), ("m2", "17"), ("m3", "01")]
            .into_iter()
            .enumerate()
        {
            let f = finding(Kind::OrphanProcess, &format!("pid {i}"), m, "review");
            lines.extend(to_log(
                &[f],
                &mut BTreeMap::new(),
                at(&format!("2026-12-{day}T13:00:00Z")),
            ));
        }
        // The same finding seen again does not add to the count.
        let dup = lines[0].clone();
        lines.push(LogLine {
            at: dup.at + 60,
            ..dup
        });
        lines.extend(to_log(
            &[finding(Kind::DeadLock, "/x", "m1", "lock")],
            &mut BTreeMap::new(),
            now,
        ));
        let r = recurring(&lines, 3, 7, now);
        assert_eq!(r.len(), 1, "{r:?}");
        assert_eq!(r[0].cause, "orphan-process · review");
        assert_eq!(r[0].findings.len(), 3);
        assert_eq!(proposer(&r[0]), Some("m1"));
        assert!(recurring(&lines, 4, 7, now).is_empty());
    }
}
