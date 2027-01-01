//! What is kept of the waits between two passes (54.5): when each began and
//! ended, the deadline it was first given, and the longest one of each day.
//!
//! No I/O: the caller reads and writes the file a [`Record`] lies in.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::tell::Moment;
use super::{Kind, RECENT_SECS, Resolver, STEP_SECS, Wait};

const DAY: i64 = 86_400;
/// The version of the record's file.
pub const VERSION: u32 = 1;
/// The days the record keeps.
pub const DAYS_KEPT: i64 = 90;
/// The moved deadlines the record keeps.
const MOVED_KEPT: usize = 50;

/// A wait that is open or has ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Span {
    /// The wait's key.
    pub key: String,
    /// The one that stands still.
    pub who: String,
    /// The session that stands still, when it is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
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
    /// When a pass last saw it.
    pub seen: i64,
    /// A planned wait's deadline as it was first given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deadline: Option<i64>,
    /// The latest forecast that was reported for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forecast: Option<i64>,
    /// The one a result was laid out for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    /// What a `dead` wait stands for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause: Option<String>,
    /// What was told of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub told: Option<Moment>,
}

/// A planned wait whose forecast went later than what was last reported.
/// Its deadline stays the first one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Moved {
    /// The wait's key.
    pub key: String,
    /// The one that stands still.
    pub who: String,
    /// When the move was seen.
    pub at: i64,
    /// The deadline as first given.
    pub deadline: i64,
    /// The forecast reported before.
    pub from: i64,
    /// The forecast now.
    pub to: i64,
}

/// Kinds of wait with the source where a pass could not judge them.
pub type Doubt = BTreeSet<(Kind, String)>;

/// What a pass changed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Change {
    /// The waits that ended.
    pub ended: Vec<Span>,
    /// The forecasts that moved later.
    pub moved: Vec<Moved>,
}

/// How often one cause of a `dead` wait was told, over all its waits.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cause {
    /// Messages.
    pub told: u32,
    /// When the last one was.
    pub at: i64,
}

/// The longest unplanned wait of one day.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Longest {
    /// Its key.
    pub key: String,
    /// The one that stood still.
    pub who: String,
    /// Its age at the end of the day or when it ended, seconds.
    pub secs: i64,
}

/// The record, as it lies in its file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    /// [`VERSION`].
    pub schema_version: u32,
    /// When the last pass was.
    pub at: i64,
    /// The open waits by key.
    pub open: BTreeMap<String, Span>,
    /// The longest unplanned wait of each day (days since 1970, UTC).
    pub days: BTreeMap<i64, Longest>,
    /// The last forecasts that moved later, oldest first.
    pub moved: Vec<Moved>,
    /// Ended waits whose end is still to be told.
    #[serde(default)]
    pub ending: Vec<Span>,
    /// The causes told of, by the wait's key and what it stands for.
    #[serde(default)]
    pub causes: BTreeMap<String, Cause>,
    /// When a pass last told everything that was due; 0 for never.
    #[serde(default)]
    pub told_all: i64,
}

impl Default for Record {
    fn default() -> Self {
        Record {
            schema_version: VERSION,
            at: 0,
            open: BTreeMap::new(),
            days: BTreeMap::new(),
            moved: Vec::new(),
            ending: Vec::new(),
            causes: BTreeMap::new(),
            told_all: 0,
        }
    }
}

impl Record {
    /// Take in what one pass has `seen`, with the sources it could read and
    /// the kinds it could not judge at a source it did read.
    /// The waits get their starts and first deadlines from the record. A
    /// wait of a source that was not read, or of a kind in `doubt` there,
    /// stays open; after [`RECENT_SECS`] unseen it ends when it was last
    /// seen.
    pub fn pass(
        &mut self,
        seen: &mut [Wait],
        read: &BTreeSet<String>,
        doubt: &Doubt,
        now: i64,
    ) -> Change {
        // A disk under its floor again so soon was never out of the wait.
        for w in seen.iter().filter(|w| w.kind == Kind::Floor) {
            let back = |s: &Span| s.key == w.key && s.to.is_some_and(|t| now - t < STEP_SECS);
            if let Some(i) = self.ending.iter().position(back) {
                let s = self.ending.swap_remove(i);
                self.open.insert(s.key.clone(), Span { to: None, ..s });
            }
        }
        let unread = self
            .open
            .values()
            .filter(|s| now - s.seen <= RECENT_SECS)
            .map(|s| (s.kind, s.source.clone()))
            .filter(|k| !read.contains(&k.1) || doubt.contains(k))
            .collect();
        let change = keep(&mut self.open, seen, &unread, now);
        super::sort(seen);
        self.ending.extend(change.ended.iter().cloned());
        self.at = now;
        let spans: Vec<Span> = change
            .ended
            .iter()
            .chain(self.open.values())
            .cloned()
            .collect();
        for (d, (secs, key)) in longest_per_day(&spans, now) {
            if self.days.get(&d).is_some_and(|l| l.secs >= secs) {
                continue;
            }
            let who = spans
                .iter()
                .find(|s| s.key == key)
                .map_or_else(String::new, |s| s.who.clone());
            self.days.insert(d, Longest { key, who, secs });
        }
        let first = now.div_euclid(DAY) - DAYS_KEPT;
        self.days.retain(|d, _| *d > first);
        self.causes.retain(|_, c| now - c.at < DAYS_KEPT * DAY);
        self.moved.extend(change.moved.iter().cloned());
        let over = self.moved.len().saturating_sub(MOVED_KEPT);
        self.moved.drain(..over);
        change
    }

    /// The sessions with an open wait, by id.
    pub fn waiting(&self) -> BTreeSet<String> {
        let ids = self.open.values().filter_map(|s| s.session.clone());
        ids.collect()
    }

    /// Today's longest unplanned wait.
    pub fn today(&self) -> Option<&Longest> {
        self.days.get(&self.at.div_euclid(DAY))
    }
}

/// Compare what is seen now with the waits that were `open`. A wait without
/// a start gets the time it was first seen, and a planned one the deadline
/// it was first given. A wait whose kind and source are in `unread` stays
/// open: not seen is not ended.
pub fn keep(
    open: &mut BTreeMap<String, Span>,
    seen: &mut [Wait],
    unread: &Doubt,
    now: i64,
) -> Change {
    let mut out = Change::default();
    let mut next = BTreeMap::new();
    for w in seen.iter_mut() {
        let mut before = open.remove(&w.key);
        // A session that stirs has not ended what it waits for in vain.
        let same_cause = |b: &&Span| w.cause.is_some() && b.cause == w.cause;
        let from = before
            .as_ref()
            .filter(same_cause)
            .map(|b| b.from)
            .or(w.since)
            .or(before.as_ref().map(|b| b.from))
            .unwrap_or(now);
        // It ended and began again, or what was planned no longer is.
        if let Some(mut b) =
            before.take_if(|b| b.from != from || b.planned != w.planned || b.cause != w.cause)
        {
            b.to = Some(if b.from == from {
                now
            } else {
                from.clamp(b.from, now)
            });
            out.ended.push(b);
        }
        let mut span = Span {
            key: w.key.clone(),
            who: w.who.clone(),
            session: w.session.clone(),
            kind: w.kind,
            source: w.source.clone(),
            planned: w.planned,
            from,
            to: None,
            seen: now,
            deadline: None,
            forecast: None,
            by: match &w.resolver {
                Resolver::Named(by) if w.kind == Kind::Look => Some(by.clone()),
                _ => None,
            },
            cause: w.cause.clone(),
            told: before.as_ref().and_then(|b| b.told),
        };
        if w.planned {
            let given = w.deadline;
            span.deadline = before.as_ref().and_then(|b| b.deadline).or(given);
            span.forecast = before.as_ref().and_then(|b| b.forecast).or(given);
            if let (Some(deadline), Some(was), Some(to)) = (span.deadline, span.forecast, given)
                && to - was >= STEP_SECS
            {
                out.moved.push(Moved {
                    key: w.key.clone(),
                    who: w.who.clone(),
                    at: now,
                    deadline,
                    from: was,
                    to,
                });
                span.forecast = Some(to);
            }
            w.deadline = span.deadline;
        }
        w.since = Some(from);
        w.clock(now);
        next.insert(w.key.clone(), span);
    }
    for (k, mut b) in std::mem::take(open) {
        if unread.contains(&(b.kind, b.source.clone())) {
            next.insert(k, b);
        } else {
            // Unseen for long: it ended at the latest reading there is.
            b.to = Some(if now - b.seen > RECENT_SECS {
                b.seen
            } else {
                now
            });
            out.ended.push(b);
        }
    }
    *open = next;
    out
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
