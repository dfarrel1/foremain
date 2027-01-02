//! Ending a lease (design 52.5): put the folder aside, and remove it when its
//! grace time is over. Every step is written to `room/log.jsonl` first, and
//! whoever is killed between two steps leaves a state the next round reads.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::{MetadataExt, PermissionsExt as _};
use std::path::{Path, PathBuf};

use clap::{Arg, ArgMatches, Command};
use foremain_core::room::{self as core, Decision, Ending, Lease, Phase, Until};
use foremain_core::time::Timestamp;
use rustix::fs::{CWD, RenameFlags, renameat_with};

use super::{Look, say, say_bad};
use crate::hook::state::append_log;
use crate::repo::{Ctx, Io};
use crate::tools::common::{refuse_to, write_private};

/// One round over the leases of this machine.
pub struct Round<'a> {
    dir: &'a Path,
    ctx: &'a Ctx,
    grace: i64,
    /// What the config says a decision reads.
    rules: super::Rules,
    /// The caches of `room.caches`, whose leases a round takes.
    caches: Vec<core::Cache>,
    /// The record of listed removals lets this machine remove; otherwise a
    /// removal every proof allows is listed and not taken.
    open: bool,
    /// What a test sees in place of this machine's processes, containers and
    /// clock.
    #[cfg(test)]
    quiet: bool,
    /// What happens between the last proof and the move.
    #[cfg(test)]
    between: Option<&'a dyn Fn()>,
}

/// What a round did with one lease.
#[derive(Debug, PartialEq, Eq)]
enum Did {
    Kept(Vec<String>),
    Stays(Vec<String>),
    /// Every proof allowed it; the gate is closed, so it was listed.
    Listed(Vec<String>),
    Aside(PathBuf, u64),
    Removed(u64),
}

/// What changes when anything is written in a folder: entries, bytes on disk
/// and the newest change, the last without the folder's own, which a rename
/// moves.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Stamp {
    entries: u64,
    bytes: u64,
    newest: (i64, i64),
}

impl<'a> Round<'a> {
    pub fn new(dir: &'a Path, ctx: &'a Ctx, c: &core::Config) -> Self {
        Self {
            dir,
            ctx,
            grace: i64::from(c.grace_hours) * 3600,
            rules: super::Rules::of(c, &ctx.vars),
            caches: c.caches.clone(),
            open: super::listed::gate(dir) == Ok(core::Gate::Open),
            #[cfg(test)]
            quiet: false,
            #[cfg(test)]
            between: None,
        }
    }

    /// The decision for `l` with facts read now. The caller holds its lock.
    /// With `moved`, the time it is put aside for is not asked.
    fn decide(&self, l: &Lease, moved: bool) -> (Decision, Stamp) {
        let (leases, bad) = super::super::leases(self.dir);
        let look = Look::new(&leases, &bad, self.dir, self.ctx, &self.rules);
        #[cfg(test)]
        if self.quiet {
            look.be_quiet();
        }
        let mut l = l.clone();
        if let Some(e) = l.ending.as_mut().filter(|_| moved) {
            e.removing = true;
        }
        let mut f = look.end_facts(&l);
        let held = Some(Ok(l.clone()));
        let first = core::decide(held.as_ref(), &f);
        if matches!(first, Decision::Keep { .. }) {
            return (first, Stamp::default());
        }
        // Before the proofs are read, so whatever is written while they are
        // shows; after the fetch, which writes itself.
        let before = stamp(Path::new(&l.path));
        look.use_facts(&l, &mut f);
        f.lock = Ok(None);
        // A lease taken on a part of it names the path it had.
        if let Some(e) = &l.ending {
            let was = Path::new(&e.from);
            let more = leases
                .iter()
                .filter(|o| o.id != l.id && Path::new(&o.path).starts_with(was));
            f.leased_inside
                .extend(more.map(|o| format!("{} (lease {})", o.path, o.id)));
        }
        look.tree_facts(&l, &mut f);
        match (core::decide(held.as_ref(), &f), before) {
            (Decision::End { .. }, Err(e)) => (stays(e), Stamp::default()),
            (d, s) => (d, s.unwrap_or_default()),
        }
    }

    /// Take or resize the lease of every cache in `room.caches` whose
    /// folder is there, and say what became of each.
    fn lease_caches(&self, io: &mut Io<'_>) {
        use super::super::take::{CacheLease, for_cache};
        let Some(state) = self.dir.parent().and_then(Path::parent) else {
            return;
        };
        for c in &self.caches {
            let Some(folder) = super::super::cache_folder(c, &self.ctx.vars) else {
                crate::say!(
                    io.err,
                    "room end: cache {}: no home folder for {}",
                    c.name,
                    c.path
                );
                continue;
            };
            let said = match for_cache(state, c, &folder, &self.ctx.vars) {
                Ok(CacheLease::Taken) => format!("leased, {} GiB", c.gib),
                Ok(CacheLease::Resized) => format!("its lease now promises {} GiB", c.gib),
                Ok(CacheLease::Had | CacheLease::NotThere) => continue,
                Ok(CacheLease::LeasedAs(id)) => format!("lease {id} holds {}", folder.display()),
                Err(e) => format!("not leased: {e}"),
            };
            crate::say!(io.out, "cache {}: {said}", c.name);
        }
    }

    fn one(&self, l: &Lease) -> Result<Did, String> {
        let Some(_lock) = lock(&self.dir.join(format!("{}.lock", l.id)))? else {
            return Ok(Did::Stays(vec!["a process holds its lock".to_owned()]));
        };
        // Read again under the lock: another round may have ended it.
        let file = self.dir.join(format!("{}.json", l.id));
        let now = fs::read_to_string(&file)
            .map_err(|e| e.to_string())
            .and_then(|t| core::parse(&t))?;
        if now != *l {
            return Ok(Did::Stays(vec!["its lease has just changed".to_owned()]));
        }
        match l.phase {
            Phase::Held => self.put_aside(l),
            Phase::Ending => self.finish(l),
        }
    }

    fn put_aside(&self, l: &Lease) -> Result<Did, String> {
        let from = Path::new(&l.path);
        let to = aside(l)?;
        if !there(from)? && is_leased(&to, l) {
            // Killed between the move and the lease: as if it never began.
            self.log("back", l, None, &["its move was cut short".to_owned()])?;
            rename(&to, from)?;
        }
        let (proofs, before) = match self.decide(l, false) {
            (Decision::Keep { why }, _) => return Ok(Did::Kept(vec![why])),
            (Decision::Stays { because }, _) => return Ok(Did::Stays(because)),
            (Decision::End { proofs }, s) => (proofs, s),
        };
        if !self.open {
            super::listed::add(self.dir, core::Said::Listed, l, &proofs)?;
            return Ok(Did::Listed(proofs));
        }
        #[cfg(test)]
        if let Some(f) = self.between {
            f();
        }
        let goes_at = foremain_sys::clock::unix_secs() + self.grace;
        let mut moved = l.clone();
        moved.phase = Phase::Ending;
        moved.path = text(&to)?;
        moved.ending = Some(Ending {
            from: l.path.clone(),
            goes_at,
            removing: false,
        });
        self.log("aside", &moved, Some(before.bytes), &proofs)?;
        rename(from, &to)?;
        // Somebody may have come in since the first look.
        let why = match self.decide(&moved, true).0 {
            Decision::End { .. } => match stamp(&to) {
                Ok(s) if s == before => None,
                Ok(_) => Some("it was written to while the proofs were read".to_owned()),
                Err(e) => Some(e),
            },
            Decision::Keep { why } => Some(why),
            Decision::Stays { because } => Some(because.join("; ")),
        };
        let why = why.or_else(|| self.write(&moved).err());
        let Some(why) = why else {
            return Ok(Did::Aside(to, before.bytes));
        };
        rename(&to, from).map_err(|e| format!("{why}; and it lies at {}: {e}", to.display()))?;
        self.log("back", l, None, std::slice::from_ref(&why))?;
        Ok(Did::Stays(vec![why]))
    }

    fn finish(&self, l: &Lease) -> Result<Did, String> {
        let at = Path::new(&l.path);
        let begun = l.ending.as_ref().is_some_and(|e| e.removing);
        if begun && !there(at)? {
            self.forget(l)?;
            return Ok(Did::Removed(0));
        }
        if !begun && let Some(back) = given_back(l).filter(|b| is_leased(Path::new(&b.path), l)) {
            // Killed while it was given back.
            self.write(&back)?;
            return Ok(Did::Kept(vec![back.why]));
        }
        let (proofs, size) = match self.decide(l, false) {
            (Decision::Keep { why }, _) => return Ok(Did::Kept(vec![why])),
            (Decision::Stays { because }, _) => return Ok(Did::Stays(because)),
            (Decision::End { proofs }, s) => (proofs, s),
        };
        let mut going = l.clone();
        if let Some(e) = going.ending.as_mut() {
            e.removing = true;
        }
        self.log("remove", l, Some(size.bytes), &proofs)?;
        self.write(&going)?;
        if let Err(e) = remove(at) {
            let why = format!("could not remove all of it: {e}");
            self.log("failed", l, None, std::slice::from_ref(&why))?;
            return Ok(Did::Stays(vec![why]));
        }
        self.log("removed", l, Some(size.bytes), &[])?;
        self.forget(l)?;
        Ok(Did::Removed(size.bytes))
    }

    /// The line's lock, which every lease write holds (52.10).
    fn lock(&self) -> Result<super::super::line::Held, String> {
        let room = self.dir.parent().unwrap_or(self.dir);
        super::super::line::lock(room)
    }

    fn forget(&self, l: &Lease) -> Result<(), String> {
        let _held = self.lock()?;
        let file = self.dir.join(format!("{}.json", l.id));
        fs::remove_file(&file).map_err(|e| format!("{}: {e}", file.display()))?;
        let _ = fs::remove_file(self.dir.join(format!("{}.lock", l.id)));
        Ok(())
    }

    fn write(&self, l: &Lease) -> Result<(), String> {
        let _held = self.lock()?;
        let file = self.dir.join(format!("{}.json", l.id));
        write_private(&file, &super::super::take::text_of(l)?)
            .map_err(|e| format!("{}: {e}", file.display()))
    }

    /// A step that cannot be written down is not taken.
    fn log(&self, what: &str, l: &Lease, bytes: Option<u64>, why: &[String]) -> Result<(), String> {
        let from = l.ending.as_ref().map_or(&l.path, |e| &e.from);
        let line = serde_json::json!({
            "at": Timestamp::from_unix(foremain_sys::clock::unix_secs()).rfc3339_seconds(),
            "what": what,
            "lease": l.id,
            "owner": l.owner.to_string(),
            "folder": from,
            "lies_at": l.path,
            "goes_at": l.ending.as_ref().map(|e| Timestamp::from_unix(e.goes_at).rfc3339_seconds()),
            "bytes": bytes,
            "why": why,
        });
        let p = log_path(self.dir);
        append_log(&p, &line.to_string()).map_err(|e| format!("{}: {e}", p.display()))
    }
}

/// The lease of a folder that is given back; `None` when it was never put
/// aside.
fn given_back(l: &Lease) -> Option<Lease> {
    let mut l = l.clone();
    l.path = l.ending.take()?.from;
    l.phase = Phase::Held;
    l.why = format!("given back after it was put aside; {}", l.why);
    l.until = Until::Keep;
    Some(l)
}

fn stays(why: String) -> Decision {
    Decision::Stays { because: vec![why] }
}

fn log_path(leases: &Path) -> PathBuf {
    leases.with_file_name("log.jsonl")
}

fn text(p: &Path) -> Result<String, String> {
    p.to_str()
        .map(str::to_owned)
        .ok_or_else(|| format!("{}: the path is not UTF-8", p.display()))
}

/// Where a leased folder is put: beside itself, on the same file system.
fn aside(l: &Lease) -> Result<PathBuf, String> {
    let p = Path::new(&l.path);
    if p.parent().is_none_or(|up| up == Path::new("/")) {
        return Err(format!("{} is no folder for a job", l.path));
    }
    Ok(p.with_file_name(format!(".foremain-ending-{}", l.id)))
}

fn there(p: &Path) -> Result<bool, String> {
    match fs::symlink_metadata(p) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("{}: {e}", p.display())),
    }
}

fn is_leased(p: &Path, l: &Lease) -> bool {
    fs::symlink_metadata(p).is_ok_and(|m| {
        m.is_dir() && (MetadataExt::dev(&m), m.ino(), m.uid()) == (l.device, l.inode, l.uid)
    })
}

/// Rename a folder; nothing that stands at the new name is replaced.
fn rename(from: &Path, to: &Path) -> Result<(), String> {
    renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE)
        .map_err(|e| format!("{} to {}: {e}", from.display(), to.display()))
}

/// A lock file held. It is given up by name: closing it would leave the lock
/// with a program started meanwhile, which has a copy until it runs.
struct Held(fs::File);

impl Drop for Held {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// Take a lock file without waiting; `None` when somebody has it.
fn lock(p: &Path) -> Result<Option<Held>, String> {
    let io = |e: std::io::Error| format!("{}: {e}", p.display());
    let f = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(p)
        .map_err(io)?;
    match f.try_lock() {
        Ok(()) => Ok(Some(Held(f))),
        Err(fs::TryLockError::WouldBlock) => Ok(None),
        Err(fs::TryLockError::Error(e)) => Err(io(e)),
    }
}

/// Look at every entry below `top`, through no link.
fn stamp(top: &Path) -> Result<Stamp, String> {
    let m = fs::symlink_metadata(top).map_err(|e| format!("{}: {e}", top.display()))?;
    let mut s = Stamp {
        entries: 1,
        bytes: 0,
        newest: (m.mtime(), m.mtime_nsec()),
    };
    let mut seen = BTreeSet::new();
    let mut dirs = vec![top.to_path_buf()];
    while let Some(d) = dirs.pop() {
        let io = |e: std::io::Error| format!("{}: {e}", d.display());
        for e in fs::read_dir(&d).map_err(io)? {
            let e = e.map_err(io)?;
            let m = e.metadata().map_err(io)?;
            s.entries += 1;
            if m.is_dir() || m.nlink() < 2 || seen.insert(m.ino()) {
                s.bytes += m.blocks() * 512;
            }
            s.newest = s.newest.max((m.ctime(), m.ctime_nsec()));
            if m.is_dir() {
                dirs.push(e.path());
            }
        }
    }
    Ok(s)
}

/// Remove a folder by open handles, through no link. Folders their owner
/// made read-only, as some package caches are, are opened first.
fn remove(at: &Path) -> std::io::Result<()> {
    match fs::remove_dir_all(at) {
        Err(e) if e.kind() == ErrorKind::PermissionDenied => {
            let mut dirs = vec![at.to_path_buf()];
            while let Some(d) = dirs.pop() {
                let m = fs::symlink_metadata(&d)?;
                fs::set_permissions(&d, fs::Permissions::from_mode(m.mode() | 0o700))?;
                for e in fs::read_dir(&d)? {
                    let e = e?;
                    if e.file_type()?.is_dir() {
                        dirs.push(e.path());
                    }
                }
            }
            fs::remove_dir_all(at)
        }
        r => r,
    }
}

fn gib(bytes: u64) -> String {
    format!("{:.1} GiB", super::super::gib(bytes))
}

/// One round over all leases, or over those named in `only`.
pub fn run(r: &Round<'_>, only: &[&str], io: &mut Io<'_>) -> u8 {
    let _round = match lock(&r.dir.with_file_name("round.lock")) {
        Ok(Some(f)) => f,
        Ok(None) => {
            crate::say!(io.err, "room end: another round runs on this machine");
            return 1;
        }
        Err(e) => {
            crate::say!(io.err, "room end: {e}");
            return 1;
        }
    };
    r.lease_caches(io);
    let (leases, bad) = super::super::leases(r.dir);
    let (mut keep, mut aside, mut gone, mut stays) = (0, 0, 0, bad.len());
    let mut listed = 0;
    for l in leases
        .iter()
        .filter(|l| only.is_empty() || only.contains(&&*l.id))
    {
        let (word, why) = match r.one(l) {
            Ok(Did::Kept(why)) => {
                keep += 1;
                ("keep", why)
            }
            Ok(Did::Aside(to, b)) => {
                aside += 1;
                let h = r.grace / 3600;
                let to = to.display();
                let back = format!("until then `foremain room back {}` gives it back", l.id);
                (
                    "aside",
                    vec![format!("{}, now at {to}; it goes in {h} h", gib(b)), back],
                )
            }
            Ok(Did::Removed(b)) => {
                gone += 1;
                ("gone", vec![gib(b)])
            }
            Ok(Did::Stays(why)) => {
                stays += 1;
                ("stays", why)
            }
            Ok(Did::Listed(why)) => {
                listed += 1;
                ("listed", why)
            }
            Err(e) => {
                stays += 1;
                ("stays", vec![e])
            }
        };
        say(io, word, l, &why);
    }
    say_bad(io, &bad);
    crate::say!(
        io.out,
        "{keep} keep, {listed} listed, {aside} put aside, {gone} removed, {stays} stay; log: {}",
        log_path(r.dir).display()
    );
    crate::say!(
        io.out,
        "{}",
        super::listed::words(&super::listed::gate(r.dir))
    );
    0
}

/// The `back` verb.
pub fn back_command() -> Command {
    Command::new("back")
        .about("Give a folder back that `room end` put aside: it returns to its old path and its lease says keep")
        .arg(
            Arg::new("lease")
                .value_name("LEASE")
                .required(true)
                .help("The lease, as `foremain room list` names it"),
        )
}

/// Run the `back` verb. It works whatever `room.end` says.
pub fn back(m: &ArgMatches, ctx: &Ctx, io: &mut Io<'_>) -> u8 {
    let id = m.get_one::<String>("lease").map_or("", String::as_str);
    let done = super::super::leases_dir(ctx).and_then(|dir| {
        let r = Round::new(&dir, ctx, &core::Config::default());
        r.give_back(id)
    });
    match done {
        Ok((path, l)) => {
            crate::say!(io.out, "{id} is back at {path}; its lease says keep");
            // A folder given back was a removal that was wrong.
            let dir = super::super::leases_dir(ctx);
            let found = dir.and_then(|d| {
                let why = ["given back with room back".to_owned()];
                super::listed::add(&d, core::Said::Wrong, &l, &why)
            });
            if let Err(e) = found {
                crate::say!(
                    io.err,
                    "room back: it was not written down as a removal found wrong: {e}"
                );
                return 1;
            }
            0
        }
        Err(e) => refuse_to(
            io.err,
            "room back",
            &format!("{id:?} was not given back"),
            &e,
            "foremain room list shows each lease and where its folder is",
        ),
    }
}

impl Round<'_> {
    fn give_back(&self, id: &str) -> Result<(String, Lease), String> {
        let file = |ext| {
            let name = format!("{id}.{ext}");
            match Path::new(&name).file_name() {
                Some(n) if n == OsStr::new(&name) => Ok(self.dir.join(name)),
                _ => Err("that is no name of a lease".to_owned()),
            }
        };
        let json = file("json")?;
        if !there(&json)? {
            return Err("there is no such lease".to_owned());
        }
        let _lock = lock(&file("lock")?)?.ok_or("a process holds its lock")?;
        let t = fs::read_to_string(&json).map_err(|e| e.to_string())?;
        let l = core::parse(&t)?;
        let Some(back) = given_back(&l) else {
            return Err(format!("it was not put aside; it is at {}", l.path));
        };
        if l.ending.is_some_and(|e| e.removing) {
            return Err("its removal has begun".to_owned());
        }
        let (at, to) = (Path::new(&l.path), Path::new(&back.path));
        // Not so when an earlier `back` was killed after the move.
        if !is_leased(to, &back) {
            if !is_leased(at, &back) {
                return Err(format!("{} is not the leased folder", l.path));
            }
            self.log("back", &back, None, &["asked for".to_owned()])?;
            rename(at, to)?;
        }
        self.write(&back).map_err(|e| {
            format!(
                "it is back at {}, and its lease was not written: {e}",
                back.path
            )
        })?;
        Ok((back.path.clone(), back))
    }
}

#[cfg(test)]
#[cfg(target_os = "linux")]
mod tests {
    use super::*;
    use foremain_core::room::{LEASE_SCHEMA, Owner, OwnerKind};

    struct World {
        t: tempfile::TempDir,
        ctx: Ctx,
        dir: PathBuf,
    }

    /// A leased folder of a job that has ended, with two files.
    fn world() -> World {
        let t = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(t.path()).unwrap();
        let dir = root.join("room/leases");
        fs::create_dir_all(&dir).unwrap();
        let w = World {
            t,
            ctx: Ctx::from_process(),
            dir,
        };
        w.take("one", &root.join("one"));
        w
    }

    impl World {
        fn root(&self) -> PathBuf {
            fs::canonicalize(self.t.path()).unwrap()
        }

        fn take(&self, id: &str, at: &Path) -> Lease {
            fs::create_dir_all(at.join("sub")).unwrap();
            fs::write(at.join("sub/a"), vec![1; 9000]).unwrap();
            let m = fs::metadata(at).unwrap();
            let l = Lease {
                schema: LEASE_SCHEMA.into(),
                id: id.into(),
                owner: Owner {
                    kind: OwnerKind::Job,
                    name: id.into(),
                },
                path: text(at).unwrap(),
                device: MetadataExt::dev(&m),
                inode: m.ino(),
                uid: m.uid(),
                gib: 1,
                taken_at: 1_000_000_000,
                until: Until::Job {
                    pid: 999_999_999,
                    start: 1,
                    boot: "an earlier one".into(),
                },
                why: "a test".into(),
                phase: Phase::Held,
                ending: None,
                content: Some(core::Content::Remake),
                node: None,
                starting: None,
            };
            self.round(1).write(&l).unwrap();
            l
        }

        fn round(&self, grace: i64) -> Round<'_> {
            Round {
                dir: &self.dir,
                ctx: &self.ctx,
                grace,
                rules: super::super::Rules::default(),
                caches: Vec::new(),
                open: true,
                quiet: true,
                between: None,
            }
        }

        fn lease(&self, id: &str) -> Option<Lease> {
            let t = fs::read_to_string(self.dir.join(format!("{id}.json"))).ok()?;
            Some(core::parse(&t).unwrap())
        }

        fn log(&self) -> Vec<String> {
            let t = fs::read_to_string(log_path(&self.dir)).unwrap_or_default();
            t.lines()
                .map(|l| {
                    let v: serde_json::Value = serde_json::from_str(l).unwrap();
                    v["what"].as_str().unwrap().to_owned()
                })
                .collect()
        }

        fn aside(&self) -> PathBuf {
            self.root().join(".foremain-ending-one")
        }
    }

    #[test]
    fn an_ended_folder_is_put_aside_first_and_removed_after_the_grace_time() {
        let w = world();
        let l = w.lease("one").unwrap();
        let did = w.round(3600).one(&l).unwrap();
        assert!(
            matches!(&did, Did::Aside(p, b) if *p == w.aside() && *b >= 9000),
            "{did:?}"
        );
        assert!(!w.root().join("one").exists());
        assert!(w.aside().join("sub/a").exists());
        // The next rounds leave it until its time is over.
        let l = w.lease("one").unwrap();
        let did = w.round(3600).one(&l).unwrap();
        assert!(matches!(did, Did::Kept(_)), "{did:?}");
        assert!(w.aside().exists());
        let mut l = l;
        l.ending.as_mut().unwrap().goes_at = 0;
        w.round(1).write(&l).unwrap();
        let did = w.round(1).one(&l).unwrap();
        assert!(matches!(did, Did::Removed(b) if b >= 9000), "{did:?}");
        assert!(!w.aside().exists());
        assert_eq!(w.lease("one"), None);
        assert_eq!(w.log(), ["aside", "remove", "removed"]);
    }

    #[test]
    fn a_closed_round_lists_a_removal_every_proof_allows_and_moves_nothing() {
        let w = world();
        let l = w.lease("one").unwrap();
        let closed = Round {
            open: false,
            ..w.round(3600)
        };
        let did = closed.one(&l).unwrap();
        assert!(matches!(&did, Did::Listed(p) if !p.is_empty()), "{did:?}");
        assert!(w.root().join("one/sub/a").exists());
        assert_eq!(w.lease("one").as_ref(), Some(&l));
        assert_eq!(w.log(), Vec::<String>::new(), "no step was taken");
        let r = super::super::listed::read(&w.dir).unwrap();
        assert_eq!(
            (r.len(), r[0].what, r[0].lease.as_str()),
            (1, core::Said::Listed, "one")
        );
        assert_eq!(r[0].taken_at, l.taken_at);
        // A second round lists it again; it still counts as one.
        closed.one(&l).unwrap();
        assert_eq!(
            super::super::listed::gate(&w.dir),
            Ok(core::Gate::Closed {
                listed: 1,
                wrong: None
            })
        );
    }

    #[test]
    fn a_folder_put_aside_is_given_back_whole_and_is_not_ended_again() {
        let w = world();
        w.round(1).one(&w.lease("one").unwrap()).unwrap();
        let (at, _) = w.round(1).give_back("one").unwrap();
        assert_eq!(Path::new(&at), w.root().join("one"));
        assert!(w.root().join("one/sub/a").exists());
        let l = w.lease("one").unwrap();
        assert_eq!((l.phase, &l.until), (Phase::Held, &Until::Keep));
        let did = w.round(1).one(&l).unwrap();
        assert!(matches!(did, Did::Kept(_)), "{did:?}");
        assert!(w.round(1).give_back("one").is_err());
        assert!(w.round(1).give_back("../leases/one").is_err());
    }

    #[test]
    fn a_file_written_while_the_proofs_are_read_brings_the_folder_back() {
        let w = world();
        let f = w.root().join("one/sub/late");
        let write = || fs::write(&f, "work").unwrap();
        let mut r = w.round(0);
        r.between = Some(&write);
        let did = r.one(&w.lease("one").unwrap()).unwrap();
        assert!(
            matches!(&did, Did::Stays(why) if why[0].contains("written to")),
            "{did:?}"
        );
        assert!(f.exists());
        assert_eq!(w.lease("one").unwrap().phase, Phase::Held);
        assert_eq!(w.log(), ["aside", "back"]);
    }

    #[test]
    fn a_lease_taken_inside_while_the_proofs_are_read_brings_the_folder_back() {
        let w = world();
        let inner = w.root().join("one");
        // The same folder, leased again: nothing in it is written.
        let again = || {
            let mut l = w.lease("one").unwrap();
            l.id = "two".into();
            w.round(1).write(&l).unwrap();
        };
        let mut r = w.round(0);
        r.between = Some(&again);
        let did = r.one(&w.lease("one").unwrap()).unwrap();
        assert!(
            matches!(&did, Did::Stays(why) if why[0].contains("lie inside")),
            "{did:?}"
        );
        assert!(inner.exists());
    }

    #[test]
    fn a_round_killed_between_any_two_steps_loses_nothing_and_goes_on() {
        // After the move, before the lease.
        let w = world();
        let one = w.root().join("one");
        fs::rename(&one, w.aside()).unwrap();
        let did = w.round(3600).one(&w.lease("one").unwrap()).unwrap();
        assert!(matches!(did, Did::Aside(..)), "{did:?}");
        assert_eq!(w.log(), ["back", "aside"]);
        // While it was given back.
        fs::rename(w.aside(), &one).unwrap();
        let did = w.round(0).one(&w.lease("one").unwrap()).unwrap();
        assert!(matches!(did, Did::Kept(_)), "{did:?}");
        assert!(one.join("sub/a").exists());
        assert_eq!(w.lease("one").unwrap().until, Until::Keep);
        // In the middle of the removal: it goes on, and there is no way back.
        let w = world();
        w.round(3600).one(&w.lease("one").unwrap()).unwrap();
        let mut l = w.lease("one").unwrap();
        l.ending.as_mut().unwrap().removing = true;
        w.round(0).write(&l).unwrap();
        fs::remove_file(w.aside().join("sub/a")).unwrap();
        assert!(w.round(0).give_back("one").is_err());
        let did = w.round(3600).one(&l).unwrap();
        assert!(matches!(did, Did::Removed(_)), "{did:?}");
        // After the folder, before the lease.
        w.round(0).write(&l).unwrap();
        let did = w.round(3600).one(&l).unwrap();
        assert!(matches!(did, Did::Removed(0)), "{did:?}");
        assert_eq!(w.lease("one"), None);
    }

    #[test]
    fn nothing_that_stands_in_the_way_is_replaced() {
        let w = world();
        fs::create_dir(w.aside()).unwrap();
        assert!(w.round(0).one(&w.lease("one").unwrap()).is_err());
        assert!(w.root().join("one/sub/a").exists());
        fs::remove_dir(w.aside()).unwrap();
        w.round(3600).one(&w.lease("one").unwrap()).unwrap();
        fs::create_dir(w.root().join("one")).unwrap();
        assert!(w.round(0).give_back("one").is_err());
        assert!(w.aside().join("sub/a").exists());
    }

    #[test]
    fn links_go_and_what_they_point_to_stays_and_read_only_folders_go() {
        let w = world();
        let kept = w.root().join("kept");
        fs::create_dir(&kept).unwrap();
        fs::write(kept.join("f"), "x").unwrap();
        let sub = w.root().join("one/sub");
        std::os::unix::fs::symlink(&kept, sub.join("link")).unwrap();
        fs::set_permissions(&sub, fs::Permissions::from_mode(0o555)).unwrap();
        let mut l = w.lease("one").unwrap();
        w.round(0).one(&l).unwrap();
        l = w.lease("one").unwrap();
        let did = w.round(0).one(&l).unwrap();
        assert!(matches!(did, Did::Removed(_)), "{did:?}");
        assert!(kept.join("f").exists());
        assert!(!w.aside().exists());
    }

    #[test]
    fn a_held_lock_and_a_changed_lease_hold_the_folder() {
        let w = world();
        let l = w.lease("one").unwrap();
        let held = lock(&w.dir.join("one.lock")).unwrap().unwrap();
        let did = w.round(0).one(&l).unwrap();
        assert!(
            matches!(&did, Did::Stays(why) if why[0].contains("lock")),
            "{did:?}"
        );
        drop(held);
        let mut newer = l.clone();
        newer.gib = 9;
        w.round(0).write(&newer).unwrap();
        let did = w.round(0).one(&l).unwrap();
        assert!(matches!(did, Did::Stays(_)), "{did:?}");
        assert!(w.root().join("one/sub/a").exists());
    }
}
