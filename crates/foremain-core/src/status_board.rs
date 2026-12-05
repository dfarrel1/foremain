//! `foremain status`: the few facts coordinators used to look up on a timer,
//! as lines a program can compare (design 25.5). Each job runner's relay
//! (slots in use, queued), the jobs the inchworm check holds, the sessions
//! that are stalled, and each open pull request's checks.
//!
//! The lines carry no ages or clocks, so two snapshots of an unchanged
//! state are equal and the keeper posts only when one differs.
//!
//! No I/O: the CLI gathers rows and pull requests.

use serde::Serialize;

use crate::session_view::{self, Group, HELD_STALLED, JobKind, Row};

/// One open pull request and where its checks stand.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PrLine {
    /// `owner/name`, as the forge names it.
    pub repo: String,
    /// Its number.
    pub number: u64,
    /// Its title.
    pub title: String,
    /// `pass`, `fail`, `pending`, `no checks`, or why they could not be read.
    pub checks: String,
}

/// The status lines, in a fixed order: runners, held jobs, stalled
/// sessions, pull requests.
pub fn lines(rows: &[Row], prs: &[PrLine]) -> Vec<String> {
    let mut out = Vec::new();
    let mut relays: Vec<&Row> = rows.iter().filter(|r| session_view::is_relay(r)).collect();
    relays.sort_by(|a, b| a.machine.cmp(&b.machine));
    for r in relays {
        // The line without how long a down relay has been down.
        let (line, down) = session_view::relay_line(r);
        let line = if down {
            line.split(':').next().unwrap_or(&line).to_owned()
        } else {
            line
        };
        out.push(format!("runner {}: {line}", r.machine));
    }
    let mut held: Vec<&Row> = rows
        .iter()
        .filter(|r| session_view::is_job(r) && session_view::job_kind(r) == JobKind::Held)
        .collect();
    held.sort_by(|a, b| (&a.machine, &a.label).cmp(&(&b.machine, &b.label)));
    if !held.is_empty() {
        let past = held
            .iter()
            .filter(|r| r.last_said.starts_with(HELD_STALLED))
            .count();
        let names: Vec<String> = held
            .iter()
            .map(|r| r.label.trim_start_matches("job ").to_owned())
            .collect();
        out.push(format!(
            "held by the inchworm check: {} ({past} past 15 min): {}",
            held.len(),
            names.join(", ")
        ));
    }
    let mut stalled: Vec<&Row> = rows
        .iter()
        .filter(|r| !session_view::is_job(r) && !session_view::is_relay(r))
        .filter(|r| session_view::group_of(r) == Group::Stalled)
        .collect();
    stalled.sort_by(|a, b| (&a.machine, &a.label).cmp(&(&b.machine, &b.label)));
    if !stalled.is_empty() {
        let names: Vec<String> = stalled
            .iter()
            .map(|r| format!("{} ({})", r.label, r.machine))
            .collect();
        out.push(format!(
            "stalled sessions: {}: {}",
            stalled.len(),
            names.join(", ")
        ));
    }
    let mut prs: Vec<&PrLine> = prs.iter().collect();
    prs.sort_by(|a, b| (&a.repo, a.number).cmp(&(&b.repo, b.number)));
    for p in prs {
        // A repository whose pull requests could not be read.
        if p.number == 0 {
            out.push(format!("pr {}: {}", p.repo, p.checks));
            continue;
        }
        out.push(format!(
            "pr {}#{} {}: {}",
            p.repo,
            p.number,
            p.checks,
            session_view::clip(&p.title, 60)
        ));
    }
    out
}

/// The post for a change: the lines that are new since `before`, and the
/// count of those that went away. `None` when nothing changed.
pub fn change(before: &[String], now: &[String]) -> Option<String> {
    if before == now {
        return None;
    }
    let gone = before.iter().filter(|l| !now.contains(l)).count();
    let mut msg = String::from("status changed");
    if gone > 0 {
        msg.push_str(&format!(
            " ({gone} line{} gone)",
            if gone == 1 { "" } else { "s" }
        ));
    }
    msg.push(':');
    if now.is_empty() {
        msg.push_str(" nothing running, held, stalled or open");
    }
    for l in now {
        let mark = if before.contains(l) { " " } else { "+" };
        msg.push_str(&format!("\n{mark} {l}"));
    }
    Some(msg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_view::View;

    fn row(machine: &str, harness: &str, label: &str, state: View, said: &str) -> Row {
        let mut r: Row = serde_json::from_str(&format!(
            r#"{{"machine":"{machine}","harness":"{harness}","session_id":"{label}","label":"{label}","state":"idle","named":false,"cwd":"/","active":0,"spoke":0,"cpu":0.0,"rss":0}}"#
        ))
        .unwrap();
        r.state = state;
        r.last_said = said.into();
        r
    }

    fn pr(n: u64, checks: &str) -> PrLine {
        PrLine {
            repo: "o/r".into(),
            number: n,
            title: format!("change {n}"),
            checks: checks.into(),
        }
    }

    #[test]
    fn the_lines_name_runners_held_jobs_stalled_sessions_and_prs_without_clocks() {
        let mut lane = row("laptop", "claude-code", "lane-a", View::Idle, "");
        lane.holds = Some("branch track/a".into());
        let rows = vec![
            row(
                "runner",
                "relay",
                "queue relay",
                View::Busy,
                "relay up · up running=2/6 queued=1",
            ),
            row(
                "runner",
                "job",
                "job m-2",
                View::Idle,
                "held past 15 min at step 3: 1 need (p) · since 11:00Z",
            ),
            row(
                "runner",
                "job",
                "job m-1",
                View::Idle,
                "held at step 3: 1 need (p) · since 12:00Z",
            ),
            row("runner", "job", "job b-1", View::Busy, "running: compiling"),
            row(
                "down",
                "relay",
                "queue relay",
                View::Idle,
                "relay down: STATUS 12 min old · up running=0/6",
            ),
            lane,
        ];
        assert_eq!(
            lines(
                &rows,
                &[
                    pr(12, "pending"),
                    pr(9, "pass"),
                    PrLine {
                        repo: "o/s".into(),
                        number: 0,
                        title: String::new(),
                        checks: "forge unread (auth)".into()
                    }
                ]
            ),
            [
                "runner down: relay down",
                "runner runner: relay up · slots 2/6 · queued 1",
                "held by the inchworm check: 2 (1 past 15 min): m-1, m-2",
                "stalled sessions: 1: lane-a (laptop)",
                "pr o/r#9 pass: change 9",
                "pr o/r#12 pending: change 12",
                "pr o/s: forge unread (auth)",
            ]
        );
    }

    #[test]
    fn a_change_is_posted_only_when_a_line_differs_and_marks_the_new_ones() {
        let a = vec![
            "pr o/r#9 pending: x".to_owned(),
            "runner r: relay up".to_owned(),
        ];
        assert_eq!(change(&a, &a), None);
        let b = vec![
            "pr o/r#9 pass: x".to_owned(),
            "runner r: relay up".to_owned(),
        ];
        assert_eq!(
            change(&a, &b).unwrap(),
            "status changed (1 line gone):\n+ pr o/r#9 pass: x\n  runner r: relay up"
        );
        assert_eq!(
            change(&b, &[]).unwrap(),
            "status changed (2 lines gone): nothing running, held, stalled or open"
        );
    }
}
