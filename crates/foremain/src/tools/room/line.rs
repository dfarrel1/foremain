//! The line of those who wait for room (design 52.10): `room/line.json`, the
//! only record of it, and `room/line.lock`, which every lease write holds.
//!
//! One attempt measures what is slow first, then takes the lock, reads the
//! line, drops those whose process has ended, measures again what is quick,
//! decides for the whole line ([`resource::decide`]) and, when the one who
//! asks is granted, writes its promise before the lock is let go.

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};

use foremain_core::resource::{self, Entry, Kind, Process, Reason, Resource, Verdict};
use serde::{Deserialize, Serialize};

use crate::tools::procs;

/// The format of the line's file.
pub const LINE_SCHEMA: &str = "room-line.v1";

/// The file of the line.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Line {
    /// [`LINE_SCHEMA`].
    pub schema: String,
    /// Those who wait, oldest first.
    pub entries: Vec<Entry>,
}

/// The folder of room's state below foremAIn's state folder.
pub fn room_in(state: &Path) -> PathBuf {
    state.join("room")
}

fn line_file(room: &Path) -> PathBuf {
    room.join("line.json")
}

/// Held while leases and the line are read and written. The kernel lets it
/// go when its holder dies, so a crash leaves no lock behind.
#[derive(Debug)]
pub struct Held(#[allow(dead_code)] fs::File);

/// Take the line's lock, waiting for it.
pub fn lock(room: &Path) -> Result<Held, String> {
    let p = room.join("line.lock");
    let err = |e: std::io::Error| format!("{}: {e}", p.display());
    // State is private: folders this makes are the user's alone.
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(room)
        .map_err(err)?;
    let f = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(&p)
        .map_err(err)?;
    f.lock().map_err(err)?;
    Ok(Held(f))
}

/// The line as its file holds it. No file is an empty line; a file that
/// cannot be read is an error, and the caller writes a new line over it,
/// since every waiter puts itself back.
pub fn read(room: &Path) -> Result<Vec<Entry>, String> {
    let p = line_file(room);
    let text = match fs::read_to_string(&p) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("{}: {e}", p.display())),
    };
    let line: Line = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", p.display()))?;
    if line.schema != LINE_SCHEMA {
        return Err(format!(
            "{}: version {:?}, not {LINE_SCHEMA}",
            p.display(),
            line.schema
        ));
    }
    Ok(line.entries)
}

fn write(room: &Path, mut entries: Vec<Entry>) -> Result<(), String> {
    resource::order(&mut entries);
    let line = Line {
        schema: LINE_SCHEMA.to_owned(),
        entries,
    };
    let p = line_file(room);
    let mut text = serde_json::to_vec_pretty(&line).map_err(|e| e.to_string())?;
    text.push(b'\n');
    crate::hook::state::write_private(&p, &text).map_err(|e| format!("{}: {e}", p.display()))
}

/// This process, as it stands in the line.
pub fn me() -> Result<Process, String> {
    let pid = i64::from(std::process::id());
    let start = procs::start_ticks(pid)
        .ok_or_else(|| format!("the start of process {pid} cannot be read"))?;
    Ok(Process {
        pid,
        start,
        boot: procs::boot_id()?,
    })
}

/// Whether the process still runs: the same pid with the same start in the
/// same boot.
pub fn alive(p: &Process, boot: &str) -> bool {
    p.boot == boot && procs::start_ticks(p.pid) == Some(p.start)
}

/// What one attempt came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Attempt {
    /// Granted, and the promise is written.
    Granted,
    /// It waits, with the reason and its place in the line, from 1.
    Waits(Reason, usize),
    /// It needs more than this machine can ever promise; it is out of the
    /// line.
    Refused(Reason),
}

/// One attempt of `me` to be granted what it needs, with `resources` handing
/// out the kinds this machine has. `alive` says whether a process in the line
/// still runs. The entry stays in the line when it waits, and leaves it when
/// what it needs can never be promised here.
pub fn attempt(
    room: &Path,
    resources: &[&dyn Resource],
    me: &Entry,
    now: i64,
    alive: &dyn Fn(&Process) -> bool,
) -> Result<Attempt, String> {
    let before: Vec<_> = resources.iter().map(|r| r.measure(None)).collect();
    let _held = lock(room)?;
    // A line that cannot be read is written anew: each waiter puts itself
    // back with its own start, so only their order of one moment is lost.
    let mut line = read(room).unwrap_or_default();
    if let Some(other) = line
        .iter()
        .find(|e| e.id == me.id && e.process != me.process && alive(&e.process))
    {
        return Err(format!(
            "{} waits for {} already (process {})",
            other.who, me.id, other.process.pid
        ));
    }
    line.retain(|e| e.id != me.id && alive(&e.process));
    line.push(me.clone());
    let mut room_of = BTreeMap::new();
    let mut by_kind: BTreeMap<Kind, &dyn Resource> = BTreeMap::new();
    for (r, b) in resources.iter().zip(&before) {
        let now_read = r.measure(Some(b));
        let room = resource::Room {
            now: now_read.room(r.limit()),
            most: r.most().ok(),
        };
        room_of.insert(now_read.kind, room);
        by_kind.insert(now_read.kind, *r);
    }
    let verdicts = resource::decide(&line, &room_of, now);
    let place = verdicts.iter().position(|(id, _)| *id == me.id);
    let verdict = place.map(|i| verdicts[i].1.clone());
    match verdict {
        Some(Verdict::Grant) => {
            promise(me, &by_kind)?;
            line.retain(|e| e.id != me.id);
            write(room, line)?;
            Ok(Attempt::Granted)
        }
        Some(Verdict::Wait(reason @ Reason::Never { .. })) => {
            line.retain(|e| e.id != me.id);
            write(room, line)?;
            Ok(Attempt::Refused(reason))
        }
        Some(Verdict::Wait(reason)) => {
            if let Some(e) = line.iter_mut().find(|e| e.id == me.id) {
                e.why = reason.to_string();
            }
            write(room, line)?;
            Ok(Attempt::Waits(reason, place.unwrap_or(0) + 1))
        }
        None => Err(format!("{} is not in the line it was put in", me.id)),
    }
}

/// Write the promise of every kind `me` needs; when one fails, take back
/// those written before it.
fn promise(me: &Entry, by_kind: &BTreeMap<Kind, &dyn Resource>) -> Result<(), String> {
    let mut done: Vec<&dyn Resource> = Vec::new();
    for (kind, amount) in &me.need.0 {
        if *amount == 0 {
            continue;
        }
        let Some(r) = by_kind.get(kind) else {
            return Err(format!("no {} is handed out here", kind.word()));
        };
        if let Err(e) = r.promise(me) {
            let mut why = e;
            for d in done {
                if let Err(back) = d.take_back(&me.id) {
                    why = format!("{why}; and taking back: {back}");
                }
            }
            return Err(why);
        }
        done.push(*r);
    }
    Ok(())
}

/// Take `me` out of the line.
pub fn leave(room: &Path, me: &Entry) -> Result<(), String> {
    let _held = lock(room)?;
    let mut line = read(room).unwrap_or_default();
    let before = line.len();
    line.retain(|e| !(e.id == me.id && e.process == me.process));
    if line.len() == before {
        return Ok(());
    }
    write(room, line)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, Ordering};

    use foremain_core::resource::{Claim, Need, Reading, Use};

    use super::*;

    const T0: i64 = 2_000_000_000;

    /// A resource in memory: `free` units, with the promises written.
    struct Fake {
        free: AtomicU64,
        /// All there is, free or not.
        size: u64,
        limit: u64,
        promised: Mutex<Vec<(String, u64)>>,
        /// Promises whose holder has ended take nothing more.
        ended: Mutex<Vec<String>>,
    }

    impl Fake {
        fn new(free: u64, limit: u64) -> Self {
            Self {
                free: AtomicU64::new(free),
                size: 1000,
                limit,
                promised: Mutex::new(Vec::new()),
                ended: Mutex::new(Vec::new()),
            }
        }
        fn total(&self) -> u64 {
            self.promised.lock().unwrap().iter().map(|(_, n)| n).sum()
        }
    }

    impl Resource for Fake {
        fn measure(&self, _before: Option<&Reading>) -> Reading {
            let ended = self.ended.lock().unwrap();
            Reading {
                kind: Kind::Disk,
                free: Ok(self.free.load(Ordering::SeqCst)),
                claims: (self.promised.lock().unwrap().iter())
                    .map(|(id, n)| Claim {
                        id: id.clone(),
                        amount: *n,
                        used: Use::Known(0),
                        writes: !ended.contains(id),
                    })
                    .collect(),
                unread: vec![],
            }
        }
        fn limit(&self) -> u64 {
            self.limit
        }
        fn most(&self) -> Result<u64, String> {
            Ok(self.size - self.limit)
        }
        fn promise(&self, e: &Entry) -> Result<(), String> {
            let mut p = self.promised.lock().unwrap();
            p.push((e.id.clone(), e.need.amount(Kind::Disk)));
            Ok(())
        }
        fn take_back(&self, id: &str) -> Result<(), String> {
            self.promised.lock().unwrap().retain(|(i, _)| i != id);
            Ok(())
        }
    }

    fn entry(id: &str, pid: i64, since: i64, n: u64) -> Entry {
        Entry {
            id: id.into(),
            who: format!("job {id}"),
            need: Need::of(Kind::Disk, n),
            since,
            process: Process {
                pid,
                start: 1,
                boot: "b".into(),
            },
            why: String::new(),
        }
    }

    #[test]
    fn a_hundred_at_once_through_the_lock_never_over_promise() {
        let t = tempfile::tempdir().unwrap();
        let room = t.path().join("room");
        let fake = Fake::new(1000, 100);
        let granted = AtomicU64::new(0);
        std::thread::scope(|s| {
            for i in 0..100u64 {
                let (room, fake, granted) = (&room, &fake, &granted);
                s.spawn(move || {
                    let me = entry(
                        &format!("w{i:03}"),
                        10_000 + i64::try_from(i).unwrap(),
                        T0,
                        5 + i % 11,
                    );
                    let r: &dyn Resource = fake;
                    let a = attempt(room, &[r], &me, T0 + 1, &|_| true).unwrap();
                    if a == Attempt::Granted {
                        granted.fetch_add(1, Ordering::SeqCst);
                    } else {
                        leave(room, &me).unwrap();
                    }
                });
            }
        });
        let total = fake.total();
        assert!(total <= 900, "promised {total} of 900");
        assert!(total > 800, "the room was handed out: {total}");
        assert_eq!(
            fake.promised.lock().unwrap().len() as u64,
            granted.load(Ordering::SeqCst)
        );
        assert_eq!(read(&room).unwrap(), Vec::new(), "everyone left the line");
    }

    #[test]
    fn a_large_request_gets_its_turn() {
        let t = tempfile::tempdir().unwrap();
        let room = t.path().join("room");
        let fake = Fake::new(100, 0);
        let r: &dyn Resource = &fake;
        let alive = |_: &Process| true;
        // Small jobs hold most of the room.
        for i in 0..8 {
            let e = entry(&format!("s{i}"), 100 + i, T0, 10);
            assert_eq!(
                attempt(&room, &[r], &e, T0, &alive).unwrap(),
                Attempt::Granted
            );
        }
        let big = entry("big", 200, T0 + 1, 60);
        let small = |i: i64| entry(&format!("n{i}"), 300 + i, T0 + 2 + i, 10);
        assert!(matches!(
            attempt(&room, &[r], &big, T0 + 2, &alive).unwrap(),
            Attempt::Waits(..)
        ));
        // Within the pass time a small one passes it.
        assert_eq!(
            attempt(&room, &[r], &small(0), T0 + 3, &alive).unwrap(),
            Attempt::Granted
        );
        // After it, small ones wait behind it while the room comes free.
        let late = T0 + 1 + resource::PASS_SECS;
        match attempt(&room, &[r], &small(1), late, &alive).unwrap() {
            Attempt::Waits(Reason::Behind { id, .. }, 2) => assert_eq!(id, "big"),
            a => panic!("{a:?}"),
        }
        for i in 0..5 {
            fake.ended.lock().unwrap().push(format!("s{i}"));
            let a = attempt(&room, &[r], &small(1), late + 1, &alive).unwrap();
            assert!(matches!(a, Attempt::Waits(..)), "after {i} ended: {a:?}");
        }
        assert_eq!(
            attempt(&room, &[r], &big, late + 2, &alive).unwrap(),
            Attempt::Granted
        );
        let line = read(&room).unwrap();
        assert_eq!(
            line.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
            ["n1"]
        );
    }

    #[test]
    fn a_waiter_whose_process_ended_leaves_the_line() {
        let t = tempfile::tempdir().unwrap();
        let room = t.path().join("room");
        let fake = Fake::new(10, 0);
        let r: &dyn Resource = &fake;
        let gone = entry("gone", 41, T0, 50);
        let a = attempt(&room, &[r], &gone, T0, &|_| true).unwrap();
        assert!(matches!(a, Attempt::Waits(..)));
        assert!(read(&room).unwrap()[0].why.contains("needs 50"));
        // Past its pass time it would hold everything, but it has ended.
        let next = entry("next", 42, T0 + 1, 5);
        let alive = |p: &Process| p.pid != 41;
        let a = attempt(&room, &[r], &next, T0 + 2 * resource::PASS_SECS, &alive).unwrap();
        assert_eq!(a, Attempt::Granted);
        assert_eq!(read(&room).unwrap(), Vec::new());
    }

    #[test]
    fn two_live_waiters_for_one_name_are_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let room = tmp.path().join("room");
        let fake = Fake::new(10, 0);
        let res: &dyn Resource = &fake;
        let first = entry("x", 1, T0, 50);
        attempt(&room, &[res], &first, T0, &|_| true).unwrap();
        let second = entry("x", 2, T0, 1);
        let refused = attempt(&room, &[res], &second, T0, &|_| true).unwrap_err();
        assert!(refused.contains("waits for x already"), "{refused}");
    }

    #[test]
    fn a_line_left_half_written_is_written_anew() {
        let t = tempfile::tempdir().unwrap();
        let room = t.path().join("room");
        fs::create_dir_all(&room).unwrap();
        fs::write(
            room.join("line.json"),
            "{\"schema\":\"room-line.v1\",\"entr",
        )
        .unwrap();
        let fake = Fake::new(10, 0);
        let r: &dyn Resource = &fake;
        let e = entry("a", 1, T0, 50);
        assert!(matches!(
            attempt(&room, &[r], &e, T0, &|_| true).unwrap(),
            Attempt::Waits(..)
        ));
        assert_eq!(read(&room).unwrap().len(), 1);
    }

    #[test]
    fn a_need_no_machine_of_this_size_can_meet_is_refused_at_once() {
        let t = tempfile::tempdir().unwrap();
        let room = t.path().join("room");
        // 1000 units in all, 200 free, 100 never promised: 900 at most.
        let fake = Fake::new(200, 100);
        let r: &dyn Resource = &fake;
        let alive = |_: &Process| true;
        let huge = entry("huge", 1, T0, 901);
        match attempt(&room, &[r], &huge, T0, &alive).unwrap() {
            Attempt::Refused(Reason::Never {
                need: 901,
                most: 900,
                ..
            }) => {}
            a => panic!("{a:?}"),
        }
        assert_eq!(read(&room).unwrap(), Vec::new(), "it is not in the line");
        // Left in the line by a version that kept it, it holds nothing: 16
        // minutes on, a small one behind it is granted.
        write(&room, vec![huge]).unwrap();
        let small = entry("small", 2, T0 + 1, 5);
        assert_eq!(
            attempt(&room, &[r], &small, T0 + 16 * 60, &alive).unwrap(),
            Attempt::Granted
        );
    }

    #[test]
    fn a_line_written_with_an_expected_time_still_reads() {
        let t = tempfile::tempdir().unwrap();
        let room = t.path().join("room");
        fs::create_dir_all(&room).unwrap();
        let mut old = serde_json::to_value(Line {
            schema: LINE_SCHEMA.into(),
            entries: vec![entry("a", 1, T0, 5)],
        })
        .unwrap();
        old["entries"][0]["expected"] = serde_json::json!(T0 + 60);
        fs::write(room.join("line.json"), old.to_string()).unwrap();
        assert_eq!(read(&room).unwrap(), vec![entry("a", 1, T0, 5)]);
    }
}
