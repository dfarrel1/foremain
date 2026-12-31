//! Telling the one who can act (54.4): once when a wait passes its limit,
//! once when it has lasted twice its limit, once when it ends.
//!
//! No I/O: [`Deliver`] carries the news, and the [`Record`] remembers what
//! was told, so nothing is told twice and a failure is tried again.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::record::{Record, Span};
use super::{Kind, RECENT_SECS, Resolver, STEP_SECS, Wait};

/// What there is to tell of a wait, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Moment {
    /// It passed its limit.
    Limit,
    /// It has lasted twice its limit.
    Doubled,
    /// It ended.
    Ended,
}

/// Who is told.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum To {
    /// The lead, who looks and then orders.
    Lead,
    /// The keeper of a machine, who sees to its disk and its queue.
    Keeper(String),
    /// A session, by its id.
    Session(String),
    /// The one a result was laid out for.
    Named(String),
}

/// One thing to tell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct News {
    /// The wait's key.
    pub key: String,
    /// What happened.
    pub moment: Moment,
    /// The wait's kind.
    pub kind: Kind,
    /// The one that stands still.
    pub who: String,
    /// The machine or program it was read from.
    pub source: String,
    /// What it waits for; empty when it ended.
    pub on: String,
    /// How long it has lasted, or lasted, seconds.
    pub secs: i64,
}

/// Where telling somebody is connected.
pub trait Deliver {
    /// Tell `to` all of `news` at once. An error leaves all of it untold, so
    /// it is tried again on the next pass.
    fn tell(&mut self, to: &To, news: &[News]) -> Result<(), String>;
}

/// What a wait's telling should have come to by now; `None` within its limit.
pub fn moment(w: &Wait) -> Option<Moment> {
    let over = w.overdue?;
    let limit = match (w.deadline, w.since) {
        (Some(d), Some(s)) if d > s => d - s,
        _ => STEP_SECS,
    };
    Some(if over >= limit {
        Moment::Doubled
    } else {
        Moment::Limit
    })
}

fn address(w: &Wait) -> To {
    match (&w.kind, &w.resolver) {
        (Kind::Floor | Kind::Room, _) => To::Keeper(w.source.clone()),
        (Kind::Dead, Resolver::Session(id)) => To::Session(id.clone()),
        (Kind::Look, Resolver::Named(by)) => To::Named(by.clone()),
        _ => To::Lead,
    }
}

/// Who hears that a wait ended: a session whose usage limit is over, when it
/// still stands `idle`; else whoever was told of the wait.
fn address_of_end(s: &Span, idle: &BTreeSet<String>) -> Option<To> {
    if s.kind == Kind::Account
        && let Some(id) = s.session.as_ref().filter(|id| idle.contains(*id))
    {
        return Some(To::Session(id.clone()));
    }
    s.told.as_ref()?;
    Some(match (s.kind, &s.session, &s.by) {
        (Kind::Floor | Kind::Room, ..) => To::Keeper(s.source.clone()),
        (Kind::Dead, Some(id), _) => To::Session(id.clone()),
        (Kind::Look, _, Some(by)) => To::Named(by.clone()),
        _ => To::Lead,
    })
}

/// Tell what is due and not yet told, each addressee once with all that
/// concerns it, and mark it in the record. `idle` are the sessions that
/// stand still now. Returns what could not be told.
pub fn tell(
    record: &mut Record,
    seen: &[Wait],
    idle: &BTreeSet<String>,
    by: &mut dyn Deliver,
) -> Vec<String> {
    let now = record.at;
    let mut due: BTreeMap<To, Vec<News>> = BTreeMap::new();
    let mut later = Vec::new();
    for s in std::mem::take(&mut record.ending) {
        let end = s.to.unwrap_or(now);
        // Only its deadline changed, or nobody could be told for a day.
        let goes_on = record.open.get(&s.key).is_some_and(|o| o.from == s.from);
        if goes_on || now - end > RECENT_SECS {
            continue;
        }
        let Some(to) = address_of_end(&s, idle) else {
            continue;
        };
        // Free disk trembles about its floor: a wait is over when it stays so.
        if s.kind != Kind::Floor || now - end >= STEP_SECS {
            due.entry(to).or_default().push(News {
                key: s.key.clone(),
                moment: Moment::Ended,
                kind: s.kind,
                who: s.who.clone(),
                source: s.source.clone(),
                on: String::new(),
                secs: end - s.from,
            });
        }
        later.push(s);
    }
    record.ending = later;
    for w in seen {
        let Some(m) = moment(w) else { continue };
        let told = record.open.get(&w.key).and_then(|s| s.told);
        if told.is_some_and(|t| t >= m) {
            continue;
        }
        due.entry(address(w)).or_default().push(News {
            key: w.key.clone(),
            moment: m,
            kind: w.kind,
            who: w.who.clone(),
            source: w.source.clone(),
            on: w.on.clone(),
            secs: w.age.unwrap_or(0),
        });
    }
    let mut failed = Vec::new();
    for (to, news) in &due {
        if let Err(e) = by.tell(to, news) {
            failed.push(format!("{} for {to:?}: {e}", news.len()));
            continue;
        }
        for n in news {
            if n.moment == Moment::Ended {
                record.ending.retain(|s| s.key != n.key);
            } else if let Some(s) = record.open.get_mut(&n.key) {
                s.told = Some(n.moment);
            }
        }
    }
    failed
}
