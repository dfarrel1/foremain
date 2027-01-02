//! `foremain room`: leases for disk (design 52).
//!
//! A folder is leased the way a lane is: whoever takes it says who they are,
//! how much they will write and what ends it. [`decide`] turns one lease and
//! the facts about its folder into keep, end or stays. The rules:
//!
//! - a folder without a lease is never removed;
//! - a fact that could not be read counts against the removal;
//! - only what its lease says can be made again goes, and work with a
//!   separate approval ([`Config::end_work`]);
//! - every reason to stay is listed, not only the first.
//!
//! Nothing here reads a disk or removes anything; the caller gathers the
//! facts.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::reap::MergeState;

/// The lease format this version reads and writes.
pub const LEASE_SCHEMA: &str = "room-lease.v1";

/// How far the clock may drift from the time since boot between two looks.
pub const CLOCK_SLACK_SECS: i64 = 300;

/// Bytes in a GiB.
pub const GIB: u64 = 1 << 30;
const DAY: i64 = 86_400;

/// What kind of holder took a lease.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OwnerKind {
    /// A lane.
    Lane,
    /// An agent session.
    Session,
    /// A job.
    Job,
    /// A person.
    Person,
}

/// Who took a lease.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Owner {
    /// Its kind.
    pub kind: OwnerKind,
    /// Its name.
    pub name: String,
}

impl std::fmt::Display for Owner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let kind = match self.kind {
            OwnerKind::Lane => "lane",
            OwnerKind::Session => "session",
            OwnerKind::Job => "job",
            OwnerKind::Person => "person",
        };
        write!(f, "{kind} {}", self.name)
    }
}

/// What ends a lease.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", tag = "kind")]
pub enum Until {
    /// The job's process has exited. Pid, start and boot name one process.
    Job {
        /// Process id.
        pid: i64,
        /// Its start, in clock ticks since boot.
        start: u64,
        /// The boot it runs in.
        boot: String,
    },
    /// The branch is merged.
    BranchMerged {
        /// A folder of the repository on this machine.
        repo: String,
        /// The branch.
        branch: String,
        /// The commit it pointed to when the lease was taken.
        tip: String,
        /// Whether it had a commit then that the trunk lacked. A branch
        /// without one looks merged from the start.
        own_commit: bool,
    },
    /// This many days have passed since the lease was taken.
    Days {
        /// The days.
        days: u32,
    },
    /// Never; the lease's `why` says why.
    Keep,
}

/// How far a lease's removal has come.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Phase {
    /// The folder is in place.
    #[default]
    Held,
    /// Every proof held once and the removal has begun.
    Ending,
}

/// One lease.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lease {
    /// [`LEASE_SCHEMA`].
    pub schema: String,
    /// The lease's name, also its file name.
    pub id: String,
    /// Who took it.
    pub owner: Owner,
    /// The folder, absolute.
    pub path: String,
    /// The folder's device.
    pub device: u64,
    /// The folder's inode.
    pub inode: u64,
    /// The user the folder belongs to.
    pub uid: u32,
    /// The room asked for, GiB.
    pub gib: u64,
    /// When it was taken, seconds since the epoch.
    pub taken_at: i64,
    /// What ends it.
    pub until: Until,
    /// Why it was taken.
    pub why: String,
    /// How far its removal has come.
    #[serde(default)]
    pub phase: Phase,
    /// Where the folder came from and when it goes, in phase `ending`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ending: Option<Ending>,
    /// What the folder holds; absent for a lease written before there was
    /// this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<Content>,
    /// The node of a work graph it serves, `<graph>/<node id>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node: Option<String>,
    /// The work it is for has not started yet. Its `until` is then what an
    /// older version keeps the folder by.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub starting: Option<Starting>,
}

/// What a leased folder holds, which says what its removal would lose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Content {
    /// Work that exists nowhere else.
    Work,
    /// What can be made again from what exists elsewhere.
    Remake,
    /// A cache.
    Cache,
    /// Kept whatever happens.
    Keep,
    /// A word this version does not know; it protects the folder.
    Other(String),
}

impl Content {
    /// The word written.
    pub fn word(&self) -> &str {
        match self {
            Content::Work => "work",
            Content::Remake => "remake",
            Content::Cache => "cache",
            Content::Keep => "keep",
            Content::Other(w) => w,
        }
    }

    /// The content a word names; an unknown word is kept as it is.
    pub fn from_word(w: &str) -> Self {
        match w {
            "work" => Content::Work,
            "remake" => Content::Remake,
            "cache" => Content::Cache,
            "keep" => Content::Keep,
            other => Content::Other(other.to_owned()),
        }
    }
}

impl Serialize for Content {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.word())
    }
}

impl<'de> Deserialize<'de> for Content {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let w = String::deserialize(d)?;
        Ok(Self::from_word(&w))
    }
}

/// How long the work of a lease in [`Starting`] has to start, seconds.
pub const STARTING_SECS: i64 = 600;

/// A lease taken before its work starts: the process that starts it, and
/// the time since boot by which it has started.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Starting {
    /// Process id of the starter.
    pub pid: i64,
    /// Its start, in clock ticks since boot.
    pub start: u64,
    /// The boot it runs in.
    pub boot: String,
    /// Seconds since boot by which the work has started.
    pub by_uptime: i64,
}

/// What [`adopt`] came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Adopted {
    /// The lease as it is to be written.
    Now(Box<Lease>),
    /// The same process has it already; nothing changes.
    Already,
}

/// The lease once the process `by` runs the work it was taken for: it lasts
/// until `by` ends, and is no longer starting. The same process adopting it
/// again changes nothing. Refused when `by` is not a process, when the
/// lease does not wait for its work to start, when its removal has begun,
/// or when it was taken in another boot than `by` runs in.
pub fn adopt(l: &Lease, by: &Until) -> Result<Adopted, String> {
    let Until::Job { boot, .. } = by else {
        return Err("only a process can run the work".to_owned());
    };
    if l.until == *by && l.starting.is_none() {
        return Ok(Adopted::Already);
    }
    if l.phase == Phase::Ending {
        return Err("its removal has begun".to_owned());
    }
    let Some(s) = &l.starting else {
        return Err("it does not wait for its work to start".to_owned());
    };
    if s.boot != *boot {
        return Err("it was taken before this machine last started".to_owned());
    }
    Ok(Adopted::Now(Box::new(Lease {
        until: by.clone(),
        starting: None,
        ..l.clone()
    })))
}

/// A folder put aside under another name, to be removed later.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ending {
    /// The path it had.
    pub from: String,
    /// When it may be removed, seconds since the epoch.
    pub goes_at: i64,
    /// Its removal has begun, so there is no way back.
    #[serde(default)]
    pub removing: bool,
}

/// Section `room` of the user config.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// The keeper ends leases on this machine: puts the folders aside and
    /// removes them after the grace time.
    pub end: bool,
    /// Hours between putting a folder aside and removing it.
    pub grace_hours: u32,
    /// A folder whose lease says it holds work may end too; without this
    /// only what can be made again goes.
    pub end_work: bool,
    /// The caches of this machine and the size each may grow to.
    pub caches: Vec<Cache>,
    /// The keeper plans this machine's free room a minute apart and logs
    /// it (design 53.6); it acts on nothing.
    pub plan: bool,
}

/// A cache named in section `room` of the user config: a folder that is
/// made again when it is gone, and may go once it is over its size.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cache {
    /// Its name; its lease is `cache-<name>`.
    pub name: String,
    /// The folder: absolute, or below the home folder as `~/`.
    pub path: String,
    /// The most it may hold, GiB; also the room its lease promises.
    pub gib: u64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            end: false,
            grace_hours: 24,
            end_work: false,
            caches: Vec::new(),
            plan: false,
        }
    }
}

impl Config {
    /// What is wrong with it.
    pub fn check(&self) -> Result<(), String> {
        if !(1..=720).contains(&self.grace_hours) {
            return Err("room.grace_hours must be from 1 to 720".to_owned());
        }
        let mut names = BTreeSet::new();
        let mut paths = BTreeSet::new();
        for c in &self.caches {
            let at = format!("room.caches {:?}", c.name);
            if !crate::fleet::lane_name_ok(&c.name) || c.name.len() > 90 {
                return Err(format!(
                    "{at}: a name has at most 90 letters, digits, `-`, `_` and `.`"
                ));
            }
            if !(c.path.starts_with('/') || c.path.starts_with("~/")) {
                return Err(format!(
                    "{at}: path {:?} must be absolute or begin with ~/",
                    c.path
                ));
            }
            if c.gib == 0 {
                return Err(format!("{at}: gib must be above 0"));
            }
            if !names.insert(&c.name) || !paths.insert(&c.path) {
                return Err(format!("{at}: a name or path is named twice"));
            }
        }
        Ok(())
    }
}

/// Read a lease file. A half-written one, an unknown version, and one whose
/// fields could not name a folder are errors, never a lease with gaps.
pub fn parse(text: &str) -> Result<Lease, String> {
    let l: Lease = serde_json::from_str(text).map_err(|e| format!("not a whole lease: {e}"))?;
    if l.schema != LEASE_SCHEMA {
        return Err(format!("version {:?}, not {LEASE_SCHEMA}", l.schema));
    }
    if l.id.is_empty() {
        return Err("no id".to_owned());
    }
    let climbs = l.path.split('/').any(|c| c == "..");
    if !l.path.starts_with('/') || climbs || l.path.trim_matches('/').is_empty() {
        return Err(format!("{:?} is not the full path of a folder", l.path));
    }
    if l.until == Until::Keep && l.why.trim().is_empty() {
        return Err("keep without a reason".to_owned());
    }
    Ok(l)
}

/// What was read about a job's process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobSeen {
    /// The pid lives; its start, in clock ticks since boot.
    Alive {
        /// Start ticks.
        start: u64,
    },
    /// No such process.
    Gone,
}

/// The clock now, or at the keeper's last look.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clock {
    /// Seconds since the epoch.
    pub wall: i64,
    /// Seconds since boot.
    pub uptime: i64,
    /// The boot; empty when it could not be read.
    pub boot: String,
}

/// A folder's identity on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Identity {
    /// Device.
    pub device: u64,
    /// Inode.
    pub inode: u64,
    /// User.
    pub uid: u32,
}

/// One git tree inside the folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tree {
    /// Its path.
    pub path: String,
    /// Changed, untracked and ignored files; ignored files under a
    /// `CACHEDIR.TAG` are left out. Or why they could not be read.
    pub files_only_here: Result<Vec<String>, String>,
    /// Commits of any branch, stash or detached head that are on no remote,
    /// or why that could not be read.
    pub commits_only_here: Result<usize, String>,
    /// Worktrees outside the folder that use this repository, or why they
    /// could not be read.
    pub used_from_outside: Result<Vec<String>, String>,
}

/// What the process table says about one folder.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Processes {
    /// Processes with a file, a mapped file or their current directory
    /// inside.
    pub using: Vec<String>,
    /// Processes of the keeper's user that could not be read.
    pub unread: Vec<String>,
    /// The same, of programs [`uses_no_folder`] names.
    pub passed_over: Vec<String>,
    /// How many processes of other users could not be read.
    pub others_unread: usize,
}

/// Whether a program hides its open files from its own user and works in no
/// folder of a job: the agents that hold keys, and what a login leaves
/// running. `args` is its command line.
pub fn uses_no_folder(name: &str, args: &str) -> bool {
    match name {
        "ssh-agent" | "gpg-agent" | "(sd-pam)" | "sshd" | "sshd-session" => true,
        "systemd" => args.split_whitespace().any(|a| a == "--user"),
        _ => false,
    }
}

/// Everything read about a leased folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facts {
    /// The keeper's user.
    pub me: u32,
    /// The clock now.
    pub now: Clock,
    /// The system reports the clock as synchronised.
    pub clock_synced: bool,
    /// The clock at the keeper's last look, when there was one.
    pub last_look: Option<Clock>,
    /// The job's process, for a `job` lease.
    pub job: Result<JobSeen, String>,
    /// The branch, for a `branch-merged` lease.
    pub merge: MergeState,
    /// The commit that branch points to now, or why it could not be read.
    pub tip: Result<String, String>,
    /// Whether a commit was made on a merged branch after the lease was
    /// taken, or why that could not be read. One that only followed the
    /// trunk or the branch it was begun on had none.
    pub own_commit: Result<bool, String>,
    /// The folder's identity, or why it could not be read.
    pub identity: Result<Identity, String>,
    /// The path with every link resolved.
    pub real_path: String,
    /// File systems mounted inside the folder, or why they could not be read.
    pub mounts_inside: Result<Vec<String>, String>,
    /// Who holds the lease's lock, or why it could not be tried.
    pub lock: Result<Option<String>, String>,
    /// Who has a file open inside, or why there is no process table.
    pub open: Result<Processes, String>,
    /// Containers that mount the folder, a part of it or a folder above it,
    /// or why they could not be read.
    pub containers: Result<Vec<String>, String>,
    /// Other leased folders inside this one.
    pub leased_inside: Vec<String>,
    /// The git trees inside, or why the folder could not be searched.
    pub trees: Result<Vec<Tree>, String>,
    /// Links inside that lead out of the folder.
    pub links_out: usize,
    /// `room.end_work`: a folder that holds work may end.
    pub work_may_go: bool,
    /// For a cache named in `room.caches`: its size and what it uses.
    pub cache: Option<CacheUse>,
}

/// What a cache may hold and what it holds now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CacheUse {
    /// Its size from `room.caches`, GiB.
    pub gib: u64,
    /// What its folder uses.
    pub used: crate::resource::Use,
}

/// The decision for one folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case", tag = "answer")]
pub enum Decision {
    /// The lease still runs.
    Keep {
        /// What it waits for.
        why: String,
    },
    /// The lease is over and nothing is lost.
    End {
        /// Every proof, in words, for the log.
        proofs: Vec<String>,
    },
    /// The folder stays although nothing says the lease still runs.
    Stays {
        /// Every reason, the first found first.
        because: Vec<String>,
    },
}

/// Why the clock cannot be used, if it cannot.
pub fn clock_doubt(f: &Facts, taken_at: i64) -> Option<String> {
    if !f.clock_synced {
        return Some("the clock is not synchronised".to_owned());
    }
    if f.now.wall < taken_at {
        return Some("the clock stands before the lease was taken".to_owned());
    }
    let last = f.last_look.as_ref()?;
    if f.now.wall < last.wall {
        return Some("the clock went back since the last look".to_owned());
    }
    let passed = f.now.wall.saturating_sub(last.wall);
    let ran = f.now.uptime.saturating_sub(last.uptime);
    (f.now.boot == last.boot && passed.saturating_sub(ran).saturating_abs() > CLOCK_SLACK_SECS)
        .then(|| format!("the clock moved {passed} s while the machine ran {ran} s"))
}

/// Whether the lease's end has come.
enum End {
    Come(String),
    NotYet(String),
    Unknown(String),
}

fn end_of(l: &Lease, f: &Facts) -> End {
    match &l.until {
        Until::Keep => End::NotYet(format!("kept: {}", l.why)),
        Until::Job { pid, start, boot } => {
            if f.now.boot.is_empty() {
                return End::Unknown(format!(
                    "could not see whether job {pid} runs (the boot id cannot be read)"
                ));
            }
            if *boot != f.now.boot {
                return End::Come(format!("job {pid} ran before the last restart"));
            }
            match &f.job {
                Err(e) => End::Unknown(format!("could not see whether job {pid} runs ({e})")),
                Ok(JobSeen::Alive { start: s }) if s == start => {
                    End::NotYet(format!("job {pid} runs"))
                }
                Ok(_) => End::Come(format!("job {pid} has exited")),
            }
        }
        Until::BranchMerged {
            branch,
            tip,
            own_commit,
            ..
        } => match &f.merge {
            MergeState::Merged { how, .. } => {
                let merged = || End::Come(format!("{branch} is merged: {how}"));
                match (&f.tip, &f.own_commit) {
                    _ if *own_commit => merged(),
                    (Ok(now), _) if now == tip => End::NotYet(format!(
                        "{branch} has not moved since the lease was taken, so nothing of it was merged"
                    )),
                    (Ok(_), Ok(true)) => merged(),
                    (Ok(_), Ok(false)) => End::NotYet(format!(
                        "{branch} only followed other branches and never had a commit of its own"
                    )),
                    (Err(e), _) => {
                        End::Unknown(format!("could not see where {branch} points ({e})"))
                    }
                    (_, Err(e)) => End::Unknown(format!(
                        "could not see whether {branch} had a commit of its own ({e})"
                    )),
                }
            }
            MergeState::Unmerged { commits, against } => {
                End::NotYet(format!("{branch} has {commits} commit(s) not in {against}"))
            }
            MergeState::Unknown { why } => {
                End::Unknown(format!("could not see whether {branch} is merged ({why})"))
            }
        },
        Until::Days { days } => {
            if let Some(d) = clock_doubt(f, l.taken_at) {
                return End::Unknown(d);
            }
            let left = l
                .taken_at
                .saturating_add(i64::from(*days).saturating_mul(DAY))
                .saturating_sub(f.now.wall);
            if left > 0 {
                End::NotYet(format!("{} h of {days} day(s) left", (left + 3599) / 3600))
            } else {
                End::Come(format!("{days} day(s) are up"))
            }
        }
    }
}

/// Whether the time a folder is put aside for is over.
fn grace(l: &Lease, f: &Facts) -> End {
    let Some(e) = &l.ending else {
        return End::Unknown("its lease does not say where the folder came from".to_owned());
    };
    if e.removing {
        return End::Come("its removal was cut short and goes on".to_owned());
    }
    if let Some(d) = clock_doubt(f, l.taken_at) {
        return End::Unknown(d);
    }
    let left = e.goes_at.saturating_sub(f.now.wall);
    if left > 0 {
        End::NotYet(format!(
            "put aside from {}; it goes in {} h",
            e.from,
            (left + 3599) / 3600
        ))
    } else {
        End::Come("the time it was put aside for is over".to_owned())
    }
}

/// What the proofs found: reasons to stay, and what was proven.
#[derive(Default)]
struct Findings {
    stays: Vec<String>,
    proofs: Vec<String>,
}

impl Findings {
    /// An empty list is the proof; anything in it, or a failure to read it,
    /// is a reason to stay.
    fn none_of(&mut self, seen: &Result<Vec<String>, String>, bad: &str, good: &str) {
        match seen {
            Ok(v) if v.is_empty() => self.proofs.push(good.to_owned()),
            Ok(v) => self.stays.push(format!("{bad}: {}", some(v))),
            Err(e) => self.stays.push(format!("could not check for {bad} ({e})")),
        }
    }
}

/// The first three of a list.
fn some(v: &[String]) -> String {
    let mut s = v.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
    if v.len() > 3 {
        s.push_str(&format!(", and {} more", v.len() - 3));
    }
    s
}

/// The proofs that the folder is the leased one and nobody uses it.
fn unused(l: &Lease, f: &Facts, x: &mut Findings) {
    match &f.identity {
        Err(e) => x.stays.push(format!("could not read the folder ({e})")),
        Ok(i) if (i.device, i.inode, i.uid) != (l.device, l.inode, l.uid) => {
            x.stays
                .push("another folder stands at the leased path".to_owned());
        }
        Ok(i) if i.uid != f.me => x.stays.push("it belongs to another user".to_owned()),
        Ok(_) => x.proofs.push("it is the leased folder".to_owned()),
    }
    if f.real_path != l.path {
        x.stays
            .push(format!("its path runs through a link to {}", f.real_path));
    }
    x.none_of(
        &f.mounts_inside,
        "file systems mounted inside",
        "nothing is mounted inside",
    );
    match &f.lock {
        Ok(None) => x.proofs.push("nobody holds its lock".to_owned()),
        Ok(Some(who)) => x.stays.push(format!("{who} holds its lock")),
        Err(e) => x.stays.push(format!("could not try its lock ({e})")),
    }
    unopened(&f.open, x);
    x.none_of(
        &f.containers,
        "containers that mount it",
        "no container mounts it",
    );
    if !f.leased_inside.is_empty() {
        x.stays.push(format!(
            "other leased folders lie inside: {}",
            some(&f.leased_inside)
        ));
    }
}

/// The proof that no process has a file open inside, with who was not read.
fn unopened(open: &Result<Processes, String>, x: &mut Findings) {
    let p = match open {
        Ok(p) => p,
        Err(e) => {
            x.stays.push(format!(
                "could not check for processes with a file open inside ({e})"
            ));
            return;
        }
    };
    if !p.using.is_empty() {
        x.stays.push(format!(
            "processes with a file open inside: {}",
            some(&p.using)
        ));
    }
    if !p.unread.is_empty() {
        x.stays.push(format!(
            "processes of this user that cannot be read: {}",
            some(&p.unread)
        ));
    }
    if p.using.is_empty() && p.unread.is_empty() {
        let mut s = "no process that can be read has a file open inside".to_owned();
        if !p.passed_over.is_empty() {
            s.push_str(&format!(
                "; not read, and known to use no folder: {}",
                p.passed_over.join(", ")
            ));
        }
        if p.others_unread > 0 {
            s.push_str(&format!(
                "; {} process(es) of other users could not be read",
                p.others_unread
            ));
        }
        x.proofs.push(s);
    }
}

/// The proofs that git has everything the folder's trees hold.
fn nothing_lost(f: &Facts, x: &mut Findings) {
    let trees = match &f.trees {
        Ok(t) => t,
        Err(e) => {
            x.stays
                .push(format!("could not look for git trees inside ({e})"));
            return;
        }
    };
    let before = x.stays.len();
    for t in trees {
        match &t.files_only_here {
            Ok(v) if v.is_empty() => {}
            Ok(v) => x.stays.push(format!(
                "{}: {} file(s) the repository lacks: {}",
                t.path,
                v.len(),
                some(v)
            )),
            Err(e) => x
                .stays
                .push(format!("{}: could not read its files' state ({e})", t.path)),
        }
        match &t.commits_only_here {
            Ok(0) => {}
            Ok(n) => x.stays.push(format!("{}: {n} unpushed commit(s)", t.path)),
            Err(e) => x
                .stays
                .push(format!("{}: could not compare its commits ({e})", t.path)),
        }
        match &t.used_from_outside {
            Ok(v) if v.is_empty() => {}
            Ok(v) => x.stays.push(format!(
                "{}: worktrees elsewhere use it: {}",
                t.path,
                some(v)
            )),
            Err(e) => x
                .stays
                .push(format!("{}: could not list its worktrees ({e})", t.path)),
        }
    }
    if x.stays.len() == before {
        x.proofs.push(format!(
            "{} git tree(s) hold nothing the repository lacks",
            trees.len()
        ));
    }
}

/// Decide one folder. `lease` is `None` for a folder without one, and an
/// error for a lease file that could not be read.
pub fn decide(lease: Option<&Result<Lease, String>>, f: &Facts) -> Decision {
    let l = match lease {
        None => {
            return Decision::Stays {
                because: vec!["no lease".to_owned()],
            };
        }
        Some(Err(e)) => {
            return Decision::Stays {
                because: vec![format!("its lease cannot be read ({e})")],
            };
        }
        Some(Ok(l)) => l,
    };
    if let Some(Content::Other(w)) = &l.content {
        return Decision::Stays {
            because: vec![format!("it holds {w:?}, which this version does not know")],
        };
    }
    if let Some(s) = starting(l, f) {
        return Decision::Keep { why: s };
    }
    let mut x = Findings::default();
    if l.phase == Phase::Ending {
        // Half of the folder may be gone, so git would call every removed
        // file a change; these proofs held before the removal began.
        x.proofs
            .push("its removal had begun with every proof".to_owned());
        match grace(l, f) {
            End::NotYet(why) => return Decision::Keep { why },
            End::Come(p) => x.proofs.push(p),
            End::Unknown(why) => x.stays.push(why),
        }
        unused(l, f, &mut x);
    } else {
        // A cache's end is its size, whatever its lease waits for.
        let end = if l.content == Some(Content::Cache) {
            over_size(f.cache)
        } else {
            end_of(l, f)
        };
        match end {
            End::NotYet(why) => return Decision::Keep { why },
            End::Come(p) => x.proofs.push(p),
            End::Unknown(why) => x.stays.push(why),
        }
        if let Err(why) = may_go(l.content.as_ref(), f.work_may_go) {
            x.stays.push(why);
        }
        unused(l, f, &mut x);
        nothing_lost(f, &mut x);
    }
    if !x.stays.is_empty() {
        return Decision::Stays { because: x.stays };
    }
    if f.links_out > 0 {
        x.proofs.push(format!(
            "{} link(s) lead out; the links go, what they point to stays",
            f.links_out
        ));
    }
    Decision::End { proofs: x.proofs }
}

/// Whether a cache is over its size: its end, in place of its lease's.
fn over_size(c: Option<CacheUse>) -> End {
    use crate::resource::Use;
    let tenths = |b: u64| {
        let t = b.saturating_mul(10) / GIB;
        format!("{}.{} GiB", t / 10, t % 10)
    };
    let Some(c) = c else {
        return End::Unknown(
            "it is a cache, which goes only above its size, and room.caches sets none for it"
                .to_owned(),
        );
    };
    let size = c.gib.saturating_mul(GIB);
    match c.used {
        Use::Known(u) | Use::AtLeast(u) if u > size => End::Come(format!(
            "the cache uses {}, over its size of {} GiB",
            tenths(u),
            c.gib
        )),
        Use::Known(u) => End::NotYet(format!("the cache uses {} of its {} GiB", tenths(u), c.gib)),
        Use::AtLeast(u) => End::NotYet(format!(
            "the cache uses at least {} of its {} GiB, as far as it was read",
            tenths(u),
            c.gib
        )),
        Use::Unknown => End::Unknown("the size of the cache cannot be read".to_owned()),
    }
}

/// Whether what a folder holds lets it go once its lease is over: what can
/// be made again does, and a cache over its size ([`over_size`]); work
/// only with `room.end_work`; what is to be kept, and a folder whose lease
/// does not say what it holds, never.
fn may_go(c: Option<&Content>, work_may_go: bool) -> Result<(), String> {
    match c {
        Some(Content::Remake | Content::Cache) => Ok(()),
        Some(Content::Work) if work_may_go => Ok(()),
        Some(Content::Work) => {
            Err("it holds work, which goes only with room.end_work: true".to_owned())
        }
        Some(Content::Keep) => Err("its lease says to keep it".to_owned()),
        Some(Content::Other(w)) => Err(format!("it holds {w:?}, which this version does not know")),
        None => Err("its lease does not say what it holds (content)".to_owned()),
    }
}

/// How many removals a machine lists, with none found wrong, before it
/// removes any (design 52.5).
pub const LISTED_FIRST: usize = 100;

/// One line of the record of listed removals, `room/listed.jsonl`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Listed {
    /// When, seconds since the epoch.
    pub at: i64,
    /// Listed, or found wrong.
    pub what: Said,
    /// The lease.
    pub lease: String,
    /// When the lease was taken; with its name it tells one lease from a
    /// later one of the same name.
    pub taken_at: i64,
    /// The folder.
    pub folder: String,
    /// The proofs it was listed with, or why it was wrong.
    #[serde(default)]
    pub why: Vec<String>,
}

/// What a line of the record says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Said {
    /// A removal every proof allowed, listed and not taken.
    Listed,
    /// A person found a listed removal wrong, or gave a folder back.
    Wrong,
}

/// Whether this machine may remove, from its record in the order written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Gate {
    /// [`LISTED_FIRST`] removals were listed since the last found wrong.
    Open,
    /// Not yet: how many were listed since the last one found wrong.
    Closed {
        /// Different leases listed since then.
        listed: usize,
        /// The last one found wrong, when there was one.
        wrong: Option<String>,
    },
}

/// The gate from the record: removals of different leases listed after the
/// last that was found wrong. One lease listed in many rounds counts once.
pub fn gate(record: &[Listed]) -> Gate {
    let last_wrong = record.iter().rposition(|r| r.what == Said::Wrong);
    let after = last_wrong.map_or(0, |i| i + 1);
    let listed: BTreeSet<(&str, i64)> = record[after..]
        .iter()
        .filter(|r| r.what == Said::Listed)
        .map(|r| (r.lease.as_str(), r.taken_at))
        .collect();
    if listed.len() >= LISTED_FIRST {
        Gate::Open
    } else {
        Gate::Closed {
            listed: listed.len(),
            wrong: last_wrong.map(|i| record[i].lease.clone()),
        }
    }
}

/// What a lease in [`Starting`] still waits for, while its work has time to
/// start in the same boot.
fn starting(l: &Lease, f: &Facts) -> Option<String> {
    let s = l.starting.as_ref()?;
    (s.boot == f.now.boot && f.now.uptime < s.by_uptime).then(|| {
        format!(
            "its work is starting: process {} has {}s left to start it",
            s.pid,
            s.by_uptime - f.now.uptime
        )
    })
}

/// Whether the holder of a lease may still write to its folder. Once the end
/// has come and nobody holds or uses the folder, the rest of its promise is
/// free, also while the folder itself has to stay.
pub fn may_still_write(l: &Lease, f: &Facts) -> bool {
    let none = |r: &Result<Vec<String>, String>| r.as_ref().is_ok_and(Vec::is_empty);
    !(matches!(end_of(l, f), End::Come(_))
        && f.lock == Ok(None)
        && (f.open.as_ref()).is_ok_and(|p| p.using.is_empty() && p.unread.is_empty())
        && none(&f.containers))
}

/// A lease as a promise of disk (52.6, 52.10): `used` is what its folder
/// was read to use, `writes` is [`may_still_write`] or what stands for it.
pub fn claim(l: &Lease, used: crate::resource::Use, writes: bool) -> crate::resource::Claim {
    crate::resource::Claim {
        id: l.id.clone(),
        amount: l.gib.saturating_mul(GIB),
        used,
        writes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: i64 = 1_000_000_000;

    fn lease(until: Until) -> Lease {
        Lease {
            schema: LEASE_SCHEMA.into(),
            id: "tests-7".into(),
            owner: Owner {
                kind: OwnerKind::Job,
                name: "tests-7".into(),
            },
            path: "/work/tests-7".into(),
            device: 1,
            inode: 42,
            uid: 1000,
            gib: 4,
            taken_at: T0,
            until,
            why: "a test checkout".into(),
            phase: Phase::Held,
            ending: None,
            // What can be made again, the one content that goes.
            content: Some(Content::Remake),
            node: None,
            starting: None,
        }
    }

    /// [`lease`] as a version before `content` wrote it.
    fn unsaid(until: Until) -> Lease {
        Lease {
            content: None,
            ..lease(until)
        }
    }

    fn job() -> Until {
        Until::Job {
            pid: 77,
            start: 500,
            boot: "b1".into(),
        }
    }

    fn merged() -> Until {
        Until::BranchMerged {
            repo: "example/repo".into(),
            branch: "feat/x".into(),
            tip: "a1".into(),
            own_commit: false,
        }
    }

    fn clock(wall: i64, uptime: i64) -> Clock {
        Clock {
            wall,
            uptime,
            boot: "b1".into(),
        }
    }

    fn tree() -> Tree {
        Tree {
            path: "/work/tests-7/repo".into(),
            files_only_here: Ok(vec![]),
            commits_only_here: Ok(0),
            used_from_outside: Ok(vec![]),
        }
    }

    /// Everything over, and every proof there.
    fn free() -> Facts {
        Facts {
            me: 1000,
            now: clock(T0 + 3 * DAY, 3 * DAY),
            clock_synced: true,
            last_look: Some(clock(T0 + 3 * DAY - 60, 3 * DAY - 60)),
            job: Ok(JobSeen::Gone),
            merge: MergeState::Merged {
                how: "every patch is in origin/main".into(),
                pr: None,
            },
            tip: Ok("b2".into()),
            own_commit: Ok(true),
            identity: Ok(Identity {
                device: 1,
                inode: 42,
                uid: 1000,
            }),
            real_path: "/work/tests-7".into(),
            mounts_inside: Ok(vec![]),
            lock: Ok(None),
            open: Ok(Processes::default()),
            containers: Ok(vec![]),
            leased_inside: vec![],
            trees: Ok(vec![tree()]),
            links_out: 0,
            work_may_go: false,
            cache: None,
        }
    }

    fn with(change: impl FnOnce(&mut Facts)) -> Facts {
        let mut f = free();
        change(&mut f);
        f
    }

    fn with_tree(change: impl FnOnce(&mut Tree)) -> Facts {
        let mut t = tree();
        change(&mut t);
        with(|f| f.trees = Ok(vec![tree(), t]))
    }

    fn used_by(who: &[&str]) -> Processes {
        Processes {
            using: who.iter().map(|s| (*s).to_owned()).collect(),
            ..Processes::default()
        }
    }

    fn no() -> String {
        "permission denied".into()
    }

    #[test]
    fn an_over_lease_with_every_proof_ends() {
        for until in [job(), merged(), Until::Days { days: 3 }] {
            let d = decide(Some(&Ok(lease(until.clone()))), &free());
            assert!(matches!(d, Decision::End { .. }), "{until:?}: {d:?}");
        }
    }

    #[test]
    fn a_running_lease_is_kept() {
        let runs = |s| with(|f| f.job = Ok(JobSeen::Alive { start: s }));
        let unmerged = with(|f| {
            f.merge = MergeState::Unmerged {
                commits: 2,
                against: "origin/main".into(),
            };
        });
        for (until, facts, says) in [
            (job(), runs(500), "job 77 runs"),
            (merged(), unmerged, "2 commit(s) not in origin/main"),
            (Until::Days { days: 4 }, free(), "24 h of 4 day(s) left"),
            (Until::Keep, free(), "kept: a test checkout"),
        ] {
            match decide(Some(&Ok(lease(until))), &facts) {
                Decision::Keep { why } => assert!(why.contains(says), "{why}"),
                d => panic!("{says}: {d:?}"),
            }
        }
        // The pid lives again as another process, or the machine restarted.
        for facts in [runs(900), {
            let mut f = runs(500);
            f.now.boot = "b2".into();
            f
        }] {
            let d = decide(Some(&Ok(lease(job()))), &facts);
            assert!(matches!(d, Decision::End { .. }), "{d:?}");
        }
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn one_missing_proof_and_the_folder_stays() {
        let cases: Vec<(&str, Facts, &str)> = vec![
            (
                "held by a lock",
                with(|f| f.lock = Ok(Some("pid 9".into()))),
                "pid 9 holds its lock",
            ),
            (
                "lock not tried",
                with(|f| f.lock = Err(no())),
                "could not try its lock",
            ),
            (
                "open file",
                with(|f| f.open = Ok(used_by(&["9 tail"]))),
                "file open inside: 9 tail",
            ),
            (
                "processes not all read",
                with(|f| f.open = Err(no())),
                "could not check for processes",
            ),
            (
                "container mount",
                with(|f| f.containers = Ok(vec!["db".into()])),
                "containers that mount it: db",
            ),
            (
                "containers not read",
                with(|f| f.containers = Err(no())),
                "could not check for containers",
            ),
            (
                "unpushed commit",
                with_tree(|t| t.commits_only_here = Ok(1)),
                "1 unpushed commit(s)",
            ),
            (
                "commits not compared",
                with_tree(|t| t.commits_only_here = Err(no())),
                "could not compare its commits",
            ),
            (
                "file the repository lacks",
                with_tree(|t| t.files_only_here = Ok(vec!["notes.txt".into()])),
                "the repository lacks: notes.txt",
            ),
            (
                "git status failed",
                with_tree(|t| t.files_only_here = Err(no())),
                "could not read its files' state",
            ),
            (
                "a worktree outside uses it",
                with_tree(|t| t.used_from_outside = Ok(vec!["/other".into()])),
                "worktrees elsewhere use it: /other",
            ),
            (
                "trees not found",
                with(|f| f.trees = Err(no())),
                "could not look for git trees",
            ),
            (
                "path leads out by a link",
                with(|f| f.real_path = "/elsewhere/data".into()),
                "through a link to /elsewhere/data",
            ),
            (
                "another folder at the path",
                with(|f| {
                    f.identity = Ok(Identity {
                        device: 1,
                        inode: 43,
                        uid: 1000,
                    });
                }),
                "another folder stands",
            ),
            (
                "another user's keeper",
                with(|f| f.me = 1001),
                "belongs to another user",
            ),
            (
                "folder not read",
                with(|f| f.identity = Err(no())),
                "could not read the folder",
            ),
            (
                "another file system inside",
                with(|f| f.mounts_inside = Ok(vec!["/work/tests-7/m".into()])),
                "mounted inside: /work/tests-7/m",
            ),
            (
                "process table not read",
                with(|f| f.job = Err(no())),
                "could not see whether job 77 runs",
            ),
        ];
        for (name, facts, says) in cases {
            match decide(Some(&Ok(lease(job()))), &facts) {
                Decision::Stays { because } => {
                    assert_eq!(because.len(), 1, "{name}: {because:?}");
                    assert!(because[0].contains(says), "{name}: {because:?}");
                }
                d => panic!("{name}: {d:?}"),
            }
        }
    }

    #[test]
    fn every_reason_is_listed() {
        let f = with(|f| {
            f.lock = Ok(Some("pid 9".into()));
            f.open = Ok(used_by(&["1 sh", "2 sh", "3 sh", "4 sh", "5 sh"]));
        });
        assert_eq!(
            decide(Some(&Ok(lease(job()))), &f),
            Decision::Stays {
                because: vec![
                    "pid 9 holds its lock".into(),
                    "processes with a file open inside: 1 sh, 2 sh, 3 sh, and 2 more".into(),
                ]
            }
        );
    }

    #[test]
    fn a_branch_ends_its_lease_only_with_a_merged_commit_of_its_own() {
        let merge = |commits| match commits {
            0 => free().merge,
            n => MergeState::Unmerged {
                commits: n,
                against: "origin/main".into(),
            },
        };
        let no = Err("cannot be read");
        // Whether it had a commit of its own when leased, commits the trunk
        // lacks now, where it points now, whether it ever had a commit of
        // its own, the answer.
        let table = [
            (false, 0, Ok("a1"), Ok(false), "keep"),
            (false, 0, Ok("a1"), Ok(true), "keep"),
            (false, 0, Ok("b2"), Ok(true), "end"),
            (false, 0, Ok("b2"), Ok(false), "keep"),
            (false, 0, Ok("b2"), Err("cannot be read"), "stays"),
            (false, 0, no, Ok(true), "stays"),
            (false, 2, Ok("b2"), Ok(true), "keep"),
            (true, 0, Ok("a1"), Ok(true), "end"),
            (true, 0, Ok("b2"), Ok(true), "end"),
            (true, 2, Ok("a1"), Ok(true), "keep"),
        ];
        for (at_lease, commits, tip, own, want) in table {
            let mut l = lease(merged());
            if let Until::BranchMerged { own_commit, .. } = &mut l.until {
                *own_commit = at_lease;
            }
            let f = with(|f| {
                f.merge = merge(commits);
                f.tip = tip.map(str::to_owned).map_err(str::to_owned);
                f.own_commit = own.map_err(str::to_owned);
            });
            let got = match decide(Some(&Ok(l)), &f) {
                Decision::Keep { .. } => "keep",
                Decision::End { .. } => "end",
                Decision::Stays { .. } => "stays",
            };
            assert_eq!(got, want, "{at_lease} {commits} {tip:?} {own:?}");
        }
    }

    #[test]
    fn only_named_programs_may_stay_unread() {
        for (name, args, want) in [
            ("ssh-agent", "ssh-agent -s", true),
            ("gpg-agent", "gpg-agent --supervised", true),
            ("(sd-pam)", "(sd-pam)", true),
            ("sshd-session", "sshd-session: a@pts/1", true),
            ("systemd", "/usr/lib/systemd/systemd --user", true),
            ("systemd", "/usr/lib/systemd/systemd", false),
            ("sftp-server", "/usr/lib/openssh/sftp-server", false),
            ("ssh-agent2", "", false),
        ] {
            assert_eq!(uses_no_folder(name, args), want, "{name} {args}");
        }
        let seen = |unread: &[&str]| {
            with(|f| {
                f.open = Ok(Processes {
                    unread: unread.iter().map(|s| (*s).to_owned()).collect(),
                    passed_over: vec!["ssh-agent (12)".into()],
                    others_unread: 7,
                    ..Processes::default()
                });
            })
        };
        let Decision::End { proofs } = decide(Some(&Ok(lease(job()))), &seen(&[])) else {
            panic!("a named program blocks");
        };
        let all = proofs.join("\n");
        assert!(all.contains("ssh-agent (12)"), "{all}");
        assert!(all.contains("7 process(es) of other users"), "{all}");
        let Decision::Stays { because } = decide(Some(&Ok(lease(job()))), &seen(&["editor (9)"]))
        else {
            panic!("an unread process does not block");
        };
        assert!(because[0].contains("editor (9)"), "{because:?}");
    }

    #[test]
    fn without_the_boot_id_no_job_reads_as_gone() {
        let f = with(|f| f.now.boot = String::new());
        let d = decide(Some(&Ok(lease(job()))), &f);
        assert!(matches!(d, Decision::Stays { .. }), "{d:?}");
    }

    #[test]
    fn a_leased_folder_inside_holds_the_outer_one() {
        let f = with(|f| f.leased_inside = vec!["/work/tests-7/in (lease in)".into()]);
        let d = decide(Some(&Ok(lease(job()))), &f);
        assert!(matches!(d, Decision::Stays { .. }), "{d:?}");
    }

    #[test]
    fn unknown_merge_state_stays() {
        let f = with(|f| {
            f.merge = MergeState::Unknown {
                why: "fetch failed".into(),
            };
        });
        let d = decide(Some(&Ok(lease(merged()))), &f);
        assert!(matches!(d, Decision::Stays { .. }), "{d:?}");
    }

    #[test]
    fn a_folder_without_a_lease_is_never_removed() {
        assert_eq!(
            decide(None, &free()),
            Decision::Stays {
                because: vec!["no lease".into()]
            }
        );
    }

    #[test]
    fn a_half_written_lease_ends_nothing() {
        let whole = serde_json::to_string(&lease(job())).unwrap();
        assert_eq!(parse(&whole).unwrap(), lease(job()));
        for cut in 0..whole.len() {
            let read = parse(&whole[..cut]);
            assert!(read.is_err(), "cut at {cut}");
            let d = decide(Some(&read), &free());
            assert!(matches!(d, Decision::Stays { .. }), "cut at {cut}: {d:?}");
        }
    }

    #[test]
    fn a_lease_that_names_no_folder_is_refused() {
        let bad = |change: fn(&mut Lease)| {
            let mut l = lease(Until::Keep);
            change(&mut l);
            parse(&serde_json::to_string(&l).unwrap()).unwrap_err()
        };
        assert!(bad(|l| l.schema = "room-lease.v9".into()).contains("version"));
        assert!(bad(|l| l.path = "work/x".into()).contains("full path"));
        assert!(bad(|l| l.path = "/".into()).contains("full path"));
        assert!(bad(|l| l.path = "/work/../etc".into()).contains("full path"));
        assert!(bad(|l| l.why = " ".into()).contains("without a reason"));
        assert!(bad(|l| l.id = String::new()).contains("no id"));
    }

    #[test]
    fn a_wrong_clock_ends_no_days() {
        let cases: Vec<(&str, Facts)> = vec![
            ("not synchronised", with(|f| f.clock_synced = false)),
            ("before the lease", with(|f| f.now.wall = T0 - 1)),
            ("back since the last look", with(|f| f.now.wall -= DAY / 24)),
            ("a year ahead", with(|f| f.now.wall += 365 * DAY)),
        ];
        for (name, f) in cases {
            let days = decide(Some(&Ok(lease(Until::Days { days: 1 }))), &f);
            assert!(matches!(days, Decision::Stays { .. }), "{name}: {days:?}");
            // A job's end does not read the clock.
            let by_job = decide(Some(&Ok(lease(job()))), &f);
            assert!(matches!(by_job, Decision::End { .. }), "{name}: {by_job:?}");
        }
    }

    #[test]
    fn links_inside_that_lead_out_are_named_in_the_proof() {
        let f = with(|f| f.links_out = 2);
        match decide(Some(&Ok(lease(job()))), &f) {
            Decision::End { proofs } => assert!(
                proofs.iter().any(|p| p.starts_with("2 link(s) lead out")),
                "{proofs:?}"
            ),
            d => panic!("{d:?}"),
        }
    }

    #[test]
    fn a_removal_cut_short_goes_on_unless_somebody_uses_the_folder() {
        let mut l = lease(job());
        l.phase = Phase::Ending;
        l.ending = Some(Ending {
            from: "/was".into(),
            goes_at: i64::MAX,
            removing: true,
        });
        let half = with_tree(|t| t.files_only_here = Ok(vec!["gone.rs".into()]));
        let d = decide(Some(&Ok(l.clone())), &half);
        assert!(matches!(d, Decision::End { .. }), "{d:?}");
        let used = with(|f| f.open = Ok(used_by(&["9 sh"])));
        let d = decide(Some(&Ok(l)), &used);
        assert!(matches!(d, Decision::Stays { .. }), "{d:?}");
    }

    #[test]
    fn a_folder_put_aside_goes_when_its_time_is_over_and_the_clock_is_sure() {
        let mut l = lease(job());
        l.phase = Phase::Ending;
        let d = decide(Some(&Ok(l.clone())), &free());
        assert!(matches!(d, Decision::Stays { .. }), "{d:?}");
        let now = free().now.wall;
        let mut at = |goes_at, f: &Facts| {
            l.ending = Some(Ending {
                from: "/was".into(),
                goes_at,
                removing: false,
            });
            decide(Some(&Ok(l.clone())), f)
        };
        let d = at(now + 7200, &free());
        assert!(
            matches!(&d, Decision::Keep { why } if why.contains("2 h")),
            "{d:?}"
        );
        let d = at(now, &free());
        assert!(matches!(d, Decision::End { .. }), "{d:?}");
        let d = at(now, &with(|f| f.clock_synced = false));
        assert!(matches!(d, Decision::Stays { .. }), "{d:?}");
    }

    #[test]
    fn a_lease_written_before_folders_were_put_aside_still_reads() {
        let mut v = serde_json::to_value(lease(job())).unwrap();
        assert!(v.get("ending").is_none(), "{v}");
        v["phase"] = "held".into();
        assert_eq!(parse(&v.to_string()).unwrap().ending, None);
    }

    #[test]
    fn a_folder_that_only_stays_promises_nothing_more() {
        let l = lease(job());
        let writes = |f: &Facts| may_still_write(&l, f);
        assert!(!writes(&free()));
        assert!(!writes(&with_tree(|t| t.commits_only_here = Ok(1))));
        assert!(writes(&with(|f| f.job = Ok(JobSeen::Alive { start: 500 }))));
        assert!(writes(&with(|f| f.job = Err(no()))));
        assert!(writes(&with(|f| f.lock = Ok(Some("pid 9".into())))));
        assert!(writes(&with(|f| f.open = Err(no()))));
        assert!(writes(&with(|f| f.containers = Ok(vec!["db".into()]))));
    }

    #[test]
    fn promised_room_is_not_promised_twice() {
        use crate::resource::{Kind, Reading, Use};
        let claim = |gib, used, writes| {
            let mut l = lease(job());
            l.gib = gib;
            claim(&l, used, writes)
        };
        for (name, claims, left) in [
            ("no leases", vec![], Ok(20)),
            (
                "nothing written yet",
                vec![claim(8, Use::Known(0), true)],
                Ok(12),
            ),
            (
                "half written",
                vec![claim(8, Use::Known(4 * GIB), true)],
                Ok(16),
            ),
            (
                "half read",
                vec![claim(8, Use::AtLeast(4 * GIB), true)],
                Ok(16),
            ),
            (
                "past its promise",
                vec![claim(8, Use::Known(9 * GIB), true)],
                Ok(20),
            ),
            ("over", vec![claim(8, Use::Unknown, false)], Ok(20)),
            (
                "two jobs",
                vec![claim(8, Use::Known(0), true), claim(8, Use::Known(0), true)],
                Ok(4),
            ),
            (
                "more than there is",
                vec![claim(u64::MAX, Use::Known(0), true)],
                Ok(0),
            ),
            (
                "use unknown stops every grant",
                vec![claim(8, Use::Unknown, true)],
                Err("the use of tests-7 cannot be read".to_owned()),
            ),
        ] {
            let r = Reading {
                kind: Kind::Disk,
                free: Ok(20 * GIB),
                claims,
                unread: vec![],
            };
            assert_eq!(r.room(0), left.map(|n: u64| n * GIB), "{name}");
        }
    }

    /// A lease as the version before `content`, `node` and `starting` wrote it.
    const OLD_LEASE: &str = r#"{
  "schema": "room-lease.v1",
  "id": "tests-7",
  "owner": {"kind": "job", "name": "tests-7"},
  "path": "/work/tests-7",
  "device": 1,
  "inode": 42,
  "uid": 1000,
  "gib": 4,
  "taken_at": 1000000000,
  "until": {"kind": "job", "pid": 77, "start": 500, "boot": "b1"},
  "why": "a test checkout",
  "phase": "held"
}"#;

    #[test]
    fn an_old_lease_still_reads_and_its_folder_stays_since_it_says_nothing_of_what_it_holds() {
        let old = parse(OLD_LEASE).unwrap();
        assert_eq!(old, unsaid(job()));
        assert_eq!((old.content.as_ref(), old.node.as_ref()), (None, None));
        assert!(old.starting.is_none());
        match decide(Some(&Ok(old)), &free()) {
            Decision::Stays { because } => {
                assert_eq!(because, ["its lease does not say what it holds (content)"]);
            }
            d => panic!("{d:?}"),
        }
        // A lease without the new fields is written without them too.
        let text = serde_json::to_string(&unsaid(job())).unwrap();
        for f in ["content", "node", "starting"] {
            assert!(!text.contains(&format!("\"{f}\"")), "{text}");
        }
    }

    #[test]
    fn a_new_lease_reads_in_a_version_that_knows_none_of_its_fields() {
        #[derive(serde::Deserialize)]
        struct Older {
            until: Until,
            gib: u64,
        }
        // What this version writes; an older reader ignores fields it does
        // not know, and the lease's own `until` still keeps the folder.
        let mut l = lease(Until::Days { days: 1 });
        l.content = Some(Content::Remake);
        l.node = Some("book/build-3".into());
        l.starting = Some(Starting {
            pid: 9,
            start: 10,
            boot: "b1".into(),
            by_uptime: 700,
        });
        let text = serde_json::to_string(&l).unwrap();
        assert!(text.contains(r#""content":"remake""#), "{text}");
        assert_eq!(parse(&text).unwrap(), l);
        let older: Older = serde_json::from_str(&text).unwrap();
        assert_eq!((older.until, older.gib), (Until::Days { days: 1 }, 4));
    }

    #[test]
    fn an_unknown_content_protects_the_folder() {
        for (word, content) in [
            ("work", Content::Work),
            ("remake", Content::Remake),
            ("cache", Content::Cache),
            ("keep", Content::Keep),
        ] {
            assert_eq!(Content::from_word(word), content);
        }
        let text = OLD_LEASE.replace(
            r#""phase": "held""#,
            r#""phase": "held", "content": "scratch-2""#,
        );
        let l = parse(&text).unwrap();
        assert_eq!(l.content, Some(Content::Other("scratch-2".into())));
        match decide(Some(&Ok(l.clone())), &free()) {
            Decision::Stays { because } => assert!(because[0].contains("scratch-2"), "{because:?}"),
            d => panic!("{d:?}"),
        }
        assert!(
            serde_json::to_string(&l)
                .unwrap()
                .contains(r#""content":"scratch-2""#)
        );
    }

    #[test]
    fn what_a_folder_holds_decides_whether_it_may_go() {
        let stays = |c: Option<Content>, work: bool| match decide(
            Some(&Ok(Lease {
                content: c,
                ..lease(job())
            })),
            &with(|f| f.work_may_go = work),
        ) {
            Decision::End { .. } => None,
            Decision::Stays { because } => Some(because.join("; ")),
            Decision::Keep { why } => panic!("{why}"),
        };
        let cases: [(Option<Content>, bool, Option<&str>); 7] = [
            (Some(Content::Remake), false, None),
            (
                Some(Content::Work),
                false,
                Some("it holds work, which goes only with room.end_work: true"),
            ),
            (Some(Content::Work), true, None),
            (
                Some(Content::Cache),
                true,
                Some(
                    "it is a cache, which goes only above its size, and room.caches sets none for it",
                ),
            ),
            (Some(Content::Keep), true, Some("its lease says to keep it")),
            (
                None,
                true,
                Some("its lease does not say what it holds (content)"),
            ),
            (
                Some(Content::Other("x".into())),
                true,
                Some("it holds \"x\", which this version does not know"),
            ),
        ];
        for (c, work, want) in cases {
            assert_eq!(stays(c.clone(), work).as_deref(), want, "{c:?} {work}");
        }
        // While the lease runs, what it holds does not matter: it keeps.
        let running = Lease {
            content: Some(Content::Keep),
            ..lease(job())
        };
        let alive = with(|f| f.job = Ok(JobSeen::Alive { start: 500 }));
        assert!(matches!(
            decide(Some(&Ok(running)), &alive),
            Decision::Keep { .. }
        ));
    }

    #[test]
    fn a_machine_removes_after_a_hundred_listed_removals_with_none_wrong() {
        let line = |what, lease: &str, taken_at| Listed {
            at: T0,
            what,
            lease: lease.into(),
            taken_at,
            folder: format!("/work/{lease}"),
            why: vec![],
        };
        let listed = |n: usize| {
            (0..n)
                .map(|i| line(Said::Listed, &format!("l{i}"), T0))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            gate(&[]),
            Gate::Closed {
                listed: 0,
                wrong: None
            }
        );
        assert_eq!(
            gate(&listed(99)),
            Gate::Closed {
                listed: 99,
                wrong: None
            }
        );
        assert_eq!(gate(&listed(100)), Gate::Open);
        // One lease listed in a hundred rounds is one removal.
        let same: Vec<_> = (0..100).map(|_| line(Said::Listed, "l0", T0)).collect();
        assert_eq!(
            gate(&same),
            Gate::Closed {
                listed: 1,
                wrong: None
            }
        );
        // A later lease of the same name is another.
        let two = [
            line(Said::Listed, "l0", T0),
            line(Said::Listed, "l0", T0 + 1),
        ];
        assert_eq!(
            gate(&two),
            Gate::Closed {
                listed: 2,
                wrong: None
            }
        );
        // One found wrong starts the count again.
        let mut r = listed(150);
        r.insert(120, line(Said::Wrong, "l7", T0));
        assert_eq!(
            gate(&r),
            Gate::Closed {
                listed: 30,
                wrong: Some("l7".into())
            }
        );
    }

    #[test]
    fn a_starting_lease_is_kept_until_its_time_to_start_is_up() {
        let mut l = lease(Until::Days { days: 1 });
        l.taken_at = T0 + 3 * DAY - 100;
        let up = 3 * DAY;
        l.starting = Some(Starting {
            pid: 9,
            start: 10,
            boot: "b1".into(),
            by_uptime: up + 1,
        });
        match decide(Some(&Ok(l.clone())), &free()) {
            Decision::Keep { why } => assert!(why.contains("starting"), "{why}"),
            d => panic!("{d:?}"),
        }
        // Past its time, or after a restart, its `until` decides.
        for f in [
            with(|f| f.now.uptime = up + 1),
            with(|f| f.now.boot = "b2".into()),
        ] {
            match decide(Some(&Ok(l.clone())), &f) {
                Decision::Keep { why } => assert!(why.contains("day"), "{why}"),
                d => panic!("{d:?}"),
            }
        }
    }

    #[test]
    fn a_starting_lease_is_adopted_by_the_process_that_runs_its_work() {
        let starting = Starting {
            pid: 10,
            start: 100,
            boot: "b1".into(),
            by_uptime: 700,
        };
        let job = |pid, boot: &str| Until::Job {
            pid,
            start: 5,
            boot: boot.into(),
        };
        let taken = Lease {
            starting: Some(starting),
            ..lease(Until::Days { days: 1 })
        };
        let Ok(Adopted::Now(l)) = adopt(&taken, &job(11, "b1")) else {
            panic!("not adopted");
        };
        let l = *l;
        assert_eq!((l.until.clone(), l.starting.clone()), (job(11, "b1"), None));
        assert_eq!(
            Lease {
                until: taken.until.clone(),
                starting: taken.starting.clone(),
                ..l.clone()
            },
            taken
        );
        // Table: the lease, who adopts it, and what it comes to.
        let ending = Lease {
            phase: Phase::Ending,
            ..taken.clone()
        };
        let cases: Vec<(&str, &Lease, Until, Result<Adopted, &str>)> = vec![
            (
                "the same process again",
                &l,
                job(11, "b1"),
                Ok(Adopted::Already),
            ),
            (
                "another process after it",
                &l,
                job(12, "b1"),
                Err("it does not wait for its work to start"),
            ),
            (
                "a lease of another boot",
                &taken,
                job(11, "b2"),
                Err("it was taken before this machine last started"),
            ),
            (
                "a lease whose removal has begun",
                &ending,
                job(11, "b1"),
                Err("its removal has begun"),
            ),
            (
                "not a process",
                &taken,
                Until::Keep,
                Err("only a process can run the work"),
            ),
        ];
        for (what, l, by, want) in cases {
            assert_eq!(adopt(l, &by), want.map_err(str::to_owned), "{what}");
        }
    }

    #[test]
    fn a_cache_goes_once_it_is_over_its_size_whatever_its_lease_waits_for() {
        use crate::resource::Use;
        let cache = Lease {
            content: Some(Content::Cache),
            ..lease(Until::Keep)
        };
        let of = |used| with(|f| f.cache = Some(CacheUse { gib: 2, used }));
        let cases: [(Use, &str, &str); 5] = [
            (
                Use::Known(GIB),
                "keep",
                "the cache uses 1.0 GiB of its 2 GiB",
            ),
            (
                Use::Known(2 * GIB),
                "keep",
                "the cache uses 2.0 GiB of its 2 GiB",
            ),
            (
                Use::Known(5 * GIB / 2),
                "end",
                "the cache uses 2.5 GiB, over its size of 2 GiB",
            ),
            (
                Use::AtLeast(3 * GIB),
                "end",
                "the cache uses 3.0 GiB, over its size of 2 GiB",
            ),
            (
                Use::AtLeast(GIB),
                "keep",
                "the cache uses at least 1.0 GiB of its 2 GiB, as far as it was read",
            ),
        ];
        for (used, word, why) in cases {
            match (decide(Some(&Ok(cache.clone())), &of(used)), word) {
                (Decision::Keep { why: w }, "keep") => assert_eq!(w, why),
                (Decision::End { proofs }, "end") => assert_eq!(proofs[0], why),
                (d, _) => panic!("{used:?}: {d:?}"),
            }
        }
        match decide(Some(&Ok(cache)), &of(Use::Unknown)) {
            Decision::Stays { because } => {
                assert_eq!(because, ["the size of the cache cannot be read"]);
            }
            d => panic!("{d:?}"),
        }
    }

    #[test]
    fn the_caches_in_the_config_are_checked() {
        let with = |caches: Vec<Cache>| Config {
            caches,
            ..Config::default()
        };
        let cache = |name: &str, path: &str, gib| Cache {
            name: name.into(),
            path: path.into(),
            gib,
        };
        assert_eq!(with(vec![cache("pip", "~/.cache/pip", 5)]).check(), Ok(()));
        for (c, says) in [
            (vec![cache("../x", "/c", 1)], "a name has"),
            (vec![cache("pip", ".cache/pip", 1)], "must be absolute"),
            (vec![cache("pip", "/c", 0)], "gib must be above 0"),
            (
                vec![cache("a", "/c", 1), cache("b", "/c", 1)],
                "named twice",
            ),
        ] {
            let e = with(c).check().unwrap_err();
            assert!(e.contains(says), "{e}");
        }
    }
}
