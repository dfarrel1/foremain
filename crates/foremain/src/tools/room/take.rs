//! `foremain room take`: make a folder and write its lease (design 52.1); and
//! the lease a lane's checkout takes when the lane starts.

use std::fs;
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt};
use std::path::Path;

use clap::{Arg, ArgMatches, Command, value_parser};
use foremain_core::fleet::FleetConfig;
use foremain_core::resource::{Entry, Kind, Need, Reason};
use foremain_core::room::GIB;
use foremain_core::room::{
    Content, LEASE_SCHEMA, Lease, Owner, OwnerKind, Phase, STARTING_SECS, Starting, Until, parse,
};

use super::disk::Disk;
use super::line::{self, Attempt};
use crate::tools::common::{Repo, git, refuse_to, write_private};
use crate::tools::procs;

/// How often one who waits asks again.
const POLL: std::time::Duration = std::time::Duration::from_secs(2);

/// The exit of `room take --wait` when its limit came before the room.
pub const LIMIT_REACHED: u8 = 3;

/// `--until`, as asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ask {
    Job,
    BranchMerged,
    Days(u32),
    Keep,
}

fn ask(s: &str) -> Result<Ask, String> {
    let days = |n: &str| n.parse().ok().filter(|n| *n > 0).map(Ask::Days);
    match s {
        "job" => Some(Ask::Job),
        "branch-merged" => Some(Ask::BranchMerged),
        "keep" => Some(Ask::Keep),
        _ => s.strip_prefix("days:").and_then(days),
    }
    .ok_or_else(|| "use job, branch-merged, days:<n> with n of 1 or more, or keep".to_owned())
}

/// The `take` verb.
pub fn command() -> Command {
    Command::new("take")
        .about("Make a folder here and lease it: who holds it, how much it will take, what ends it")
        .arg(
            Arg::new("name")
                .value_name("NAME")
                .required(true)
                .help("The new folder's name, also the lease's: letters, digits, `-`, `_`, `.`"),
        )
        .arg(
            Arg::new("gib")
                .long("gib")
                .value_name("N")
                .default_value("10")
                .value_parser(value_parser!(u64).range(1..=1_000_000))
                .help("The most it will hold, GiB"),
        )
        .arg(
            Arg::new("until")
                .long("until")
                .value_name("END")
                .required_unless_present("starting")
                .conflicts_with("starting")
                .value_parser(ask)
                .help("What ends it: job (the process that runs this command exits), branch-merged (the branch checked out here), days:<n>, or keep"),
        )
        .arg(
            Arg::new("why")
                .long("why")
                .value_name("TEXT")
                .required(true)
                .help("What the folder is for"),
        )
        .arg(
            Arg::new("content")
                .long("content")
                .value_name("WHAT")
                .value_parser(["work", "remake", "cache", "keep"])
                .help("What it will hold: work found nowhere else, what can be made again, a cache, or what is kept"),
        )
        .arg(
            Arg::new("node")
                .long("node")
                .value_name("GRAPH/NODE")
                .value_parser(node)
                .help("The node of a work graph it serves"),
        )
        .arg(
            Arg::new("starting")
                .long("starting")
                .action(clap::ArgAction::SetTrue)
                .help("For work not started yet: kept while the calling process has 10 minutes to start it, then for a day"),
        )
        .arg(
            Arg::new("wait")
                .long("wait")
                .value_name("LIMIT")
                .num_args(0..=1)
                .default_missing_value("")
                .value_parser(limit)
                .help("Wait in line until there is room, at most LIMIT (30m, 2h) when given; exit 3 when it is reached"),
        )
}

fn node(s: &str) -> Result<String, String> {
    match s.split_once('/') {
        Some((g, n)) if !g.is_empty() && !n.is_empty() && !n.contains('/') => Ok(s.to_owned()),
        _ => Err("name it <graph>/<node id>".to_owned()),
    }
}

/// `--wait`'s limit in seconds; 0 for none.
fn limit(s: &str) -> Result<i64, String> {
    if s.is_empty() {
        return Ok(0);
    }
    foremain_core::track_rules::parse_duration(s)
        .filter(|n| *n > 0)
        .ok_or_else(|| format!("{s:?} is not a time such as 30m or 2h"))
}

/// What a new lease says about a folder that exists.
struct Want<'a> {
    id: &'a str,
    owner: Owner,
    path: &'a Path,
    gib: u64,
    until: Until,
    why: &'a str,
    content: Option<Content>,
    node: Option<String>,
    starting: Option<Starting>,
}

/// The lease for a folder, with the folder's identity read from the disk.
fn lease(w: Want<'_>) -> Result<Lease, String> {
    let read = |e: std::io::Error| format!("{}: {e}", w.path.display());
    let path = fs::canonicalize(w.path).map_err(read)?;
    let m = fs::symlink_metadata(&path).map_err(read)?;
    Ok(Lease {
        schema: LEASE_SCHEMA.to_owned(),
        id: w.id.to_owned(),
        owner: w.owner,
        path: path
            .to_str()
            .ok_or_else(|| format!("{}: the path is not UTF-8", path.display()))?
            .to_owned(),
        device: MetadataExt::dev(&m),
        inode: m.ino(),
        uid: m.uid(),
        gib: w.gib,
        taken_at: foremain_sys::clock::unix_secs(),
        until: w.until,
        why: w.why.to_owned(),
        phase: Phase::Held,
        ending: None,
        content: w.content,
        node: w.node,
        starting: w.starting,
    })
}

pub(super) fn text_of(l: &Lease) -> Result<Vec<u8>, String> {
    let mut text = serde_json::to_vec_pretty(l).map_err(|e| e.to_string())?;
    text.push(b'\n');
    Ok(text)
}

/// Write a new lease file. One that is there already stays as it is, also
/// when two takes run at once.
fn write_new(leases: &Path, l: &Lease) -> Result<(), String> {
    let file = leases.join(format!("{}.json", l.id));
    let tmp = leases.join(format!(".{}.new-{}", l.id, std::process::id()));
    write_private(&tmp, &text_of(l)?).map_err(|e| format!("{}: {e}", tmp.display()))?;
    let linked = fs::hard_link(&tmp, &file);
    let _ = fs::remove_file(&tmp);
    linked.map_err(|e| format!("{}: {e}", file.display()))
}

/// The branch checked out in `cwd`, as what ends a lease.
fn branch_here(cwd: &Path) -> Result<Until, String> {
    let repo = Repo::discover(cwd).map_err(|e| e.to_string())?;
    let branch = git(&repo.top, &["symbolic-ref", "--short", "-q", "HEAD"])
        .map_err(|_| "no branch is checked out here".to_owned())?
        .trim()
        .to_owned();
    if branch == repo.trunk() {
        return Err(format!("{branch} is the trunk, which is never merged"));
    }
    until_merged(&repo.main, branch)
}

/// The end of a lease that waits for `branch` of the repository at `repo`.
fn until_merged(repo: &Path, branch: String) -> Result<Until, String> {
    let name = format!("refs/heads/{branch}");
    let tip = git(repo, &["rev-parse", "-q", "--verify", &name])?;
    let here = Repo::discover(repo).map_err(|e| e.to_string())?;
    // Commits of another branch, such as the one this one was begun on, are
    // not its own; nor are those it had when it was made.
    let own_branch = format!("--exclude={branch}");
    let on_remotes = format!("--exclude=*/{branch}");
    let log = git(repo, &["log", "-g", "--format=%H", &name, "--"])?;
    let made_at = log.lines().last().unwrap_or(tip.trim());
    let trunk = here.trunk();
    let others = format!("--glob=refs/remotes/*/{trunk}");
    let local = format!("refs/heads/{trunk}");
    let mut args = vec!["rev-list", "--count", &name, "--not", &others];
    args.extend([
        &*own_branch,
        "--branches",
        &*on_remotes,
        "--remotes",
        made_at,
    ]);
    if here.has_ref(&local) {
        args.push(&local);
    }
    let own = git(repo, &args)?;
    Ok(Until::BranchMerged {
        repo: repo.to_string_lossy().into_owned(),
        branch,
        tip: tip.trim().to_owned(),
        own_commit: own.trim() != "0",
    })
}

/// The process that ran this command, as what ends a lease.
pub(super) fn caller() -> Result<Until, String> {
    let pid = i64::from(std::os::unix::process::parent_id());
    let start = procs::start_ticks(pid)
        .ok_or_else(|| format!("the start of process {pid} cannot be read from /proc"))?;
    let boot = procs::boot_id()?;
    Ok(Until::Job { pid, start, boot })
}

/// The process that ran this command, as the starter of work not started
/// yet, with the time since boot by which it has started it.
fn starter() -> Result<Starting, String> {
    let Until::Job { pid, start, boot } = caller()? else {
        return Err("the calling process cannot be named".to_owned());
    };
    let up = super::disk::uptime().ok_or("the time since boot cannot be read")?;
    Ok(Starting {
        pid,
        start,
        boot,
        by_uptime: up + STARTING_SECS,
    })
}

/// What a lane's or a track's checkout is expected to hold, GiB.
const LANE_GIB: u64 = 5;

/// The lease of a lane's checkout. It ends when `branch` is merged; a lane
/// without a branch of its own keeps its folder, and the lease says why. A
/// lane started again in the same folder on the same branch keeps the lease
/// it has.
pub fn for_lane(
    state: &Path,
    lane: &str,
    checkout: &Path,
    branch: Option<&str>,
) -> Result<(), String> {
    let c = Checkout {
        id: format!("lane-{lane}"),
        owner: Owner {
            kind: OwnerKind::Lane,
            name: lane.to_owned(),
        },
        whose: "lane",
        content: Some(Content::Work),
    };
    for_checkout(state, &c, checkout, branch)
}

/// The lease of a track's worktree, held by the session or person that
/// starts it, with what it holds said to be work. Like a lane's, it ends
/// when its branch is merged, and a start again keeps it.
pub fn for_track(
    state: &Path,
    track: &str,
    worktree: &Path,
    branch: &str,
    vars: &foremain_sys::ctx::Vars,
) -> Result<(), String> {
    let c = Checkout {
        id: format!("track-{track}"),
        owner: owner(Ask::BranchMerged, track, vars),
        whose: "track",
        content: Some(Content::Work),
    };
    for_checkout(state, &c, worktree, Some(branch))
}

/// What one round did with the lease of a cache in `room.caches`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CacheLease {
    /// It was taken now.
    Taken,
    /// Its size changed in the config, and the lease with it.
    Resized,
    /// It has one as the config says.
    Had,
    /// The folder is not there yet; it is leased once it is.
    NotThere,
    /// Another lease holds the folder.
    LeasedAs(String),
}

/// The lease of a cache named in `room.caches`: `cache-<name>`, promising
/// its size, until it is kept no more, saying it holds a cache, so that
/// `room end` lets it go once it is over its size (52.3).
pub fn for_cache(
    state: &Path,
    c: &foremain_core::room::Cache,
    folder: &Path,
    vars: &foremain_sys::ctx::Vars,
) -> Result<CacheLease, String> {
    if !folder.is_dir() {
        return Ok(CacheLease::NotThere);
    }
    let id = format!("cache-{}", c.name);
    let new = lease(Want {
        id: &id,
        owner: owner(Ask::Keep, &id, vars),
        path: folder,
        gib: c.gib,
        until: Until::Keep,
        why: "a cache named in room.caches",
        content: Some(Content::Cache),
        node: None,
        starting: None,
    })?;
    let leases = super::leases_in(state);
    let _held = line::lock(&line::room_in(state))?;
    let (all, _) = super::leases(&leases);
    if let Some(o) = all.iter().find(|o| o.path == new.path && o.id != id) {
        return Ok(CacheLease::LeasedAs(o.id.clone()));
    }
    let Some(old) = all.iter().find(|o| o.id == id) else {
        write_new(&leases, &new)?;
        return Ok(CacheLease::Taken);
    };
    // One put aside is ended as it is; the folder made again after it is
    // leased once that lease is gone.
    if old.phase == Phase::Ending || old.gib == new.gib && old.path == new.path {
        return Ok(CacheLease::Had);
    }
    if old.path != new.path {
        return Err(format!(
            "{id} leases {}, and room.caches names {}",
            old.path, new.path
        ));
    }
    let file = leases.join(format!("{id}.json"));
    let resized = Lease {
        gib: c.gib,
        ..old.clone()
    };
    write_private(&file, &text_of(&resized)?).map_err(|e| format!("{}: {e}", file.display()))?;
    Ok(CacheLease::Resized)
}

/// A checkout that work starts in.
struct Checkout {
    id: String,
    owner: Owner,
    /// What works in it, as said: `lane`, `track`.
    whose: &'static str,
    content: Option<Content>,
}

fn for_checkout(
    state: &Path,
    c: &Checkout,
    checkout: &Path,
    branch: Option<&str>,
) -> Result<(), String> {
    let whose = c.whose;
    let (until, why) = match branch {
        None => (
            Until::Keep,
            format!("the {whose} names no branch whose merge could end it"),
        ),
        Some(b) if Repo::discover(checkout).map_err(|e| e.to_string())?.trunk() == b => (
            Until::Keep,
            format!("the {whose} works on the trunk, which is never merged"),
        ),
        Some(b) => (
            until_merged(checkout, b.to_owned())?,
            format!("a {whose}'s checkout"),
        ),
    };
    let id = &c.id;
    let new = lease(Want {
        id,
        owner: c.owner.clone(),
        path: checkout,
        gib: LANE_GIB,
        until,
        why: &why,
        content: c.content.clone(),
        node: None,
        starting: None,
    })?;
    let leases = super::leases_in(state);
    let _held = line::lock(&line::room_in(state))?;
    let file = leases.join(format!("{id}.json"));
    let text = match fs::read_to_string(&file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return write_new(&leases, &new),
        Err(e) => return Err(format!("{}: {e}", file.display())),
    };
    let old = parse(&text).map_err(|e| format!("{}: {e}", file.display()))?;
    if old.path != new.path || old.phase == Phase::Ending {
        return Err(format!(
            "{} is held by {} for {}",
            file.display(),
            old.owner,
            old.path
        ));
    }
    let same_folder = (old.device, old.inode, old.uid) == (new.device, new.inode, new.uid);
    if same_folder && same_end(&old.until, &new.until) && old.owner == new.owner {
        return Ok(());
    }
    write_private(&file, &text_of(&new)?).map_err(|e| format!("{}: {e}", file.display()))
}

/// Whether two leases wait for the same thing, wherever the branch points.
fn same_end(a: &Until, b: &Until) -> bool {
    match (a, b) {
        (
            Until::BranchMerged { repo, branch, .. },
            Until::BranchMerged {
                repo: r, branch: b, ..
            },
        ) => repo == r && branch == b,
        _ => a == b,
    }
}

fn owner(ask: Ask, name: &str, vars: &foremain_sys::ctx::Vars) -> Owner {
    let named = |k: &[&str]| {
        k.iter()
            .find_map(|k| vars.raw(k).filter(|v| !v.is_empty()).map(str::to_owned))
    };
    let session = named(&["CLAUDE_CODE_SESSION_ID", "FOREMAIN_SESSION_ID"]);
    let (kind, name) = if ask == Ask::Job {
        (OwnerKind::Job, name.to_owned())
    } else if let Some(s) = session {
        (OwnerKind::Session, s)
    } else {
        let user = named(&["USER", "LOGNAME"]);
        let uid = || format!("uid {}", rustix::process::getuid().as_raw());
        (OwnerKind::Person, user.unwrap_or_else(uid))
    };
    Owner { kind, name }
}

/// Run the verb.
pub fn run(m: &ArgMatches, ctx: &crate::repo::Ctx, io: &mut crate::repo::Io<'_>) -> u8 {
    let name = m.get_one::<String>("name").map_or("", String::as_str);
    let why = m.get_one::<String>("why").map_or("", |w| w.trim());
    let gib = m.get_one::<u64>("gib").copied().unwrap_or(1);
    let starting = m.get_flag("starting");
    // Work not started yet is kept by an older version for a day.
    let ask = if starting {
        Ask::Days(1)
    } else {
        m.get_one::<Ask>("until").copied().unwrap_or(Ask::Keep)
    };
    let mut no = |what: &str, why: &str, fix: &str| refuse_to(io.err, "room take", what, why, fix);
    if !foremain_core::fleet::lane_name_ok(name) {
        return no(
            &format!("{name:?} cannot name a lease"),
            "a name has at most 100 letters, digits, `-`, `_` and `.`, and does not start with `.` or `-`",
            "choose another name",
        );
    }
    if why.is_empty() {
        return no(
            "a lease needs a reason",
            "--why is empty",
            "say what the folder is for with --why <text>",
        );
    }
    let leases = match super::leases_dir(ctx) {
        Ok(d) => d,
        Err(e) => return no("no place for the lease", &e, "set HOME or XDG_STATE_HOME"),
    };
    let taken = leases.join(format!("{name}.json"));
    if fs::symlink_metadata(&taken).is_ok() {
        return no(
            &format!("a lease named {name} exists"),
            &format!("{} is there", taken.display()),
            "choose another name",
        );
    }
    let until = match ask {
        Ask::Job => caller(),
        Ask::BranchMerged => branch_here(&ctx.cwd),
        Ask::Days(days) => Ok(Until::Days { days }),
        Ask::Keep => Ok(Until::Keep),
    };
    let until = match until {
        Ok(u) => u,
        Err(e) => {
            return no(
                "nothing here can end the lease",
                &e,
                "use --until days:<n>, or for branch-merged run it in a checkout of the branch",
            );
        }
    };
    let path = ctx.cwd.join(name);
    if fs::symlink_metadata(&path).is_ok() {
        return no(
            &format!("cannot make {}", path.display()),
            "it exists",
            "choose a name that is free here",
        );
    }
    let h = match here(ctx) {
        Ok(h) => h,
        Err((what, why, fix)) => return no(what, &why, fix),
    };
    let t = Taking {
        name,
        why,
        gib,
        until,
        owner: owner(ask, name, &ctx.vars),
        leases,
        path,
        here: h,
    };
    in_line(m, ctx, io, t)
}

/// What standing in line on this machine needs.
struct Here {
    state: std::path::PathBuf,
    floor: u64,
    device: u64,
    boot: String,
    process: foremain_core::resource::Process,
}

/// [`Here`], or what is missing: what, why and the fix.
fn here(ctx: &crate::repo::Ctx) -> Result<Here, (&'static str, String, &'static str)> {
    let state = (ctx.vars.paths().state()).map_err(|e| {
        (
            "no place for the line",
            e.to_string(),
            "set HOME or XDG_STATE_HOME",
        )
    })?;
    let floor = floor_of(&crate::user_config::load(&ctx.vars)).map_err(|e| {
        (
            "the settings cannot be used",
            e,
            "correct section fleet of the user config",
        )
    })?;
    let device = fs::metadata(&ctx.cwd)
        .map(|m| MetadataExt::dev(&m))
        .map_err(|e| {
            (
                "cannot read this folder",
                e.to_string(),
                "run it in a folder you can read",
            )
        })?;
    let proc_fix = |e| ("cannot stand in line", e, "run it where /proc can be read");
    Ok(Here {
        state,
        floor,
        device,
        boot: procs::boot_id().map_err(proc_fix)?,
        process: line::me().map_err(proc_fix)?,
    })
}

/// One who stands in line for room.
struct Waiter<'a> {
    room: &'a Path,
    disk: &'a Disk<'a>,
    me: &'a Entry,
    boot: &'a str,
    /// `--wait`: `None` to ask once, 0 to wait without a limit, else seconds.
    limit: Option<i64>,
}

/// Ask until granted. Out of the line, with the exit code, when the room
/// is refused once without `--wait`, the limit comes, or nobody reads the
/// output any more.
fn stand_in_line(
    w: &Waiter<'_>,
    vars: &foremain_sys::ctx::Vars,
    io: &mut crate::repo::Io<'_>,
) -> Result<(), u8> {
    let name = &w.me.id;
    let out = |io: &mut crate::repo::Io<'_>, what: String, why: String, fix: &str| {
        let _ = line::leave(w.room, w.me);
        refuse_to(io.err, "room take", &what, &why, fix)
    };
    let mut said: Option<Reason> = None;
    loop {
        let now = foremain_sys::clock::unix_secs();
        // The floor is read again, so a waiter follows a changed config; a
        // config that cannot be read keeps the last floor.
        if let Ok(f) = floor_of(&crate::user_config::load(vars)) {
            w.disk.floor.set(f);
        }
        let tried = line::attempt(w.room, &[w.disk], w.me, now, &|p| line::alive(p, w.boot));
        let (reason, place) = match tried {
            Ok(Attempt::Granted) => return Ok(()),
            Ok(Attempt::Waits(r, p)) => (r, p),
            Ok(Attempt::Refused(r)) => {
                let fix = match r {
                    Reason::Never { most, .. } => {
                        format!("ask for at most {} GiB with --gib", most / GIB)
                    }
                    _ => "ask for less with --gib".to_owned(),
                };
                return Err(out(
                    io,
                    format!("{name} can never be granted on this machine"),
                    r.to_string(),
                    &fix,
                ));
            }
            Err(e) => {
                return Err(out(
                    io,
                    format!("{name} cannot stand in line"),
                    e,
                    "take it again",
                ));
            }
        };
        let Some(limit) = w.limit else {
            return Err(out(
                io,
                format!("no room for {name} now"),
                reason.to_string(),
                "wait for it with --wait [LIMIT], or ask for less with --gib",
            ));
        };
        if said.as_ref() != Some(&reason) {
            crate::say!(io.err, "room take: {name} waits, {place} in line: {reason}");
            said = Some(reason.clone());
        }
        if limit > 0 && now - w.me.since >= limit {
            out(
                io,
                format!("no room for {name} within the limit"),
                reason.to_string(),
                "wait longer, or ask for less with --gib",
            );
            return Err(LIMIT_REACHED);
        }
        if output_closed() {
            let _ = line::leave(w.room, w.me);
            return Err(1);
        }
        std::thread::sleep(POLL);
    }
}

/// What a take that passed every check asks for.
struct Taking<'a> {
    name: &'a str,
    why: &'a str,
    gib: u64,
    until: Until,
    owner: Owner,
    leases: std::path::PathBuf,
    path: std::path::PathBuf,
    here: Here,
}

/// Stand in line until the room is granted, then write the lease and print
/// the folder.
fn in_line(
    m: &ArgMatches,
    ctx: &crate::repo::Ctx,
    io: &mut crate::repo::Io<'_>,
    t: Taking<'_>,
) -> u8 {
    let Taking {
        name,
        why,
        gib,
        until,
        owner,
        leases,
        path,
        here:
            Here {
                state,
                floor,
                device,
                boot,
                process,
            },
    } = t;
    let me = Entry {
        id: name.to_owned(),
        who: owner.to_string(),
        need: Need::of(Kind::Disk, gib.saturating_mul(GIB)),
        since: foremain_sys::clock::unix_secs(),
        process,
        why: String::new(),
    };
    let want = |_: &Entry| -> Result<(), String> {
        let starting = if m.get_flag("starting") {
            Some(starter()?)
        } else {
            None
        };
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .map_err(|e| format!("cannot make {}: {e}", path.display()))?;
        let made = lease(Want {
            id: name,
            owner: owner.clone(),
            path: &path,
            gib,
            until: until.clone(),
            why,
            content: m
                .get_one::<String>("content")
                .map(|c| Content::from_word(c)),
            node: m.get_one::<String>("node").cloned(),
            starting,
        })
        .and_then(|l| write_new(&leases, &l));
        if made.is_err() {
            let _ = fs::remove_dir(&path);
        }
        made
    };
    let undo = |id: &str| -> Result<(), String> {
        let file = leases.join(format!("{id}.json"));
        fs::remove_file(&file).map_err(|e| format!("{}: {e}", file.display()))?;
        let _ = fs::remove_dir(&path);
        Ok(())
    };
    let disk = Disk {
        leases: leases.clone(),
        at: ctx.cwd.clone(),
        device,
        floor: std::cell::Cell::new(floor),
        boot: boot.clone(),
        write: Box::new(want),
        undo: Box::new(undo),
    };
    let room = line::room_in(&state);
    let limit = m.get_one::<i64>("wait").copied();
    if let Err(code) = stand_in_line(
        &Waiter {
            room: &room,
            disk: &disk,
            me: &me,
            boot: &boot,
            limit,
        },
        &ctx.vars,
        io,
    ) {
        return code;
    }
    let kept = super::warn::asked(&state, me.since, gib).map_err(|e| e.to_string());
    if let Err(e) = kept {
        crate::say!(io.err, "the early warning does not count this ask: {e}");
    }
    crate::say!(
        io.out,
        "{}",
        fs::canonicalize(&path)
            .unwrap_or_else(|_| path.clone())
            .display()
    );
    0
}

/// `fleet.min_disk_gib` of the user config, in bytes.
pub(super) fn floor_of(u: &crate::user_config::Loaded) -> Result<u64, String> {
    let f = u.or_default().parse_section::<FleetConfig>("fleet")?;
    Ok(f.unwrap_or_default().min_disk_gib.saturating_mul(GIB))
}

/// Whether nobody reads this process's output any more: whoever waits for
/// it has gone, so it leaves the line.
fn output_closed() -> bool {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    let out = std::io::stdout();
    let mut fds = [PollFd::new(&out, PollFlags::empty())];
    let zero = Timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    poll(&mut fds, Some(&zero)).is_ok()
        && fds[0].revents().intersects(PollFlags::ERR | PollFlags::HUP)
}
