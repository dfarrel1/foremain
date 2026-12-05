//! Waits that nobody will resolve, and the one notice that tells the one
//! who can (design 25.5).
//!
//! A wait is stalled when the thing waited on is dead, when its resolver is
//! not a live session, or when it outlived its bound. Three kinds are read
//! here: jobs the inchworm check has held past 15 minutes, sessions `top`
//! shows as stalled, and requests on the bus that nobody answered (sent to
//! a session that is not live, or unanswered for 30 minutes). Each gets one
//! notice on the bus, addressed to its resolver, saying what clears it; if
//! it is still stalled 30 minutes later, one more; then none. Nothing is
//! refused and nothing is done for anyone.
//!
//! No I/O: the keeper gathers rows and bus messages and posts the notices.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::bus_view::Msg;
use crate::session_view::{self, Group, HELD_STALLED, JobKind, Rest, Row, View};

/// A request unanswered this long, to a live session, is stalled (seconds).
pub const REQUEST_BOUND_SECS: i64 = 1800;
/// The second (and last) notice comes this long after the first (seconds).
pub const REPEAT_SECS: i64 = 1800;
/// A stalled session counts only if it was active this recently (seconds):
/// an old session holding a branch is close-out's business, not a wait.
pub const SESSION_RECENT_SECS: i64 = 24 * 3600;
/// A request to a session that is not live counts after this long, so a
/// session that is just starting is not taken for gone (seconds).
pub const GONE_GRACE_SECS: i64 = 120;

/// One stalled wait.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stall {
    /// Stable while the wait lasts: `held:<machine>/<job>`,
    /// `session:<id>`, `request:<id>`.
    pub key: String,
    /// What is stalled, in one line.
    pub what: String,
    /// Who the notice goes to (`session:<id>`); none for everyone.
    pub to: Option<String>,
    /// What clears it.
    pub clears: String,
}

/// Notices sent for one wait.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sent {
    /// How many (1 or 2).
    pub count: u32,
    /// When the first went out (Unix seconds).
    pub first: i64,
}

/// A session counts as live this long after it was last active, so one on
/// another computer, known only from its published summary, is not taken
/// for gone (seconds; summaries are republished every 30 minutes).
pub const LIVE_RECENT_SECS: i64 = 40 * 60;

/// Whether session `id` (or an id it is the prefix of) is live: a row for
/// it has a process, is not idle, or was active in the last
/// [`LIVE_RECENT_SECS`]. `None` when no row names it: a session on a
/// computer this view does not read is unknown, never taken for gone.
fn live(rows: &[Row], id: &str, now: i64) -> Option<bool> {
    let id = id.trim();
    let mine: Vec<&Row> = rows
        .iter()
        .filter(|r| id.len() >= 4 && r.session_id.starts_with(id))
        .collect();
    if mine.is_empty() {
        return None;
    }
    Some(mine.iter().any(|r| {
        r.pid.is_some() || r.state != View::Idle || now - r.active.max(r.spoke) < LIVE_RECENT_SECS
    }))
}

/// Every stalled wait in `rows` and `msgs` at `now`.
pub fn stalls(rows: &[Row], msgs: &[Msg], now: i64) -> Vec<Stall> {
    let mut out = Vec::new();
    for r in rows.iter().filter(|r| session_view::is_job(r)) {
        if session_view::job_kind(r) == JobKind::Held && r.last_said.starts_with(HELD_STALLED) {
            let job = r.label.trim_start_matches("job ");
            out.push(Stall {
                key: format!("held:{}/{job}", r.machine),
                what: format!("job {job} on {} is {}", r.machine, r.last_said),
                to: None,
                clears: "answer each need: run its probe class, or record the fix with `foremain inchworm fix`".into(),
            });
        }
    }
    for r in rows
        .iter()
        .filter(|r| !session_view::is_job(r) && !session_view::is_relay(r))
        .filter(|r| now - r.active.max(r.spoke) < SESSION_RECENT_SECS)
    {
        if session_view::group_of(r) != Group::Stalled {
            continue;
        }
        let Rest::Stalled(why) = session_view::rest(r) else {
            continue;
        };
        out.push(Stall {
            key: format!("session:{}", r.session_id),
            what: format!("session {} ({}) is stalled: {why}", r.label, r.machine),
            to: Some(format!("session:{}", r.session_id)),
            clears: "act on what it waited for, or hand off or close out the work it holds".into(),
        });
    }
    for m in msgs
        .iter()
        .filter(|m| m.open_request(now) && m.moved_to.is_empty())
    {
        let ids: Vec<&str> =
            m.to.iter()
                .filter_map(|t| t.strip_prefix("session:"))
                .collect();
        let Some(id) = ids.first() else { continue };
        let short = session_view::clip(id, 8);
        let mid = session_view::clip(&m.id, 10);
        let state = live(rows, id, now);
        if state == Some(false) {
            if now - m.at >= GONE_GRACE_SECS && !m.session.is_empty() {
                out.push(Stall {
                    key: format!("request:{}", m.id),
                    what: format!(
                        "request {mid} to session {short} is waiting on a session that is not live: {}",
                        session_view::clip(&m.text, 80)
                    ),
                    to: Some(format!("session:{}", m.session)),
                    clears: "send it to the session that now does that work (foremain top), or to its track".into(),
                });
            }
        } else if state == Some(true) && now - m.at >= REQUEST_BOUND_SECS {
            out.push(Stall {
                key: format!("request:{}", m.id),
                what: format!(
                    "request {mid} from {} unanswered for {} min: {}",
                    m.from(),
                    (now - m.at) / 60,
                    session_view::clip(&m.text, 80)
                ),
                to: Some(format!("session:{id}")),
                clears: format!("answer it, or acknowledge it: foremain bus ack {}", m.id),
            });
        }
    }
    out
}

/// The stalls to send a notice for now: those never noticed, and those
/// noticed once at least [`REPEAT_SECS`] ago. Returns each with whether it
/// is the last notice.
pub fn due<'a>(
    stalls: &'a [Stall],
    sent: &BTreeMap<String, Sent>,
    now: i64,
) -> Vec<(&'a Stall, bool)> {
    stalls
        .iter()
        .filter_map(|s| match sent.get(&s.key) {
            None => Some((s, false)),
            Some(x) if x.count == 1 && now - x.first >= REPEAT_SECS => Some((s, true)),
            Some(_) => None,
        })
        .collect()
}

/// The notice's text.
pub fn notice(s: &Stall, last: bool) -> String {
    let tail = if last {
        " (second and last notice)"
    } else {
        ""
    };
    format!("stalled: {}. Clears it: {}{tail}", s.what, s.clears)
}

/// The record after sending `posted` at `now`: their counts go up, and
/// waits no longer stalled are forgotten (a wait that stalls again later
/// gets its notices again).
pub fn record(
    sent: &BTreeMap<String, Sent>,
    stalls: &[Stall],
    posted: &[&str],
    now: i64,
) -> BTreeMap<String, Sent> {
    let mut out = BTreeMap::new();
    for s in stalls {
        let before = sent.get(&s.key).copied();
        let x = if posted.contains(&s.key.as_str()) {
            Sent {
                count: before.map_or(1, |b| b.count + 1),
                first: before.map_or(now, |b| b.first),
            }
        } else if let Some(b) = before {
            b
        } else {
            continue;
        };
        out.insert(s.key.clone(), x);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bus::Event;

    const NOW: i64 = 1_800_000_000;

    fn row(id: &str, harness: &str, label: &str, said: &str) -> Row {
        let mut r: Row = serde_json::from_str(&format!(
            r#"{{"machine":"laptop","harness":"{harness}","session_id":"{id}","label":"{label}","state":"idle","named":false,"cwd":"/","active":{NOW},"spoke":{NOW}}}"#
        ))
        .unwrap();
        r.last_said = said.into();
        r
    }

    fn request(id: &str, from: &str, to: &str, ago: i64) -> Event {
        let ts = crate::session::rfc3339(NOW - ago);
        serde_json::from_str(&format!(
            r#"{{"v":2,"id":"{id}","ts":"{ts}","topic":"request","msg":"run the suite","session_id":"{from}","to":["session:{to}"]}}"#
        ))
        .unwrap()
    }

    fn msgs(evs: Vec<Event>) -> Vec<Msg> {
        crate::bus_view::build(
            evs.into_iter()
                .map(|e| ("b".to_owned(), e.id.clone(), e))
                .collect(),
        )
    }

    #[test]
    fn a_held_job_past_its_bound_is_stalled_and_one_within_it_is_not() {
        let rows = vec![
            row(
                "r-1",
                "job",
                "job m-1",
                "held at step 3: 1 need (p) · since 12:00Z",
            ),
            row(
                "r-2",
                "job",
                "job m-2",
                "held past 15 min at step 3: 1 need (p) · since 11:00Z",
            ),
        ];
        let s = stalls(&rows, &[], NOW);
        assert_eq!(s.len(), 1, "{s:?}");
        assert_eq!(s[0].key, "held:laptop/m-2");
        assert_eq!(s[0].to, None);
        assert!(s[0].clears.contains("foremain inchworm fix"));
    }

    #[test]
    fn a_stalled_recent_session_is_told_and_an_old_one_is_left_to_close_out() {
        let mut lane = row("aaaa1111-x", "claude-code", "lane-a", "");
        lane.holds = Some("branch track/a".into());
        let mut old = lane.clone();
        old.session_id = "bbbb2222-x".into();
        old.active = NOW - 2 * SESSION_RECENT_SECS;
        old.spoke = old.active;
        let s = stalls(&[lane, old], &[], NOW);
        assert_eq!(s.len(), 1, "{s:?}");
        assert_eq!(s[0].to.as_deref(), Some("session:aaaa1111-x"));
        assert!(s[0].what.contains("holds branch track/a"), "{}", s[0].what);
    }

    #[test]
    fn a_request_to_a_gone_session_tells_the_sender_and_one_unanswered_tells_the_recipient() {
        let mut guard = row("9999aaaa-live", "claude-code", "guard", "");
        guard.pid = Some(42);
        // Known only from its published summary: idle, no process, recent.
        let remote = row("cccc3333-remote", "claude-code", "coordinator", "");
        // A session that ended long ago; one no row names (eeee4444) is unknown.
        let mut ended = row("deadbeef-old", "claude-code", "old", "");
        ended.active = NOW - 2 * LIVE_RECENT_SECS;
        ended.spoke = ended.active;
        let rows = vec![guard, remote, ended];
        let m = msgs(vec![
            request("R1", "coord-1", "deadbeef", 600),
            request("R2", "coord-1", "9999aaaa", 3600),
            request("R3", "coord-1", "9999aaaa", 60),
            request("R4", "coord-1", "deadbeef", 30),
            request("R5", "coord-1", "cccc3333", 600),
            request("R6", "coord-1", "eeee4444", 7200),
        ]);
        let mut s = stalls(&rows, &m, NOW);
        s.sort_by(|a, b| a.key.cmp(&b.key));
        let keys: Vec<(&str, Option<&str>)> = s
            .iter()
            .map(|x| (x.key.as_str(), x.to.as_deref()))
            .collect();
        assert_eq!(
            keys,
            [
                ("request:R1", Some("session:coord-1")),
                ("request:R2", Some("session:9999aaaa")),
            ]
        );
        assert!(s[0].what.contains("not live"), "{}", s[0].what);
        assert!(
            s[1].clears.contains("foremain bus ack R2"),
            "{}",
            s[1].clears
        );
    }

    #[test]
    fn each_wait_gets_one_notice_then_one_more_after_the_bound_then_none() {
        let s = vec![Stall {
            key: "held:r/m".into(),
            what: "w".into(),
            to: None,
            clears: "c".into(),
        }];
        let mut sent = BTreeMap::new();
        let d = due(&s, &sent, NOW);
        assert_eq!(d.len(), 1);
        assert!(!d[0].1);
        assert_eq!(notice(d[0].0, d[0].1), "stalled: w. Clears it: c");
        sent = record(&sent, &s, &["held:r/m"], NOW);
        assert_eq!(due(&s, &sent, NOW + 60).len(), 0);
        let d = due(&s, &sent, NOW + REPEAT_SECS);
        assert!(d[0].1);
        assert!(notice(d[0].0, true).ends_with("(second and last notice)"));
        sent = record(&sent, &s, &["held:r/m"], NOW + REPEAT_SECS);
        assert_eq!(due(&s, &sent, NOW + 10 * REPEAT_SECS).len(), 0);
        // Cleared, it is forgotten; stalled again, it is told again.
        sent = record(&sent, &[], &[], NOW + 11 * REPEAT_SECS);
        assert_eq!(sent.len(), 0);
        assert_eq!(due(&s, &sent, NOW + 12 * REPEAT_SECS).len(), 1);
    }
}
