//! `foremain room take`: make a folder and write its lease (design 52.1); and
//! the lease a lane's checkout takes when the lane starts.

use std::fs;
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt};
use std::path::Path;

use clap::{Arg, ArgMatches, Command, value_parser};
use foremain_core::room::{LEASE_SCHEMA, Lease, Owner, OwnerKind, Phase, Until, parse};

use crate::tools::common::{Repo, git, refuse_to, write_private};
use crate::tools::procs;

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
                .required(true)
                .value_parser(value_parser!(u64).range(1..=1_000_000))
                .help("The most it will hold, GiB"),
        )
        .arg(
            Arg::new("until")
                .long("until")
                .value_name("END")
                .required(true)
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
}

/// What a new lease says about a folder that exists.
struct Want<'a> {
    id: &'a str,
    owner: Owner,
    path: &'a Path,
    gib: u64,
    until: Until,
    why: &'a str,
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
        content: None,
        node: None,
        starting: None,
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
fn caller() -> Result<Until, String> {
    let pid = i64::from(std::os::unix::process::parent_id());
    let start = procs::start_ticks(pid)
        .ok_or_else(|| format!("the start of process {pid} cannot be read from /proc"))?;
    let boot = procs::boot_id()?;
    Ok(Until::Job { pid, start, boot })
}

/// What a lane's checkout is expected to hold, GiB.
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
    let (until, why) = match branch {
        None => (
            Until::Keep,
            "the lane names no branch whose merge could end it",
        ),
        Some(b) if Repo::discover(checkout).map_err(|e| e.to_string())?.trunk() == b => (
            Until::Keep,
            "the lane works on the trunk, which is never merged",
        ),
        Some(b) => (until_merged(checkout, b.to_owned())?, "a lane's checkout"),
    };
    let id = format!("lane-{lane}");
    let new = lease(Want {
        id: &id,
        owner: Owner {
            kind: OwnerKind::Lane,
            name: lane.to_owned(),
        },
        path: checkout,
        gib: LANE_GIB,
        until,
        why,
    })?;
    let leases = super::leases_in(state);
    let file = leases.join(format!("{id}.json"));
    let text = match fs::read_to_string(&file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return write_new(&leases, &new),
        Err(e) => return Err(format!("{}: {e}", file.display())),
    };
    let old = parse(&text).map_err(|e| format!("{}: {e}", file.display()))?;
    if old.owner != new.owner || old.path != new.path || old.phase == Phase::Ending {
        return Err(format!(
            "{} is held by {} for {}",
            file.display(),
            old.owner,
            old.path
        ));
    }
    let same_folder = (old.device, old.inode, old.uid) == (new.device, new.inode, new.uid);
    if same_folder && same_end(&old.until, &new.until) {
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
    let ask = m.get_one::<Ask>("until").copied().unwrap_or(Ask::Keep);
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
    if let Err(e) = fs::DirBuilder::new().mode(0o700).create(&path) {
        return no(
            &format!("cannot make {}", path.display()),
            &e.to_string(),
            "choose a name that is free here",
        );
    }
    let made = lease(Want {
        id: name,
        owner: owner(ask, name, &ctx.vars),
        path: &path,
        gib,
        until,
        why,
    })
    .and_then(|l| write_new(&leases, &l).map(|()| l));
    match made {
        Ok(l) => {
            let state = ctx.vars.paths().state().map_err(|e| e.to_string());
            let kept = state
                .and_then(|s| super::warn::asked(&s, l.taken_at, gib).map_err(|e| e.to_string()));
            if let Err(e) = kept {
                crate::say!(io.err, "the early warning does not count this ask: {e}");
            }
            crate::say!(io.out, "{}", l.path);
            0
        }
        Err(e) => no(
            &format!("{} has no lease", path.display()),
            &e,
            "the new folder is empty: remove it, then take it again",
        ),
    }
}
