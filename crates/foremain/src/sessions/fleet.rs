//! Fleet liveness (design 27.8): each computer posts a heartbeat to the
//! sessions bus with every `sessions publish`, and `top` marks a computer
//! severed when nothing has been heard from it for `sessions.severed_after`.
//! A severed computer's last published rows stay on the screen, labelled as
//! a frozen snapshot with their age, instead of dropping out.

use std::collections::BTreeMap;

use foremain_core::session_view;
use serde::{Deserialize, Serialize};

/// The bus topic heartbeats are posted under.
pub const TOPIC: &str = "heartbeat";

/// How long a computer may go unheard before it is severed when
/// `sessions.severed_after` is unset: three publish intervals of 5 minutes.
pub const SEVERED_AFTER_SECS: i64 = 15 * 60;

/// One heartbeat: the computer, when it was sent, and how many sessions it
/// published with it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Heartbeat {
    /// Always `fleet.heartbeat.v1`.
    pub schema: String,
    /// The computer that sent it.
    pub machine: String,
    /// Unix seconds when it was sent.
    pub at: i64,
    /// Sessions the computer had when it sent it.
    pub sessions: usize,
}

impl Heartbeat {
    /// A heartbeat from `machine` at `at` with `sessions` sessions.
    pub fn new(machine: &str, at: i64, sessions: usize) -> Heartbeat {
        Heartbeat {
            schema: "fleet.heartbeat.v1".into(),
            machine: machine.to_owned(),
            at,
            sessions,
        }
    }
}

/// Whether `top` can treat a computer's rows as current.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Liveness {
    /// Heard from within the threshold; `last` is when.
    Live {
        /// Unix seconds of the last heartbeat or successful read.
        last: i64,
    },
    /// Not heard from within the threshold; its rows are a frozen snapshot.
    Severed {
        /// Unix seconds of the last heartbeat or successful read.
        last: i64,
    },
    /// Configured, but never heard from.
    Unheard,
}

/// The liveness of a computer last heard at `last` (`None`: never), at
/// `now`, with `after` seconds of silence allowed.
pub fn liveness(last: Option<i64>, now: i64, after: i64) -> Liveness {
    match last {
        None => Liveness::Unheard,
        Some(t) if now - t > after => Liveness::Severed { last: t },
        Some(t) => Liveness::Live { last: t },
    }
}

/// The label a severed computer's chip and rows carry.
pub fn frozen_label(now: i64, last: i64) -> String {
    format!("frozen snapshot, {} old", session_view::ago(now, last))
}

/// What the bus says about other computers: the newest heartbeat per
/// computer, and the newest summary per session with when it was posted.
#[derive(Debug, Default)]
pub struct Heard {
    /// Newest heartbeat time per computer.
    pub beats: BTreeMap<String, i64>,
    /// Newest summary per (computer, session), with its posting time.
    pub sessions: BTreeMap<(String, String), (i64, session_view::Row)>,
}

impl Heard {
    /// Note a heartbeat posted at `at` by `machine`.
    pub fn beat(&mut self, machine: &str, at: i64) {
        let e = self.beats.entry(machine.to_owned()).or_insert(at);
        *e = (*e).max(at);
    }

    /// Note a session row posted at `at`.
    pub fn session(&mut self, at: i64, row: session_view::Row) {
        let key = (row.machine.clone(), row.session_id.clone());
        match self.sessions.get(&key) {
            Some((t, _)) if *t > at => {}
            _ => {
                self.sessions.insert(key, (at, row));
            }
        }
    }

    /// The rows to show: a live computer's sessions posted in the last
    /// `window` seconds; a severed computer's last published sessions,
    /// however old, since they are what it was doing when it went quiet. A
    /// computer that never sent a heartbeat (an older foremain) keeps the
    /// window.
    pub fn rows(self, now: i64, window: i64, after: i64) -> Vec<session_view::Row> {
        let beats = self.beats;
        self.sessions
            .into_values()
            .filter(|(at, r)| {
                let severed = matches!(
                    beats
                        .get(&r.machine)
                        .map(|b| liveness(Some(*b), now, after)),
                    Some(Liveness::Severed { .. })
                );
                severed || now - at <= window
            })
            .map(|(_, r)| r)
            .collect()
    }
}

/// Every computer's liveness: `me` is live; each other computer in
/// `fleet` or heard on the bus is judged by the later of its last
/// heartbeat and its last successful direct read in `read_at` (0: none).
pub fn judge(
    me: &str,
    fleet: &[String],
    beats: &BTreeMap<String, i64>,
    read_at: &BTreeMap<String, i64>,
    now: i64,
    after: i64,
) -> BTreeMap<String, Liveness> {
    let mut out = BTreeMap::new();
    let names = fleet
        .iter()
        .chain(beats.keys())
        .chain(read_at.keys())
        .filter(|m| m.as_str() != me);
    for m in names {
        let last = [beats.get(m), read_at.get(m)]
            .into_iter()
            .flatten()
            .copied()
            .filter(|t| *t > 0)
            .max();
        out.insert(m.clone(), liveness(last, now, after));
    }
    out.insert(me.to_owned(), Liveness::Live { last: now });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;
    const AFTER: i64 = SEVERED_AFTER_SECS;

    fn row(machine: &str, id: &str) -> session_view::Row {
        serde_json::from_value(serde_json::json!({
            "machine": machine, "harness": "codex", "session_id": id, "label": id,
            "state": "working", "named": true, "cwd": "", "repo": null, "active": 0,
            "spoke": 0, "last_prompt": "", "last_said": "", "pid": null, "cpu": 0.0,
            "rss": 0, "waiting_for": null, "account": null, "tab": null, "note": null,
        }))
        .unwrap()
    }

    #[test]
    fn a_computer_is_severed_once_silent_past_the_threshold() {
        assert_eq!(liveness(None, NOW, AFTER), Liveness::Unheard);
        assert_eq!(
            liveness(Some(NOW - AFTER), NOW, AFTER),
            Liveness::Live { last: NOW - AFTER }
        );
        assert_eq!(
            liveness(Some(NOW - AFTER - 1), NOW, AFTER),
            Liveness::Severed {
                last: NOW - AFTER - 1
            }
        );
    }

    #[test]
    fn every_fleet_computer_is_judged_and_one_heard_only_on_the_bus_joins() {
        let fleet = vec!["buildbox".to_owned(), "spare".to_owned()];
        let beats = BTreeMap::from([
            ("buildbox".to_owned(), NOW - 24 * 3600),
            ("cloudbox".to_owned(), NOW - 60),
        ]);
        // A direct read of buildbox an hour ago is newer than its heartbeat.
        let read_at = BTreeMap::from([("buildbox".to_owned(), NOW - 3600)]);
        let j = judge("laptop", &fleet, &beats, &read_at, NOW, AFTER);
        assert_eq!(j["laptop"], Liveness::Live { last: NOW });
        assert_eq!(j["buildbox"], Liveness::Severed { last: NOW - 3600 });
        assert_eq!(j["cloudbox"], Liveness::Live { last: NOW - 60 });
        assert_eq!(j["spare"], Liveness::Unheard);
        assert_eq!(j.len(), 4);
    }

    #[test]
    fn a_severed_computer_keeps_its_last_rows_and_a_live_one_drops_old_ones() {
        let window = 40 * 60;
        let mut h = Heard::default();
        // buildbox went quiet a day ago, with two sessions running.
        h.beat("buildbox", NOW - 24 * 3600);
        h.session(NOW - 24 * 3600 - 30, row("buildbox", "b1"));
        h.session(NOW - 24 * 3600, row("buildbox", "b2"));
        // cloudbox is live; its b-old summary is from before the window.
        h.beat("cloudbox", NOW - 60);
        h.session(NOW - 2 * 3600, row("cloudbox", "c-old"));
        h.session(NOW - 120, row("cloudbox", "c1"));
        // olderbox sends no heartbeat (an older foremain): the window holds.
        h.session(NOW - 2 * 3600, row("olderbox", "o-old"));
        let mut ids: Vec<String> = h
            .rows(NOW, window, AFTER)
            .into_iter()
            .map(|r| r.session_id)
            .collect();
        ids.sort();
        assert_eq!(ids, ["b1", "b2", "c1"]);
    }

    #[test]
    fn the_newest_summary_of_a_session_wins() {
        let mut h = Heard::default();
        let mut newer = row("cloudbox", "c1");
        newer.label = "newer".into();
        h.session(NOW - 10, newer);
        h.session(NOW - 20, row("cloudbox", "c1"));
        h.beat("cloudbox", NOW - 5);
        let rows = h.rows(NOW, 40 * 60, AFTER);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].label, "newer");
    }

    #[test]
    fn the_frozen_label_names_the_age() {
        assert_eq!(
            frozen_label(NOW, NOW - 3 * 3600 - 600),
            format!(
                "frozen snapshot, {} old",
                session_view::ago(NOW, NOW - 3 * 3600 - 600)
            )
        );
        assert!(frozen_label(NOW, NOW - 3 * 3600).starts_with("frozen snapshot, 3h"));
    }

    #[test]
    fn a_heartbeat_names_its_schema() {
        let v = serde_json::to_value(Heartbeat::new("laptop", NOW, 3)).unwrap();
        assert_eq!(v["schema"], "fleet.heartbeat.v1");
        assert_eq!(v["machine"], "laptop");
        assert_eq!(v["sessions"], 3);
    }
}
