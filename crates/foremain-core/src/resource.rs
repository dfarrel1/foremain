//! Resources a machine hands out by promise (design 52.10): what a piece of
//! work needs, what is read of a machine, the promises that stand, the order
//! of the line of those who wait, and the decision who may start.
//!
//! Nothing here reads a machine, holds a lock or looks at a clock: the caller
//! gathers a [`Reading`] per kind and passes the time. No rule here names one
//! kind; a kind is handed out once something implements [`Resource`] for it.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// How long the first in line that does not fit lets smaller ones pass.
/// After this it holds whatever comes free until it fits.
pub const PASS_SECS: i64 = 15 * 60;

/// A kind of resource. Amounts of a kind are whole units: bytes for disk and
/// memory, thousandths of a core for the processor, one for an account's
/// session.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    /// Room on a file system.
    Disk,
    /// Memory.
    Memory,
    /// Processor time.
    Processor,
    /// Sessions of an account.
    Account,
}

impl Kind {
    /// The word shown and written.
    pub fn word(self) -> &'static str {
        match self {
            Kind::Disk => "disk",
            Kind::Memory => "memory",
            Kind::Processor => "processor",
            Kind::Account => "account",
        }
    }
}

/// What a piece of work needs: an amount of each kind it names. A kind it
/// does not name it does not need.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Need(pub BTreeMap<Kind, u64>);

impl Need {
    /// A need of one kind.
    pub fn of(kind: Kind, amount: u64) -> Self {
        Self(BTreeMap::from([(kind, amount)]))
    }

    /// The amount of `kind` needed; 0 for a kind not named.
    pub fn amount(&self, kind: Kind) -> u64 {
        self.0.get(&kind).copied().unwrap_or(0)
    }
}

/// How much of a promise is in use, as far as it could be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", tag = "read", content = "amount")]
pub enum Use {
    /// Read whole.
    Known(u64),
    /// Read in part before the time ran out: at least this much.
    AtLeast(u64),
    /// Could not be read at all.
    Unknown,
}

/// One promise that stands: somebody was promised `amount` and may still
/// take what it has not used.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Claim {
    /// The promise's name: the lease, the job.
    pub id: String,
    /// What was promised.
    pub amount: u64,
    /// What it uses now.
    pub used: Use,
    /// Its holder may still take more. False once its end has come and
    /// nothing of it runs.
    pub writes: bool,
}

impl Claim {
    /// What it may still take: the promise less its use, never under zero.
    /// A part read counts as the least it uses, so what is left is never
    /// counted short. `None` when its use could not be read.
    pub fn still_to_take(&self) -> Option<u64> {
        if !self.writes {
            return Some(0);
        }
        match self.used {
            Use::Known(u) | Use::AtLeast(u) => Some(self.amount.saturating_sub(u)),
            Use::Unknown => None,
        }
    }
}

/// What was read of one kind on a machine at one moment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reading {
    /// Its kind.
    pub kind: Kind,
    /// Free now; an error when it could not be read.
    pub free: Result<u64, String>,
    /// The promises that stand.
    pub claims: Vec<Claim>,
    /// Promises that could not be read at all, with why. Each stops grants.
    pub unread: Vec<String>,
}

impl Reading {
    /// What can be promised now: free, less what the promises may still
    /// take, less `limit`, the part that is never promised. An error names
    /// what stops every grant of this kind.
    pub fn room(&self, limit: u64) -> Result<u64, String> {
        if let Some(u) = self.unread.first() {
            return Err(format!("a promise cannot be read: {u}"));
        }
        let free = self.free.clone()?;
        let mut left = free.saturating_sub(limit);
        for c in &self.claims {
            let more = c
                .still_to_take()
                .ok_or_else(|| format!("the use of {} cannot be read", c.id))?;
            left = left.saturating_sub(more);
        }
        Ok(left)
    }

    /// The same reading with the lower of its free amount and `other`'s, so
    /// that room given back between two readings is not promised twice.
    #[must_use]
    pub fn lower(mut self, other: &Result<u64, String>) -> Self {
        self.free = match (&self.free, other) {
            (Ok(a), Ok(b)) => Ok((*a).min(*b)),
            (Err(e), _) | (_, Err(e)) => Err(e.clone()),
        };
        self
    }
}

/// A process that waits, named so that another with the same pid is not
/// taken for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Process {
    /// Process id.
    pub pid: i64,
    /// Its start, in clock ticks since boot.
    pub start: u64,
    /// The boot it runs in.
    pub boot: String,
}

/// One who waits in the line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// The promise it waits for; unique in the line.
    pub id: String,
    /// Who waits, as shown.
    pub who: String,
    /// What it needs.
    pub need: Need,
    /// Since when it waits, seconds since the epoch.
    pub since: i64,
    /// The process that waits; its end takes it out of the line.
    pub process: Process,
    /// Why it waits, from the last decision.
    #[serde(default)]
    pub why: String,
}

/// The order of the line: oldest first, then by name.
pub fn order(line: &mut [Entry]) {
    line.sort_by(|a, b| a.since.cmp(&b.since).then_with(|| a.id.cmp(&b.id)));
}

/// What one in line may do now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// It fits: its room is set aside for it, and it may take its promise.
    Grant,
    /// It waits; the reason says for what.
    Wait(Reason),
}

/// Why one in line waits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reason {
    /// Too little is left of a kind after those before it.
    Short {
        /// The kind.
        kind: Kind,
        /// What it needs.
        need: u64,
        /// What is left for it.
        left: u64,
    },
    /// One before it has waited past [`PASS_SECS`] and holds what comes free.
    Behind {
        /// The one it waits behind.
        id: String,
        /// The kind held.
        kind: Kind,
    },
    /// Nothing of a kind can be promised until this is read.
    Stopped {
        /// The kind.
        kind: Kind,
        /// What could not be read.
        why: String,
    },
    /// It needs more of a kind than this machine can ever promise.
    Never {
        /// The kind.
        kind: Kind,
        /// What it needs.
        need: u64,
        /// The most of the kind that can ever be promised here.
        most: u64,
    },
    /// It needs a kind nothing on this machine hands out.
    NoSuchKind(Kind),
}

impl std::fmt::Display for Reason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Reason::Short { kind, need, left } => {
                write!(f, "needs {need} of {}, {left} is left", kind.word())
            }
            Reason::Behind { id, kind } => {
                write!(
                    f,
                    "waits behind {id}, which holds the {} that comes free",
                    kind.word()
                )
            }
            Reason::Stopped { kind, why } => write!(f, "no {} is promised: {why}", kind.word()),
            Reason::Never { kind, need, most } => write!(
                f,
                "needs {need} of {}, and the most ever promised here is {most}",
                kind.word()
            ),
            Reason::NoSuchKind(kind) => write!(f, "no {} is handed out here", kind.word()),
        }
    }
}

/// What can be promised of one kind when the line is decided.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Room {
    /// What can be promised now ([`Reading::room`]); an error stops every
    /// grant of the kind.
    pub now: Result<u64, String>,
    /// The most that can ever be promised ([`Resource::most`]), when known.
    pub most: Option<u64>,
}

/// What is left of one kind while the line is walked.
enum Left {
    Room(u64),
    Held(String),
    Stopped(String),
}

/// The decision for the whole line at `now`, one verdict per entry in the
/// order of [`order`]. Walking oldest first, an entry that fits has its room
/// set aside; one that does not fit lets later ones pass until it has waited
/// [`PASS_SECS`], and from then on holds every kind it needs, so that what
/// comes free goes to it. It holds nothing while a kind it needs cannot be
/// read, is not handed out, or can never give as much as it needs.
pub fn decide(line: &[Entry], room: &BTreeMap<Kind, Room>, now: i64) -> Vec<(String, Verdict)> {
    let mut left: BTreeMap<Kind, Left> = room
        .iter()
        .map(|(k, r)| {
            let l = match &r.now {
                Ok(n) => Left::Room(*n),
                Err(e) => Left::Stopped(e.clone()),
            };
            (*k, l)
        })
        .collect();
    let mut sorted = line.to_vec();
    order(&mut sorted);
    let mut out = Vec::with_capacity(sorted.len());
    for e in &sorted {
        let needs = || e.need.0.iter().filter(|(_, n)| **n > 0);
        let never = needs().find_map(|(&kind, &need)| {
            let most = room.get(&kind)?.most?;
            (need > most).then_some(Reason::Never { kind, need, most })
        });
        let why = never.or_else(|| {
            needs().find_map(|(&kind, &need)| match left.get(&kind) {
                None => Some(Reason::NoSuchKind(kind)),
                Some(Left::Room(n)) if *n >= need => None,
                Some(Left::Room(n)) => Some(Reason::Short {
                    kind,
                    need,
                    left: *n,
                }),
                Some(Left::Held(id)) => Some(Reason::Behind {
                    id: id.clone(),
                    kind,
                }),
                Some(Left::Stopped(w)) => Some(Reason::Stopped {
                    kind,
                    why: w.clone(),
                }),
            })
        });
        let Some(r) = why else {
            for (kind, need) in &e.need.0 {
                if let Some(Left::Room(n)) = left.get_mut(kind) {
                    *n -= need;
                }
            }
            out.push((e.id.clone(), Verdict::Grant));
            continue;
        };
        // Only one that could fit once enough comes free holds: every kind
        // it needs is read and handed out, and none is short for ever.
        let could_fit = matches!(r, Reason::Short { .. } | Reason::Behind { .. })
            && needs().all(|(k, _)| matches!(left.get(k), Some(Left::Room(_) | Left::Held(_))));
        if now - e.since >= PASS_SECS && could_fit {
            for kind in e.need.0.keys() {
                if let Some(l @ Left::Room(_)) = left.get_mut(kind) {
                    *l = Left::Held(e.id.clone());
                }
            }
        }
        out.push((e.id.clone(), Verdict::Wait(r)));
    }
    out
}

/// What a machine hands out of one kind. The line, the grant and the order
/// above use only this; a second kind is a second implementation.
pub trait Resource {
    /// Read the kind on this machine. Called twice for one decision: first
    /// with `before` empty, outside the line's lock, when slow readings are
    /// allowed; then under the lock with the first reading, when only what
    /// is quick is read again and the lower free amount of the two is kept.
    fn measure(&self, before: Option<&Reading>) -> Reading;

    /// The part of the kind that is never promised.
    fn limit(&self) -> u64;

    /// The most of the kind that can ever be promised here: all this machine
    /// has of it, less [`Resource::limit`]. A need over it is refused at
    /// once. An error when it cannot be read.
    fn most(&self) -> Result<u64, String>;

    /// Write the promise of a granted entry, under the line's lock.
    fn promise(&self, granted: &Entry) -> Result<(), String>;

    /// End a promise written by [`Resource::promise`] that will not be used.
    fn take_back(&self, id: &str) -> Result<(), String>;
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: i64 = 1_000_000;

    fn entry(id: &str, since: i64, need: &[(Kind, u64)]) -> Entry {
        Entry {
            id: id.into(),
            who: format!("job {id}"),
            need: Need(need.iter().copied().collect()),
            since,
            process: Process {
                pid: 1,
                start: 1,
                boot: "b".into(),
            },
            why: String::new(),
        }
    }

    fn room(now: Result<u64, String>, most: Option<u64>) -> Room {
        Room { now, most }
    }

    fn disk(n: u64) -> BTreeMap<Kind, Room> {
        BTreeMap::from([(Kind::Disk, room(Ok(n), None))])
    }

    fn granted(v: &[(String, Verdict)]) -> Vec<&str> {
        v.iter()
            .filter(|(_, v)| *v == Verdict::Grant)
            .map(|(id, _)| id.as_str())
            .collect()
    }

    #[test]
    fn the_decision_for_each_line() {
        // What, the line, the room, the time, and who is granted.
        type Case = (&'static str, Vec<Entry>, u64, i64, Vec<&'static str>);
        let d = Kind::Disk;
        let cases: Vec<Case> = vec![
            ("nobody waits", vec![], 10, T0, vec![]),
            (
                "each that fits reserves its room",
                vec![
                    entry("a", T0, &[(d, 4)]),
                    entry("b", T0 + 1, &[(d, 4)]),
                    entry("c", T0 + 2, &[(d, 4)]),
                ],
                10,
                T0 + 5,
                vec!["a", "b"],
            ),
            (
                "a smaller one passes a large one that has waited less than the pass time",
                vec![
                    entry("big", T0, &[(d, 50)]),
                    entry("small", T0 + 1, &[(d, 3)]),
                ],
                10,
                T0 + PASS_SECS - 1,
                vec!["small"],
            ),
            (
                "after the pass time the large one holds what comes free",
                vec![
                    entry("big", T0, &[(d, 50)]),
                    entry("small", T0 + 1, &[(d, 3)]),
                ],
                10,
                T0 + PASS_SECS,
                vec![],
            ),
            (
                "an older one that fits still goes before the one that holds",
                vec![
                    entry("old", T0 - 1, &[(d, 3)]),
                    entry("big", T0, &[(d, 50)]),
                    entry("small", T0 + 1, &[(d, 3)]),
                ],
                10,
                T0 + PASS_SECS,
                vec!["old"],
            ),
            (
                "a need of zero always fits",
                vec![entry("z", T0, &[(d, 0)])],
                0,
                T0,
                vec!["z"],
            ),
            (
                "exactly what is left fits",
                vec![entry("a", T0, &[(d, 10)])],
                10,
                T0,
                vec!["a"],
            ),
            (
                "a kind nothing hands out never fits and holds nothing",
                vec![
                    entry("m", T0, &[(Kind::Memory, 1)]),
                    entry("a", T0 + 1, &[(d, 1)]),
                ],
                10,
                T0 + PASS_SECS,
                vec!["a"],
            ),
            (
                "the same since is ordered by name",
                vec![entry("b", T0, &[(d, 6)]), entry("a", T0, &[(d, 6)])],
                10,
                T0,
                vec!["a"],
            ),
        ];
        for (what, line, room, now, want) in cases {
            let v = decide(&line, &disk(room), now);
            assert_eq!(granted(&v), want, "{what}");
            assert_eq!(v.len(), line.len(), "{what}: one verdict each");
        }
    }

    #[test]
    fn the_reasons_say_what_is_missing() {
        let d = Kind::Disk;
        let line = vec![
            entry("big", T0, &[(d, 50)]),
            entry("small", T0 + 1, &[(d, 30)]),
        ];
        let v = decide(&line, &disk(10), T0 + PASS_SECS);
        assert_eq!(
            v[0].1,
            Verdict::Wait(Reason::Short {
                kind: d,
                need: 50,
                left: 10
            })
        );
        assert_eq!(
            v[1].1,
            Verdict::Wait(Reason::Behind {
                id: "big".into(),
                kind: d
            })
        );
        let stopped = BTreeMap::from([(d, room(Err("x cannot be read".to_owned()), None))]);
        let v = decide(&line[1..], &stopped, T0);
        assert!(
            matches!(&v[0].1, Verdict::Wait(Reason::Stopped { why, .. }) if why == "x cannot be read")
        );
        assert_eq!(
            Reason::Short {
                kind: d,
                need: 5,
                left: 2
            }
            .to_string(),
            "needs 5 of disk, 2 is left"
        );
    }

    #[test]
    fn a_need_of_two_kinds_fits_only_when_both_do() {
        let (d, m) = (Kind::Disk, Kind::Memory);
        let room = BTreeMap::from([(d, room(Ok(10), None)), (m, room(Ok(2), None))]);
        let line = vec![
            entry("a", T0, &[(d, 5), (m, 3)]),
            entry("b", T0 + 1, &[(d, 8), (m, 1)]),
        ];
        assert_eq!(granted(&decide(&line, &room, T0)), vec!["b"]);
        // Past its pass time `a` holds both kinds, not only the short one.
        assert_eq!(
            granted(&decide(&line, &room, T0 + PASS_SECS)),
            Vec::<&str>::new()
        );
    }

    #[test]
    fn room_is_free_less_what_promises_may_still_take_less_the_limit() {
        let claim = |id: &str, amount, used, writes| Claim {
            id: id.into(),
            amount,
            used,
            writes,
        };
        let r = Reading {
            kind: Kind::Disk,
            free: Ok(100),
            claims: vec![
                claim("a", 30, Use::Known(10), true),
                claim("b", 30, Use::AtLeast(25), true),
                claim("c", 30, Use::Unknown, false),
                claim("d", 5, Use::Known(9), true),
            ],
            unread: vec![],
        };
        assert_eq!(r.room(20), Ok(100 - 20 - 20 - 5));
        assert_eq!(r.room(1000), Ok(0), "never under zero");
        let mut stop = r.clone();
        stop.claims.push(claim("e", 1, Use::Unknown, true));
        assert_eq!(stop.room(0), Err("the use of e cannot be read".into()));
        let mut bad = r.clone();
        bad.unread.push("leases/x.json: not a whole lease".into());
        assert!(bad.room(0).unwrap_err().contains("leases/x.json"));
        assert_eq!(r.clone().lower(&Ok(60)).free, Ok(60));
        assert_eq!(r.clone().lower(&Ok(600)).free, Ok(100));
        assert!(r.lower(&Err("gone".into())).free.is_err());
    }

    #[test]
    fn a_need_over_the_most_ever_promised_never_holds() {
        let d = Kind::Disk;
        let line = vec![
            entry("huge", T0, &[(d, 500)]),
            entry("small", T0 + 1, &[(d, 3)]),
        ];
        let room_of = BTreeMap::from([(d, room(Ok(10), Some(100)))]);
        // 16 minutes on, the impossible one has waited past the pass time.
        let v = decide(&line, &room_of, T0 + 16 * 60);
        assert_eq!(
            v[0].1,
            Verdict::Wait(Reason::Never {
                kind: d,
                need: 500,
                most: 100
            })
        );
        assert_eq!(granted(&v), vec!["small"]);
        // Exactly the most is a need that can be met: it waits and holds.
        let line = vec![
            entry("all", T0, &[(d, 100)]),
            entry("small", T0 + 1, &[(d, 3)]),
        ];
        assert_eq!(
            granted(&decide(&line, &room_of, T0 + 16 * 60)),
            Vec::<&str>::new()
        );
    }

    #[test]
    fn one_that_waits_for_a_reading_holds_no_other_kind() {
        let (d, m) = (Kind::Disk, Kind::Memory);
        let room_of = BTreeMap::from([
            (d, room(Ok(10), None)),
            (m, room(Err("memory cannot be read".into()), None)),
        ]);
        let line = vec![
            entry("both", T0, &[(d, 5), (m, 1)]),
            entry("disk", T0 + 1, &[(d, 5)]),
        ];
        let v = decide(&line, &room_of, T0 + 16 * 60);
        assert!(matches!(
            v[0].1,
            Verdict::Wait(Reason::Stopped {
                kind: Kind::Memory,
                ..
            })
        ));
        assert_eq!(granted(&v), vec!["disk"]);
        // Short of disk while memory cannot be read: it holds nothing either.
        let line = vec![
            entry("both", T0, &[(d, 50), (m, 1)]),
            entry("disk", T0 + 1, &[(d, 5)]),
        ];
        assert_eq!(
            granted(&decide(&line, &room_of, T0 + 16 * 60)),
            vec!["disk"]
        );
    }

    /// A resource in memory, with the line walked as waiters do it.
    #[test]
    fn a_hundred_at_once_are_never_promised_more_than_there_is() {
        use std::sync::{Arc, Mutex};
        // 100 waiters of 1 to 7 units on 200 units, each deciding in turn
        // under one lock, as if at once: the promises never pass the room.
        let free = 200u64;
        let promised = Arc::new(Mutex::new((
            Vec::<Entry>::new(),
            0u64,
            Vec::<String>::new(),
        )));
        let threads: Vec<_> = (0..100)
            .map(|i| {
                let p = Arc::clone(&promised);
                std::thread::spawn(move || {
                    let me = entry(&format!("w{i:03}"), T0, &[(Kind::Disk, 1 + i % 7)]);
                    let mut s = p.lock().unwrap();
                    s.0.push(me.clone());
                    let room = BTreeMap::from([(Kind::Disk, room(Ok(free - s.1), None))]);
                    let v = decide(&s.0, &room, T0 + 1);
                    if v.iter().any(|(id, v)| *id == me.id && *v == Verdict::Grant) {
                        s.1 += me.need.amount(Kind::Disk);
                        s.0.retain(|e| e.id != me.id);
                        s.2.push(me.id);
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        let s = promised.lock().unwrap();
        assert!(s.1 <= free, "promised {} of {free}", s.1);
        assert_ne!(s.2, Vec::<String>::new());
    }
}
