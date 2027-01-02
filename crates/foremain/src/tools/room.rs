//! `foremain room`: leases for disk (design 52). `list` shows the largest
//! folders below a root and who holds them (52.7); it reads folder entries
//! and lease files and changes nothing.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use clap::{Arg, ArgMatches, Command, value_parser};
use foremain_core::room::{self as core, Lease};
use foremain_core::scratch::GIB;
use serde_json::json;

use super::common::{free_bytes, refuse_to};

mod adopt;
mod disk;
mod end;
pub mod line;
mod plan;
mod take;
pub mod warn;
pub use take::{for_lane, for_track};

/// The folder a cache in `room.caches` names, with `~/` below the home
/// folder; `None` when there is no home folder.
fn cache_folder(c: &core::Cache, vars: &foremain_sys::ctx::Vars) -> Option<PathBuf> {
    match c.path.strip_prefix("~/") {
        Some(rest) => vars.paths().home().map(|h| h.join(rest)),
        None => Some(PathBuf::from(&c.path)),
    }
}

/// The most threads that read folders; never more than half the cores.
const WALKERS: usize = 8;
/// Folders one thread takes at a time, all of one row.
const BATCH: usize = 32;
/// How long past the limit a thread may take to hand in what it has.
const GRACE: Duration = Duration::from_secs(2);

/// The verbs.
pub fn command(verb: &str) -> Command {
    match verb {
        "adopt" => adopt::command(),
        "end" => end::command(),
        "plan" => plan::command(),
        "back" => end::remove::back_command(),
        "take" => take::command(),
        "wrong" => end::listed::wrong_command(),
        _ => list_command(),
    }
}

fn list_command() -> Command {
    Command::new("list")
        .about("The largest folders below a root, with who holds each by its lease, or `no lease`; reads only")
        .arg(
            Arg::new("root")
                .long("root")
                .value_name("DIR")
                .help("Where to look [default: the home folder]"),
        )
        .arg(
            Arg::new("depth")
                .long("depth")
                .value_name("N")
                .default_value("1")
                .value_parser(value_parser!(u32).range(1..=6))
                .help("Levels below the root that get a row of their own"),
        )
        .arg(
            Arg::new("top")
                .long("top")
                .value_name("N")
                .default_value("20")
                .value_parser(value_parser!(u32).range(1..))
                .help("Rows to print"),
        )
        .arg(
            Arg::new("seconds")
                .long("seconds")
                .value_name("N")
                .default_value("45")
                .value_parser(value_parser!(u64).range(1..=3600))
                .help("Stop counting after this long and say what was not counted"),
        )
        .arg(crate::output::json_flag())
}

/// A folder still to be read.
struct Dir {
    path: PathBuf,
    /// Levels below it that still get a row of their own.
    levels: u32,
}

/// One folder of the list.
struct Row {
    path: PathBuf,
    /// Folders below it have rows of their own; this one counts only what
    /// lies directly in it.
    split: bool,
    /// Index into the leases, its own or that of the folder around it.
    lease: Option<usize>,
    uid: u32,
    bytes: u64,
    newest: i64,
    todo: Vec<Dir>,
    /// Folders a thread holds now.
    reading: usize,
    unreadable: usize,
}

impl Row {
    fn unfinished(&self) -> usize {
        self.todo.len() + self.reading
    }
    fn at_least(&self) -> bool {
        self.unfinished() + self.unreadable > 0
    }
}

#[derive(Default)]
struct State {
    rows: Vec<Row>,
    /// Rows with folders to read, taken in turn so that one huge folder does
    /// not use up the time of all others.
    turn: VecDeque<usize>,
    busy: usize,
    stop: bool,
    /// Files with several names, counted already.
    seen: HashSet<u64>,
    other_fs: Vec<PathBuf>,
}

struct Walk {
    state: Mutex<State>,
    wake: Condvar,
    device: u64,
    until: Instant,
    leases: Vec<Lease>,
    /// Lease index by folder.
    leased: HashMap<PathBuf, usize>,
}

/// A folder found that starts a row, or belongs to the row being read.
struct Found {
    dir: Dir,
    uid: u32,
    mtime: i64,
    own_row: bool,
    lease: Option<usize>,
}

/// What one folder holds.
#[derive(Default)]
struct Read {
    bytes: u64,
    newest: i64,
    /// Inode and size of files with several names.
    linked: Vec<(u64, u64)>,
    dirs: Vec<Found>,
    other_fs: Vec<PathBuf>,
    unreadable: bool,
}

/// The file system a folder entry lies on.
fn device(m: &fs::Metadata) -> u64 {
    MetadataExt::dev(m)
}

impl Walk {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The lease on this very folder: the path and its identity both match.
    fn lease_of(&self, path: &Path, m: &fs::Metadata) -> Option<usize> {
        let i = *self.leased.get(path)?;
        let l = &self.leases[i];
        ((l.device, l.inode, l.uid) == (device(m), m.ino(), m.uid())).then_some(i)
    }

    /// Read one folder; `None` when the time ran out in the middle.
    fn read(&self, d: &Dir) -> Option<Read> {
        let mut r = Read::default();
        let Ok(entries) = fs::read_dir(&d.path) else {
            r.unreadable = true;
            return Some(r);
        };
        for (n, e) in entries.enumerate() {
            if n % 256 == 0 && Instant::now() >= self.until {
                return None;
            }
            // The metadata is the entry's own: a link is never followed.
            let Ok(e) = e else {
                r.unreadable = true;
                continue;
            };
            let m = match e.metadata() {
                Ok(m) => m,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => {
                    r.unreadable = true;
                    continue;
                }
            };
            if device(&m) != self.device {
                r.other_fs.push(e.path());
                continue;
            }
            let size = m.blocks().saturating_mul(512);
            if m.is_dir() {
                let path = e.path();
                let lease = self.lease_of(&path, &m);
                r.bytes += size;
                r.dirs.push(Found {
                    own_row: d.levels > 0 || lease.is_some(),
                    dir: Dir {
                        path,
                        levels: d.levels.saturating_sub(1),
                    },
                    uid: m.uid(),
                    mtime: m.mtime(),
                    lease,
                });
                continue;
            }
            r.newest = r.newest.max(m.mtime());
            if m.nlink() > 1 {
                r.linked.push((m.ino(), size));
            } else {
                r.bytes += size;
            }
        }
        Some(r)
    }

    fn put(s: &mut State, row: usize, r: Read) {
        s.rows[row].bytes += r.bytes;
        s.rows[row].newest = s.rows[row].newest.max(r.newest);
        s.rows[row].unreadable += usize::from(r.unreadable);
        for (ino, size) in r.linked {
            if s.seen.insert(ino) {
                s.rows[row].bytes += size;
            }
        }
        s.other_fs.extend(r.other_fs);
        for f in r.dirs {
            if f.own_row {
                let lease = f.lease.or(s.rows[row].lease);
                s.turn.push_back(s.rows.len());
                s.rows.push(Row {
                    path: f.dir.path.clone(),
                    split: f.dir.levels > 0,
                    lease,
                    uid: f.uid,
                    bytes: 0,
                    newest: f.mtime,
                    todo: vec![f.dir],
                    reading: 0,
                    unreadable: 0,
                });
            } else {
                s.rows[row].todo.push(f.dir);
            }
        }
    }

    /// One thread: take some folders of the next row, read them, hand in.
    fn work(&self) {
        let mut s = self.lock();
        loop {
            if s.stop || Instant::now() >= self.until {
                break;
            }
            let Some(row) = s.turn.pop_front() else {
                if s.busy == 0 {
                    break;
                }
                s = self.wake.wait(s).unwrap_or_else(PoisonError::into_inner);
                continue;
            };
            let at = s.rows[row].todo.len().saturating_sub(BATCH);
            let batch = s.rows[row].todo.split_off(at);
            s.rows[row].reading += batch.len();
            if at > 0 {
                s.turn.push_back(row);
            }
            s.busy += 1;
            drop(s);
            let read: Vec<(Dir, Option<Read>)> = batch
                .into_iter()
                .map(|d| {
                    let r = (Instant::now() < self.until)
                        .then(|| self.read(&d))
                        .flatten();
                    (d, r)
                })
                .collect();
            s = self.lock();
            s.busy -= 1;
            if s.stop {
                break;
            }
            s.rows[row].reading -= read.len();
            for (d, r) in read {
                match r {
                    Some(r) => Self::put(&mut s, row, r),
                    None => s.rows[row].todo.push(d),
                }
            }
            if !s.rows[row].todo.is_empty() && !s.turn.contains(&row) {
                s.turn.push_back(row);
            }
            self.wake.notify_all();
        }
        drop(s);
        self.wake.notify_all();
    }
}

/// A lease file that could not be read.
struct BadLease {
    /// The file and the reason.
    why: String,
    /// The folder it is for, when the file still says so.
    path: Option<PathBuf>,
}

/// The lease files of this machine: the leases, and the files that could not
/// be read.
fn leases(dir: &Path) -> (Vec<Lease>, Vec<BadLease>) {
    let (mut good, mut bad) = (Vec::new(), Vec::new());
    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (good, bad),
        Err(e) => {
            let why = format!("{}: {e}", dir.display());
            return (good, vec![BadLease { why, path: None }]);
        }
    };
    let mut files = Vec::new();
    for e in entries {
        match e.map(|e| e.path()) {
            Ok(p) if p.extension().is_some_and(|x| x == "json") => files.push(p),
            Ok(_) => {}
            Err(e) => bad.push(BadLease {
                why: format!("{}: {e}", dir.display()),
                path: None,
            }),
        }
    }
    files.sort();
    for p in files {
        let read = fs::read_to_string(&p).map_err(|e| e.to_string());
        match read.as_deref().map_err(Clone::clone).and_then(core::parse) {
            Ok(l) => good.push(l),
            Err(e) => bad.push(BadLease {
                why: format!("{}: {e}", p.display()),
                path: read.ok().and_then(|t| {
                    let v: serde_json::Value = serde_json::from_str(&t).ok()?;
                    let path = Path::new(v.get("path")?.as_str()?);
                    path.is_absolute().then(|| path.to_path_buf())
                }),
            }),
        }
    }
    (good, bad)
}

/// Walk `root` for at most `limit`. The rows, and the mounts passed over.
fn walk(
    root: &Path,
    m: &fs::Metadata,
    levels: u32,
    limit: Duration,
    held: Vec<Lease>,
) -> Arc<Walk> {
    let until = Instant::now() + limit;
    let leased = held
        .iter()
        .enumerate()
        .map(|(i, l)| (PathBuf::from(&l.path), i))
        .collect();
    let w = Arc::new(Walk {
        state: Mutex::default(),
        wake: Condvar::new(),
        device: device(m),
        until,
        leases: held,
        leased,
    });
    // The root may itself lie inside a leased folder.
    let around = root
        .ancestors()
        .find_map(|a| w.lease_of(a, &fs::symlink_metadata(a).ok()?));
    {
        let mut s = w.lock();
        s.rows.push(Row {
            path: root.to_path_buf(),
            split: true,
            lease: around,
            uid: m.uid(),
            bytes: 0,
            newest: m.mtime(),
            todo: vec![Dir {
                path: root.to_path_buf(),
                levels,
            }],
            reading: 0,
            unreadable: 0,
        });
        s.turn.push_back(0);
    }
    let cores = std::thread::available_parallelism().map_or(2, std::num::NonZero::get);
    let threads: Vec<_> = (0..(cores / 2).clamp(1, WALKERS))
        .map(|_| {
            let w = Arc::clone(&w);
            std::thread::spawn(move || w.work())
        })
        .collect();
    // A thread can hang in one read of a sick disk, so it is left behind
    // rather than waited for; the process ends without it.
    while threads.iter().any(|t| !t.is_finished()) && Instant::now() < until + GRACE {
        std::thread::sleep(Duration::from_millis(10));
    }
    w.lock().stop = true;
    w
}

/// Text from the disk without control characters, which a terminal would
/// obey.
fn plain(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { '?' } else { c })
        .collect()
}

#[allow(clippy::cast_precision_loss)]
fn gib(bytes: u64) -> f64 {
    bytes as f64 / GIB
}

fn owner(r: &Row, leases: &[Lease], me: u32) -> String {
    match r.lease {
        Some(i) => format!("{} (lease {})", leases[i].owner, leases[i].id),
        None if r.uid == me => "no lease".to_owned(),
        None => format!("no lease, user {}", r.uid),
    }
}

/// Where the lease files are.
fn leases_dir(ctx: &crate::repo::Ctx) -> Result<PathBuf, String> {
    let state = ctx.vars.paths().state().map_err(|e| e.to_string())?;
    Ok(leases_in(&state))
}

/// The same below foremAIn's state folder `state`.
fn leases_in(state: &Path) -> PathBuf {
    state.join("room").join("leases")
}

/// Section `room` of the user config.
fn config(u: &crate::user_config::Loaded) -> Result<core::Config, String> {
    let c: core::Config = u.required()?.parse_section("room")?.unwrap_or_default();
    c.check()?;
    Ok(c)
}

/// How often the keeper ends leases.
const ROUND_SECS: i64 = 3600;

/// One keeper pass: once an hour, with `room.end` on and a lease on this
/// machine, a round runs as its own process, since reading git's state of
/// large folders takes minutes. Returns a line for the keeper's log.
pub fn keeper_pass(ctx: &crate::sessions::ctx::Ctx) -> Option<String> {
    pass(ctx, start_round)
}

fn pass(
    ctx: &crate::sessions::ctx::Ctx,
    start: impl FnOnce(&Path) -> std::io::Result<u32>,
) -> Option<String> {
    let caches = match config(ctx.user_config()) {
        Err(e) => return Some(format!("room: {e}; no lease is ended")),
        Ok(c) if !c.end => return None,
        Ok(c) => c.caches.len(),
    };
    let (leases, bad) = leases(&leases_in(&ctx.state));
    let mark = ctx.state.join("room/round-at");
    let last = fs::read_to_string(&mark)
        .ok()
        .and_then(|t| t.trim().parse::<i64>().ok());
    // A round also takes the leases of the caches in room.caches.
    if leases.is_empty() && bad.is_empty() && caches == 0
        || last.is_some_and(|l| (0..ROUND_SECS).contains(&(ctx.now - l)))
    {
        return None;
    }
    let started = crate::hook::state::write_private(&mark, ctx.now.to_string().as_bytes())
        .and_then(|()| start(&ctx.state.join("room/round.log")));
    Some(match started {
        Ok(pid) => format!("room: a round over {} lease(s) (pid {pid})", leases.len()),
        Err(e) => format!("room: the round did not start: {e}"),
    })
}

/// One keeper tick of `room plan` (design 53.6), with `room.plan` on.
pub fn plan_pass(ctx: &crate::sessions::ctx::Ctx) -> Option<String> {
    plan::keeper_pass(ctx, plan::start)
}

fn start_round(log: &Path) -> std::io::Result<u32> {
    let file = crate::hook::state::open_log(log)?;
    let mut child = std::process::Command::new(std::env::current_exe()?)
        .args(["room", "end"])
        .stdin(std::process::Stdio::null())
        .stdout(file.try_clone()?)
        .stderr(file)
        .spawn()?;
    let pid = child.id();
    // Reaped on its own thread, so the keeper leaves no process behind.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(pid)
}

/// Run a verb.
pub fn run(verb: &str, m: &ArgMatches, ctx: &crate::repo::Ctx, io: &mut crate::repo::Io<'_>) -> u8 {
    match verb {
        "adopt" => adopt::run(m, ctx, io),
        "end" => end::run(m, ctx, io),
        "plan" => plan::run(m, ctx, io),
        "back" => end::remove::back(m, ctx, io),
        "wrong" => end::listed::wrong(m, ctx, io),
        "take" => take::run(m, ctx, io),
        _ => list(m, ctx, io),
    }
}

fn list(m: &ArgMatches, ctx: &crate::repo::Ctx, io: &mut crate::repo::Io<'_>) -> u8 {
    let asked = m.get_one::<String>("root").map_or_else(
        || ctx.vars.paths().home().map(Path::to_path_buf),
        |r| Some(ctx.cwd.join(r)),
    );
    let Some(asked) = asked else {
        return refuse_to(
            io.err,
            "room list",
            "no folder to look in",
            "HOME is not set",
            "name one with --root <dir>",
        );
    };
    let opened = fs::canonicalize(&asked).and_then(|r| fs::metadata(&r).map(|m| (r, m)));
    let (root, meta) = match opened {
        Ok((r, m)) if m.is_dir() => (r, m),
        other => {
            let why = other.map_or_else(|e| e.to_string(), |_| "it is not a folder".to_owned());
            return refuse_to(
                io.err,
                "room list",
                &format!("cannot look in {}", asked.display()),
                &why,
                "name a folder with --root <dir>",
            );
        }
    };
    let (held, bad_leases) = match leases_dir(ctx) {
        Ok(d) => leases(&d),
        Err(why) => (Vec::new(), vec![BadLease { why, path: None }]),
    };
    let depth = m.get_one::<u32>("depth").copied().unwrap_or(1);
    let top = m.get_one::<u32>("top").copied().unwrap_or(20) as usize;
    let limit = Duration::from_secs(m.get_one::<u64>("seconds").copied().unwrap_or(45));
    let started = Instant::now();
    let w = walk(&root, &meta, depth, limit, held);
    let mut s = w.lock();
    let took = started.elapsed().as_secs();
    s.rows
        .sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.path.cmp(&b.path)));
    s.other_fs.sort();
    let report = Report {
        root: &root,
        top,
        took,
        free: free_bytes(&root),
        used: used_bytes(&root),
        bad_leases: &bad_leases,
        me: rustix::process::getuid().as_raw(),
        now: foremain_sys::clock::unix_secs(),
    };
    if m.get_flag("json") {
        report.json(&w.leases, &s, io);
    } else {
        report.text(&w.leases, &s, io);
    }
    0
}

/// Bytes in use on the file system that holds `p`.
fn used_bytes(p: &Path) -> Option<u64> {
    let s = rustix::fs::statvfs(p).ok()?;
    Some(
        s.f_blocks
            .saturating_sub(s.f_bfree)
            .saturating_mul(s.f_frsize),
    )
}

/// What both outputs share.
struct Report<'a> {
    root: &'a Path,
    top: usize,
    took: u64,
    free: Option<u64>,
    /// In use on the whole file system, whoever may read it.
    used: Option<u64>,
    bad_leases: &'a [BadLease],
    me: u32,
    now: i64,
}

impl Report<'_> {
    fn json(&self, leases: &[Lease], s: &State, io: &mut crate::repo::Io<'_>) {
        let rows: Vec<_> = s
            .rows
            .iter()
            .take(self.top)
            .map(|r| {
                json!({
                    "path": r.path.to_string_lossy(),
                    "bytes": r.bytes,
                    "at_least": r.at_least(),
                    "unfinished_folders": r.unfinished(),
                    "own_files_only": r.split,
                    "changed_at": r.newest,
                    "uid": r.uid,
                    "lease": r.lease.map(|i| &leases[i]),
                })
            })
            .collect();
        crate::output::write_json(
            io.out,
            &crate::output::stamped(
                foremain_core::schema::Output::RoomList,
                &json!({
                    "root": self.root.to_string_lossy(),
                    "free_bytes": self.free,
                    "used_bytes": self.used,
                    "seconds": self.took,
                    "folders": s.rows.len(),
                    "counted_bytes": s.rows.iter().map(|r| r.bytes).sum::<u64>(),
                    "rows": rows,
                    "not_counted": {
                        "unfinished_folders": s.rows.iter().map(Row::unfinished).sum::<usize>(),
                        "unreadable_folders": s.rows.iter().map(|r| r.unreadable).sum::<usize>(),
                        "other_file_systems": s.other_fs.iter().map(|p| p.to_string_lossy()).collect::<Vec<_>>(),
                    },
                    "unread_leases": self.bad_leases.iter().map(|b| &b.why).collect::<Vec<_>>(),
                }),
            ),
        );
    }

    fn text(&self, leases: &[Lease], s: &State, io: &mut crate::repo::Io<'_>) {
        let owners: Vec<String> = s
            .rows
            .iter()
            .take(self.top)
            .map(|r| plain(&owner(r, leases, self.me)))
            .collect();
        let wide = owners.iter().map(|o| o.chars().count()).max().unwrap_or(0);
        for (r, o) in s.rows.iter().zip(&owners) {
            let days = self.now.saturating_sub(r.newest).max(0) / 86_400;
            crate::say!(
                io.out,
                "{:>8} {:8.2} GiB  changed {days:>4} d ago  {o:<wide$}  {}{}",
                if r.at_least() { "at least" } else { "" },
                gib(r.bytes),
                plain(&r.path.to_string_lossy()),
                if r.split {
                    " (files directly in it)"
                } else {
                    ""
                },
            );
        }
        let sum = |some: &mut dyn Iterator<Item = &Row>| gib(some.map(|r| r.bytes).sum());
        let free = match (self.used, self.free) {
            (Some(u), Some(f)) => format!(
                "; the whole file system has {:.1} GiB in use, {:.1} GiB free",
                gib(u),
                gib(f)
            ),
            _ => String::new(),
        };
        crate::say!(
            io.out,
            "{:.2} GiB counted in {} folder(s) under {} in {} s, {:.2} GiB of it leased{free}",
            sum(&mut s.rows.iter()),
            s.rows.len(),
            plain(&self.root.to_string_lossy()),
            self.took,
            sum(&mut s.rows.iter().filter(|r| r.lease.is_some())),
        );
        let hidden = s.rows.len().saturating_sub(self.top);
        if hidden > 0 {
            crate::say!(
                io.out,
                "not shown: {hidden} smaller folder(s), {:.2} GiB",
                sum(&mut s.rows.iter().skip(self.top))
            );
        }
        let unfinished: usize = s.rows.iter().map(Row::unfinished).sum();
        if unfinished > 0 {
            let mut open: Vec<&Row> = s.rows.iter().filter(|r| r.unfinished() > 0).collect();
            open.sort_by_key(|r| std::cmp::Reverse(r.unfinished()));
            let named: Vec<String> = open
                .iter()
                .take(3)
                .map(|r| {
                    let path = plain(&r.path.to_string_lossy());
                    format!("{path} ({} left)", r.unfinished())
                })
                .collect();
            crate::say!(
                io.out,
                "not counted: {unfinished} folder(s) found but not read in the time, and all below them; {} row(s) may be larger than they read, most of all {}; --seconds gives more",
                open.len(),
                named.join(", ")
            );
        }
        let unreadable: usize = s.rows.iter().map(|r| r.unreadable).sum();
        if unreadable > 0 {
            crate::say!(
                io.out,
                "not counted: {unreadable} folder(s) this user cannot read in full"
            );
        }
        if !s.other_fs.is_empty() {
            let named: Vec<String> = s
                .other_fs
                .iter()
                .take(3)
                .map(|p| plain(&p.to_string_lossy()))
                .collect();
            crate::say!(
                io.out,
                "not counted: {} place(s) on other file systems ({}{})",
                s.other_fs.len(),
                named.join(", "),
                if s.other_fs.len() > 3 { ", ..." } else { "" }
            );
        }
        for b in self.bad_leases {
            crate::say!(
                io.out,
                "lease not read, so its folder reads `no lease`: {}",
                plain(&b.why)
            );
        }
    }
}

/// The keeper's view of a machine whose home is `home`.
#[cfg(test)]
fn test_ctx(home: &Path, now: i64, config: &str) -> crate::sessions::ctx::Ctx {
    let loaded = crate::user_config::Loaded {
        path: None,
        config: Some(foremain_core::user_config::UserConfig::parse(config)),
    };
    crate::sessions::ctx::Ctx {
        home: home.to_path_buf(),
        state: home.join("state"),
        env: foremain_bus::Env::from_pairs([("HOME", "/nowhere")]),
        now,
        machine: "host-a".into(),
        config: crate::sessions::ctx::SessionsConfig::default(),
        probe: Box::new(crate::sessions::ctx::System),
        user_config: std::sync::OnceLock::from(loaded),
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    #[test]
    fn the_keeper_starts_a_round_once_an_hour_and_only_when_it_is_switched_on() {
        let t = tempfile::tempdir().unwrap();
        let started = Cell::new(0);
        let at = |config: &str, now: i64| {
            let ctx = test_ctx(t.path(), now, config);
            pass(&ctx, |_| {
                started.set(started.get() + 1);
                Ok(7)
            })
        };
        let on = "room: {end: true}\n";
        // No lease, no round.
        assert_eq!(at(on, 10_000), None);
        let leases = leases_in(&t.path().join("state"));
        fs::create_dir_all(&leases).unwrap();
        fs::write(leases.join("one.json"), "half").unwrap();
        // Off by default, off when it says so, and off when it cannot be read.
        assert_eq!(at("", 10_000), None);
        assert_eq!(at("room: {end: false}\n", 10_000), None);
        let wrong = at("room: {end: true, grace_hours: 0}\n", 10_000).unwrap();
        assert!(wrong.contains("no lease is ended"), "{wrong}");
        assert_eq!(started.get(), 0);
        assert!(at(on, 10_000).unwrap().contains("pid 7"));
        assert_eq!(at(on, 13_599), None);
        assert_eq!(started.get(), 1);
        assert!(at(on, 13_600).is_some());
        // A clock that went back does not hold it for ever.
        assert!(at(on, 5_000).is_some());
        assert_eq!(started.get(), 3);
    }

    #[test]
    fn the_keeper_plans_a_minute_apart_and_only_when_it_is_switched_on() {
        let t = tempfile::tempdir().unwrap();
        let started = Cell::new(0);
        let at = |config: &str, now: i64| {
            let ctx = test_ctx(t.path(), now, config);
            plan::keeper_pass(&ctx, |_| {
                started.set(started.get() + 1);
                Ok(7)
            })
        };
        let on = "room: {plan: true}\n";
        assert_eq!(at("", 10_000), None);
        assert_eq!(at("room: {end: true}\n", 10_000), None);
        let wrong = at("room: {plan: true, grace_hours: 0}\n", 10_000).unwrap();
        assert!(wrong.contains("nothing is planned"), "{wrong}");
        assert_eq!(started.get(), 0);
        // A pass a minute, each without a line in the keeper's log.
        assert_eq!(at(on, 10_000), None);
        assert_eq!(at(on, 10_059), None);
        assert_eq!(started.get(), 1);
        assert_eq!(at(on, 10_060), None);
        assert_eq!(started.get(), 2);
    }

    #[test]
    fn with_a_cache_in_the_config_the_keeper_starts_a_round_without_any_lease() {
        let t = tempfile::tempdir().unwrap();
        let ctx = test_ctx(
            t.path(),
            10_000,
            "room: {end: true, caches: [{name: pip, path: ~/.cache/pip, gib: 5}]}\n",
        );
        let said = pass(&ctx, |_| Ok(7)).unwrap();
        assert!(said.contains("pid 7"), "{said}");
    }
}
