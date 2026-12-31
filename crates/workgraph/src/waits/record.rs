//! When waits began and ended, and the longest one of each day (54.5).

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::{Kind, Wait};

const DAY: i64 = 86_400;

/// A wait that is open or has ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Span {
    /// The wait's key.
    pub key: String,
    /// Its kind.
    pub kind: Kind,
    /// The machine or program it was read from.
    pub source: String,
    /// Whether it was planned.
    pub planned: bool,
    /// When it began, or was first seen when one reading cannot tell.
    pub from: i64,
    /// When it was found ended; `None` while it is open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<i64>,
}

/// Compare what is seen now with the waits that were `open`. A wait without
/// a start gets the time it was first seen. Returns those that ended. A wait
/// whose source is in `unread` stays open: not seen is not ended.
pub fn keep(
    open: &mut BTreeMap<String, Span>,
    seen: &mut [Wait],
    unread: &BTreeSet<String>,
    now: i64,
) -> Vec<Span> {
    let mut ended = Vec::new();
    let mut next = BTreeMap::new();
    for w in seen.iter_mut() {
        let before = open.remove(&w.key);
        let from = w.since.or(before.as_ref().map(|b| b.from)).unwrap_or(now);
        // It ended and began again, or what was planned no longer is.
        if let Some(mut b) = before
            && (b.from != from || b.planned != w.planned)
        {
            b.to = Some(if b.from == from {
                now
            } else {
                from.clamp(b.from, now)
            });
            ended.push(b);
        }
        w.since = Some(from);
        w.clock(now);
        next.insert(
            w.key.clone(),
            Span {
                key: w.key.clone(),
                kind: w.kind,
                source: w.source.clone(),
                planned: w.planned,
                from,
                to: None,
            },
        );
    }
    for (k, mut b) in std::mem::take(open) {
        if unread.contains(&b.source) {
            next.insert(k, b);
        } else {
            b.to = Some(now);
            ended.push(b);
        }
    }
    *open = next;
    ended
}

/// The longest unplanned wait of each day (days since 1970, UTC): its age at
/// the end of that day, or when it ended, and its key. A wait over midnight
/// counts on both days.
pub fn longest_per_day(spans: &[Span], now: i64) -> BTreeMap<i64, (i64, String)> {
    let mut out: BTreeMap<i64, (i64, String)> = BTreeMap::new();
    for s in spans.iter().filter(|s| !s.planned) {
        let to = s.to.unwrap_or(now).min(now);
        if to < s.from {
            continue;
        }
        for d in s.from.div_euclid(DAY)..=to.div_euclid(DAY) {
            let age = to.min((d + 1) * DAY) - s.from;
            let best = out.entry(d).or_insert((-1, String::new()));
            if age > best.0 {
                *best = (age, s.key.clone());
            }
        }
    }
    out
}
