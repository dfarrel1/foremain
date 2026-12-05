//! What a removed team member held (design 39.5 C12).
//!
//! A removal stops new data reaching a party; what it already received
//! stays with it (14.5). [`held`] lists, from the team space's events on
//! this machine, what that was and what the party still holds that the team
//! must take over: its claims and its open asks.

use serde::Serialize;

use crate::ask_bus;
use crate::bus::Event;
use crate::claim;
use crate::team::Route;

/// What one removed party held, as this machine's team space records it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Held {
    /// The removed party.
    pub party: String,
    /// The handles its events carried.
    pub handles: Vec<String>,
    /// When this machine applied the removal (the directory's write time),
    /// when known: events after it did not reach the party from here.
    pub removed_at: Option<String>,
    /// Team-space events from other parties up to the removal: what the
    /// party could have received.
    pub received: Count,
    /// Team-space events the party sent that this machine holds.
    pub sent: Count,
    /// Subjects (`track:`, `issue:`, `lock:`) the party still holds, with
    /// their paths.
    pub claims: Vec<(String, Vec<String>)>,
    /// Open asks the party raised.
    pub asks_raised: Vec<String>,
    /// Open asks routed to one of the party's handles.
    pub asks_for_them: Vec<String>,
}

/// A number of events and the times of the first and last.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Count {
    /// How many.
    pub events: usize,
    /// The first one's `ts`.
    pub first: Option<String>,
    /// The last one's `ts`.
    pub last: Option<String>,
}

impl Count {
    fn add(&mut self, ts: &str) {
        self.events += 1;
        if self.first.as_deref().is_none_or(|f| ts < f) {
            self.first = Some(ts.to_owned());
        }
        if self.last.as_deref().is_none_or(|l| ts > l) {
            self.last = Some(ts.to_owned());
        }
    }
}

/// What `party` held, from the team space's `events`. `removed_at` (an
/// RFC 3339 time, as event `ts` is written) bounds what it could have
/// received; `None` counts every event from other parties.
pub fn held(party: &str, events: &[Event], removed_at: Option<&str>) -> Held {
    let mut handles: Vec<String> = Vec::new();
    let (mut received, mut sent) = (Count::default(), Count::default());
    for e in events {
        if e.party == party {
            sent.add(&e.ts);
            if !e.owner.is_empty() && !handles.contains(&e.owner) {
                handles.push(e.owner.clone());
            }
        } else if removed_at.is_none_or(|r| e.ts.as_str() <= r) {
            received.add(&e.ts);
        }
    }
    let claims = claim::fold(events)
        .into_iter()
        .filter_map(|(subject, h)| {
            let mine = h.holders.iter().find(|x| x.party == party)?;
            Some((subject, mine.claim.paths.clone()))
        })
        .collect();
    let (mut asks_raised, mut asks_for_them) = (Vec::new(), Vec::new());
    for (id, f) in ask_bus::fold(events) {
        if f.resolution.is_some() {
            continue;
        }
        if f.ask.party.as_deref() == Some(party) {
            asks_raised.push(id.clone());
        }
        if let Route::Person(h) = &f.ask.route
            && handles.contains(h)
        {
            asks_for_them.push(id);
        }
    }
    Held {
        party: party.to_owned(),
        handles,
        removed_at: removed_at.map(str::to_owned),
        received,
        sent,
        claims,
        asks_raised,
        asks_for_them,
    }
}

/// The report `foremain team status --removed` prints.
pub fn render(h: &Held, team: &str) -> String {
    let span = |c: &Count| match (&c.first, &c.last) {
        (Some(f), Some(l)) => format!(" ({f} to {l})"),
        _ => String::new(),
    };
    let mut out = format!(
        "{} ({}) is not in team {team}'s directory{}\n",
        h.party,
        if h.handles.is_empty() {
            "no handle seen".to_owned()
        } else {
            h.handles.join(", ")
        },
        h.removed_at.as_deref().map_or(String::new(), |r| format!(
            "; this machine applied that at {r}"
        ))
    );
    out.push_str(&format!(
        "  could have received: {} team-space event(s) from other parties{}\n",
        h.received.events,
        span(&h.received)
    ));
    out.push_str(&format!(
        "  sent: {} team-space event(s) this machine holds{}\n",
        h.sent.events,
        span(&h.sent)
    ));
    if h.claims.is_empty() {
        out.push_str("  claims still held: none\n");
    }
    for (s, paths) in &h.claims {
        out.push_str(&format!("  claim still held: {s}"));
        if !paths.is_empty() {
            out.push_str(&format!(" ({})", paths.join(", ")));
        }
        out.push('\n');
    }
    out.push_str(&format!(
        "  open asks they raised: {}\n  open asks routed to them: {}\n",
        list(&h.asks_raised),
        list(&h.asks_for_them)
    ));
    if !h.claims.is_empty() || !h.asks_for_them.is_empty() {
        out.push_str(
            "  next: release or take over each claim (foremain track pickup), and reroute each ask routed to them\n",
        );
    }
    out
}

fn list(v: &[String]) -> String {
    if v.is_empty() {
        "none".to_owned()
    } else {
        v.join(", ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(id: &str, ts: &str, party: &str, owner: &str, topic: &str, msg: &str) -> Event {
        serde_json::from_value(serde_json::json!({
            "v": 2, "id": id, "ts": ts, "level": "info", "topic": topic, "msg": msg,
            "ns": "shared/team-acme", "bus": "b", "owner": owner, "party": party,
            "session_id": "s"
        }))
        .unwrap()
    }

    #[test]
    fn counts_respect_the_removal_time_and_claims_follow_the_party() {
        let take = serde_json::json!({"schema": claim::SCHEMA, "subject": "track:x",
            "action": "take", "paths": ["crates/abusd"]})
        .to_string();
        let events = vec![
            ev(
                "01A",
                "2026-12-01T10:00:00Z",
                "party-a",
                "admin-a",
                "update",
                "hi",
            ),
            ev(
                "01B",
                "2026-12-01T11:00:00Z",
                "party-c",
                "teammate-c",
                "claim",
                &take,
            ),
            ev(
                "01C",
                "2026-12-02T10:00:00Z",
                "party-a",
                "admin-a",
                "update",
                "later",
            ),
        ];
        let h = held("party-c", &events, Some("2026-12-01T12:00:00Z"));
        assert_eq!(h.handles, vec!["teammate-c"]);
        assert_eq!(h.received.events, 1);
        assert_eq!(h.sent.events, 1);
        assert_eq!(
            h.claims,
            vec![("track:x".to_owned(), vec!["crates/abusd".to_owned()])]
        );
        let all = held("party-c", &events, None);
        assert_eq!(all.received.events, 2);
        assert!(render(&h, "acme").contains("claim still held: track:x (crates/abusd)"));
    }
}
