//! `foremain room end`: read the proofs of design 52.3 for every lease and
//! print the decision with every reason. The lease's repository is fetched.
//! With `--dry-run` no lease is written and nothing is removed; without it,
//! [`remove`] acts on the decision.

pub(super) mod listed;
pub(super) mod remove;

use std::cell::OnceCell;
use std::collections::BTreeSet;
use std::fs;
use std::io::{ErrorKind, Read as _};
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use clap::{Arg, ArgAction, ArgMatches, Command};
use foremain_core::git_text;
use foremain_core::reap::MergeState;
use foremain_core::room::{
    self as core, Clock, Decision, Facts, Identity, JobSeen, Lease, Processes, Tree, Until,
};
use foremain_git::{Outcome, run as run_program, run_input};

use crate::tools::common::{GIT_TIMEOUT, Repo, describe, git, net_timeout, refuse_to};
use crate::tools::procs;
use crate::tools::reap::{branch_merge, gather_remotes};

const PROBE: Duration = Duration::from_secs(20);
/// How a `CACHEDIR.TAG` file begins.
const CACHE_TAG: &[u8] = b"Signature: 8a477f597d28d172789f06886806bc55";

/// The `end` verb.
pub fn command() -> Command {
    Command::new("end")
        .about("End the leases whose end has come: put each folder aside and remove it after room.grace_hours, when every proof holds that nothing is lost. Off unless room.end is true. It runs git fetch in the lease's repository. `foremain room back <lease>` gives a folder back before it is removed")
        .arg(
            Arg::new("lease")
                .value_name("LEASE")
                .num_args(0..)
                .help("Only these leases; all of them when none is named"),
        )
        .arg(
            Arg::new("dry-run")
                .long("dry-run")
                .action(ArgAction::SetTrue)
                .help("Only say for each lease keep, end or stays, with every reason; write no lease and remove nothing"),
        )
}

/// Run the verb.
pub fn run(m: &ArgMatches, ctx: &crate::repo::Ctx, io: &mut crate::repo::Io<'_>) -> u8 {
    let dry = m.get_flag("dry-run");
    let config = match super::config(ctx.user_config()) {
        Ok(c) => c,
        Err(e) if !dry => {
            return refuse_to(
                io.err,
                "room end",
                "the settings cannot be used",
                &e,
                "correct section room of the user config",
            );
        }
        Err(_) => core::Config::default(),
    };
    if !dry && !config.end {
        return refuse_to(
            io.err,
            "room end",
            "removing leased folders is off on this machine",
            "room.end is not true in the user config",
            "foremain room end --dry-run shows what would go; set room.end: true to let it go",
        );
    }
    let dir = match super::leases_dir(ctx) {
        Ok(d) => d,
        Err(e) => {
            return refuse_to(
                io.err,
                "room end",
                "no place to look for leases",
                &e,
                "set HOME or XDG_STATE_HOME",
            );
        }
    };
    let only: Vec<&str> = m
        .get_many::<String>("lease")
        .into_iter()
        .flatten()
        .map(String::as_str)
        .collect();
    let (leases, _) = super::leases(&dir);
    if let Some(n) = only.iter().find(|n| !leases.iter().any(|l| l.id == **n)) {
        return refuse_to(
            io.err,
            "room end",
            &format!("no lease is named {n:?}"),
            &format!("{} has none", dir.display()),
            "foremain room list names the leases",
        );
    }
    if !dry {
        return remove::run(&remove::Round::new(&dir, ctx, &config), &only, io);
    }
    let (leases, bad) = super::leases(&dir);
    let rules = Rules::of(&config, &ctx.vars);
    let look = Look::new(&leases, &bad, &dir, ctx, &rules);
    let (mut keep, mut end, mut stays) = (0, 0, bad.len());
    for l in leases
        .iter()
        .filter(|l| only.is_empty() || only.contains(&&*l.id))
    {
        let (word, why) = match look.decide(l) {
            Decision::Keep { why } => {
                keep += 1;
                ("keep", vec![why])
            }
            Decision::End { proofs } => {
                end += 1;
                // A dry run lists it toward the hundred before removal.
                if let Err(e) = listed::add(&dir, core::Said::Listed, l, &proofs) {
                    crate::say!(io.err, "room end: {} was not listed: {e}", l.id);
                }
                ("end", proofs)
            }
            Decision::Stays { because } => {
                stays += 1;
                ("stays", because)
            }
        };
        say(io, word, l, &why);
    }
    say_bad(io, &bad);
    crate::say!(
        io.out,
        "{keep} keep, {end} end, {stays} stay; dry run: nothing was removed"
    );
    crate::say!(io.out, "{}", listed::words(&listed::gate(&dir)));
    0
}

fn say(io: &mut crate::repo::Io<'_>, word: &str, l: &Lease, why: &[String]) {
    crate::say!(io.out, "{word:<5}  {}  {}", l.id, super::plain(&l.path));
    for w in why {
        crate::say!(io.out, "         {}", super::plain(w));
    }
}

fn say_bad(io: &mut crate::repo::Io<'_>, bad: &[super::BadLease]) {
    for b in bad {
        crate::say!(
            io.out,
            "stays  its lease cannot be read: {}",
            super::plain(&b.why)
        );
    }
}

/// What the user config says of removal that a decision reads.
#[derive(Debug, Clone, Default)]
pub(super) struct Rules {
    /// `room.end_work`.
    work_may_go: bool,
    /// Each cache of `room.caches`: its folder, links resolved, and size.
    caches: Vec<(String, u64)>,
}

impl Rules {
    pub(super) fn of(c: &core::Config, vars: &foremain_sys::ctx::Vars) -> Self {
        let caches = c
            .caches
            .iter()
            .filter_map(|k| {
                let p = super::cache_folder(k, vars)?;
                let p = fs::canonicalize(&p).unwrap_or(p);
                Some((p.to_string_lossy().into_owned(), k.gib))
            })
            .collect();
        Self {
            work_may_go: c.end_work,
            caches,
        }
    }

    /// The size of the cache whose folder is `path`, when one is named.
    fn cache_size(&self, path: &str) -> Option<u64> {
        self.caches.iter().find(|(p, _)| p == path).map(|(_, g)| *g)
    }
}

/// One look at every lease; what is the same for all is read once.
struct Look<'a> {
    leases: &'a [Lease],
    bad: &'a [super::BadLease],
    dir: &'a Path,
    ctx: &'a crate::repo::Ctx,
    rules: &'a Rules,
    proc: &'a Path,
    running: OnceCell<Result<Running, String>>,
    containers: OnceCell<Result<Vec<Container>, String>>,
    synced: OnceCell<bool>,
}

impl<'a> Look<'a> {
    fn new(
        leases: &'a [Lease],
        bad: &'a [super::BadLease],
        dir: &'a Path,
        ctx: &'a crate::repo::Ctx,
        rules: &'a Rules,
    ) -> Self {
        Self {
            leases,
            bad,
            dir,
            ctx,
            rules,
            proc: Path::new("/proc"),
            running: OnceCell::new(),
            containers: OnceCell::new(),
            synced: OnceCell::new(),
        }
    }

    /// No process, no container and a clock in step, for a test.
    #[cfg(test)]
    fn be_quiet(&self) {
        let _ = self.running.set(Ok(Running {
            procs: Vec::new(),
            unread: Vec::new(),
            passed_over: Vec::new(),
            others: 0,
        }));
        let _ = self.containers.set(Ok(Vec::new()));
        let _ = self.synced.set(true);
    }

    fn decide(&self, l: &Lease) -> Decision {
        // Whether the end has come is cheap to read, and most leases run.
        let mut f = self.end_facts(l);
        let held = Some(Ok(l.clone()));
        let first = core::decide(held.as_ref(), &f);
        if matches!(first, Decision::Keep { .. }) {
            return first;
        }
        self.use_facts(l, &mut f);
        self.tree_facts(l, &mut f);
        core::decide(held.as_ref(), &f)
    }

    /// For a lease that says it holds a cache: the size `room.caches` sets
    /// for its folder and what the folder uses, read within 10 seconds.
    fn cache_use(&self, l: &Lease) -> Option<core::CacheUse> {
        if l.content != Some(core::Content::Cache) || l.phase == core::Phase::Ending {
            return None;
        }
        let gib = self.rules.cache_size(&l.path)?;
        let until = std::time::Instant::now() + Duration::from_secs(super::disk::MEASURE_SECS);
        Some(core::CacheUse {
            gib,
            used: super::disk::size(Path::new(&l.path), l.device, until),
        })
    }

    fn end_facts(&self, l: &Lease) -> Facts {
        let (merge, tip, own_commit) = match &l.until {
            // Nothing asks for the branch of a folder that was put aside.
            _ if l.phase == core::Phase::Ending => (unknown("not asked"), unread(), unread()),
            Until::BranchMerged {
                repo, branch, tip, ..
            } => self.branch(Path::new(repo), branch, tip),
            _ => (unknown("no branch"), unread(), unread()),
        };
        Facts {
            me: rustix::process::getuid().as_raw(),
            now: clock(self.proc),
            clock_synced: (matches!(l.until, Until::Days { .. }) || l.phase == core::Phase::Ending)
                && *self.synced.get_or_init(clock_synced),
            last_look: None,
            job: match l.until {
                Until::Job { pid, .. } => job(self.proc, pid),
                _ => unread(),
            },
            merge,
            tip,
            own_commit,
            identity: unread(),
            real_path: l.path.clone(),
            mounts_inside: unread(),
            lock: unread(),
            open: unread(),
            containers: unread(),
            leased_inside: Vec::new(),
            trees: unread(),
            links_out: 0,
            work_may_go: self.rules.work_may_go,
            cache: self.cache_use(l),
        }
    }

    fn branch(
        &self,
        repo: &Path,
        branch: &str,
        leased_at: &str,
    ) -> (MergeState, Result<String, String>, Result<bool, String>) {
        let repo = match Repo::discover(repo) {
            Ok(r) => r,
            Err(e) => {
                let e = e.to_string();
                return (unknown(&e), Err(e.clone()), Err(e));
            }
        };
        let name = format!("refs/heads/{branch}");
        let tip =
            git(&repo.main, &["rev-parse", "-q", "--verify", &name]).map(|t| t.trim().to_owned());
        let rm = gather_remotes(&repo, &self.ctx.vars);
        let merge = branch_merge(&repo, &rm, branch);
        let own = match &merge {
            MergeState::Merged { pr: Some(_), .. } => Ok(true),
            MergeState::Merged { .. } => own_commit(&repo, &name, leased_at),
            _ => Err("the branch is not merged".to_owned()),
        };
        (merge, tip, own)
    }

    /// Whether it is the leased folder and who uses it.
    fn use_facts(&self, l: &Lease, f: &mut Facts) {
        let path = Path::new(&l.path);
        f.identity = fs::symlink_metadata(path)
            .map_err(|e| e.to_string())
            .and_then(|m| {
                if m.is_dir() {
                    Ok(Identity {
                        device: MetadataExt::dev(&m),
                        inode: m.ino(),
                        uid: m.uid(),
                    })
                } else {
                    Err("it is not a folder".to_owned())
                }
            });
        let real = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        f.real_path = real.to_string_lossy().into_owned();
        f.mounts_inside = mounts_inside(self.proc, &real);
        f.lock = lock_holder(&self.dir.join(format!("{}.lock", l.id)));
        f.open = self
            .running
            .get_or_init(|| running(self.proc, f.me))
            .as_ref()
            .map(|r| r.inside(&real))
            .map_err(Clone::clone);
        f.containers = self
            .containers
            .get_or_init(containers)
            .as_ref()
            .map(|c| {
                // A container names a folder by the path it had.
                let was = l.ending.as_ref().map(|e| mounting(c, Path::new(&e.from)));
                let mut by = mounting(c, &real);
                by.extend(was.into_iter().flatten());
                by.dedup();
                by
            })
            .map_err(Clone::clone);
        f.leased_inside = self
            .leases
            .iter()
            .filter(|o| o.id != l.id && Path::new(&o.path).starts_with(&real))
            .map(|o| format!("{} (lease {})", o.path, o.id))
            .collect();
        // A lease nobody can read still holds its folder. When it does not
        // say which one, that may lie in any other.
        f.leased_inside.extend(self.bad.iter().filter_map(|b| {
            let inside = b.path.as_ref().map(|p| {
                let p = fs::canonicalize(p).unwrap_or_else(|_| p.clone());
                p.starts_with(&real).then(|| p.display().to_string())
            });
            let at = inside.unwrap_or_else(|| Some("perhaps one".to_owned()))?;
            Some(format!("{at} (its lease cannot be read: {})", b.why))
        }));
    }

    /// What git lacks of the folder. Half a removed tree cannot say, so a
    /// folder put aside is not asked.
    fn tree_facts(&self, l: &Lease, f: &mut Facts) {
        if l.phase == core::Phase::Ending {
            return;
        }
        let real = PathBuf::from(&f.real_path);
        match search(&real) {
            Ok(s) => {
                f.links_out = s.links_out;
                let mut trees: Vec<Tree> = s.repos.iter().map(|r| self.tree(&real, r)).collect();
                trees.extend(s.other_device.iter().map(|p| not_searched(p)));
                match enclosing(&real) {
                    Ok(top) => trees.extend(top.map(|top| around(&top, &real, &s.repos))),
                    Err(e) => {
                        f.trees = Err(e);
                        return;
                    }
                }
                f.trees = Ok(trees);
            }
            Err(e) => f.trees = Err(e),
        }
    }

    fn tree(&self, folder: &Path, r: &Found) -> Tree {
        let common = git(
            &r.path,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        )
        .and_then(|c| fs::canonicalize(c.trim_end_matches('\n')).map_err(|e| e.to_string()));
        let (commits, used) = match common {
            Err(e) => (Err(e.clone()), Err(e)),
            Ok(c) if c.starts_with(folder) => (
                self.unpushed(&r.path),
                git(&r.path, &["worktree", "list", "--porcelain"]).map(|t| outside(&t, folder)),
            ),
            Ok(_) => (detached_only_here(&r.path), Ok(Vec::new())),
        };
        Tree {
            path: r.path.to_string_lossy().into_owned(),
            files_only_here: if r.worktree {
                files_only_here(&r.path, Path::new("")).map(named)
            } else {
                Ok(Vec::new())
            },
            commits_only_here: commits,
            used_from_outside: used,
        }
    }

    /// Commits of any branch, tag, stash or checked-out head that no remote
    /// has now. A remote inside a leased folder is no other place: it may go
    /// in the same round.
    fn unpushed(&self, repo: &Path) -> Result<usize, String> {
        let mut here = BTreeSet::new();
        let refs = git(repo, &["for-each-ref", "--format=%(objectname) %(refname)"])?;
        for line in refs.lines() {
            match line.split_once(' ') {
                Some((sha, name)) if !name.starts_with("refs/remotes/") => {
                    here.insert(sha.to_owned());
                }
                _ => {}
            }
        }
        let stashes = git(repo, &["stash", "list", "--format=%H"])?;
        here.extend(stashes.lines().map(str::to_owned));
        let trees = git(repo, &["worktree", "list", "--porcelain"])?;
        here.extend(
            git_text::parse_worktree_list(&trees)
                .into_iter()
                .filter_map(|w| w.head)
                .filter(|h| h.bytes().any(|b| b != b'0')),
        );
        if here.is_empty() {
            return Ok(0);
        }
        let mut there = BTreeSet::new();
        let mut problems = Vec::new();
        for r in git(repo, &["remote"])?.lines() {
            let url = git(repo, &["remote", "get-url", r])?;
            if let Some(p) = local_path(repo, url.trim_end_matches('\n')) {
                let real = fs::canonicalize(&p).unwrap_or(p);
                if self.leases.iter().any(|l| real.starts_with(&l.path)) {
                    continue;
                }
            }
            let quiet = [("GIT_TERMINAL_PROMPT", "0")];
            let net = net_timeout(&self.ctx.vars);
            match run_input("git", ["ls-remote", r], Some(repo), &quiet, b"", net) {
                Outcome::Success(o) => there.extend(
                    o.stdout
                        .lines()
                        .filter_map(|l| l.split_once('\t'))
                        .map(|(sha, _)| sha.to_owned()),
                ),
                other => problems.push(describe(&format!("git ls-remote {r}"), &other)),
            }
        }
        // A tip this repository has never fetched says nothing about its
        // commits.
        let asked = lines(there.iter());
        let known = fed(repo, &["cat-file", "--batch-check=%(objectname)"], &asked)?;
        let known = known
            .lines()
            .filter(|l| !l.contains(' '))
            .map(|s| format!("^{s}"));
        let ask = lines(here.into_iter().chain(known));
        let n = fed(repo, &["rev-list", "--count", "--stdin"], &ask)?;
        let n: usize = n.trim().parse().map_err(|e| format!("git rev-list: {e}"))?;
        if n > 0 && !problems.is_empty() {
            return Err(problems.join("; "));
        }
        Ok(n)
    }
}

/// A fact nobody has read yet, which counts against the removal.
fn unread<T>() -> Result<T, String> {
    Err("not looked at".to_owned())
}

fn unknown(why: &str) -> MergeState {
    MergeState::Unknown {
        why: why.to_owned(),
    }
}

fn lines(items: impl Iterator<Item = impl AsRef<str>>) -> String {
    items.fold(String::new(), |s, i| s + i.as_ref() + "\n")
}

/// Run git with `input` on its standard input.
fn fed(dir: &Path, args: &[&str], input: &str) -> Result<String, String> {
    match run_input("git", args, Some(dir), &[], input.as_bytes(), GIT_TIMEOUT) {
        Outcome::Success(o) => Ok(o.stdout),
        other => Err(describe(&format!("git {}", args.join(" ")), &other)),
    }
}

/// Whether a commit was made on a merged branch after its lease was taken,
/// when it pointed to `leased_at`. The branch's own log tells one from a
/// pull or a merge of the trunk or of the branch it was begun on.
fn own_commit(repo: &Repo, name: &str, leased_at: &str) -> Result<bool, String> {
    let log = git(&repo.main, &["log", "-g", "--format=%H %gs", name, "--"])?;
    Ok(log
        .lines()
        .filter_map(|l| l.split_once(' '))
        .take_while(|(sha, _)| *sha != leased_at)
        .any(|(_, what)| what.starts_with("commit") || what.starts_with("cherry-pick")))
}

/// For a worktree whose repository lies outside the folder: commits of a
/// detached head that no ref there holds.
fn detached_only_here(tree: &Path) -> Result<usize, String> {
    match foremain_git::git(["symbolic-ref", "-q", "HEAD"], Some(tree), GIT_TIMEOUT) {
        Outcome::Success(_) => return Ok(0),
        Outcome::Failed(o) if o.code == Some(1) => {}
        other => return Err(describe("git symbolic-ref", &other)),
    }
    let n = git(
        tree,
        &["rev-list", "--count", "HEAD", "--not", "--glob=refs/*"],
    )?;
    n.trim().parse().map_err(|e| format!("git rev-list: {e}"))
}

/// Worktrees in `git worktree list --porcelain` that lie outside `folder`.
fn outside(list: &str, folder: &Path) -> Vec<String> {
    git_text::parse_worktree_list(list)
        .into_iter()
        .filter(|w| !w.bare)
        .map(|w| w.path)
        .filter(|p| {
            let real = fs::canonicalize(p).unwrap_or_else(|_| PathBuf::from(p));
            !real.starts_with(folder)
        })
        .collect()
}

/// The folder a remote's address names, when it is one on this machine.
fn local_path(repo: &Path, url: &str) -> Option<PathBuf> {
    if let Some(p) = url.strip_prefix("file://") {
        return Some(PathBuf::from(p));
    }
    let host = url
        .find(':')
        .is_some_and(|c| !url[..c].contains('/') || url[c..].starts_with("://"));
    (!host).then(|| repo.join(url))
}

/// The nearest folder above `folder` that is a git worktree; none when
/// `folder` is the top of one itself.
fn enclosing(folder: &Path) -> Result<Option<PathBuf>, String> {
    for d in folder.ancestors() {
        let p = d.join(".git");
        match fs::symlink_metadata(&p) {
            Ok(_) => return Ok(Some(d.to_path_buf()).filter(|d| d != folder)),
            Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {}
            Err(e) => return Err(format!("{}: {e}", p.display())),
        }
    }
    Ok(None)
}

/// The worktree at `top` that `folder` lies in, by the folder's files alone:
/// its repository stays. Trees found inside the folder answer for themselves.
fn around(top: &Path, folder: &Path, inside: &[Found]) -> Tree {
    let files = folder
        .strip_prefix(top)
        .map_err(|e| e.to_string())
        .and_then(|rel| files_only_here(top, rel))
        .map(|mut v| {
            v.retain(|(p, _)| {
                let p = top.join(p);
                !inside.iter().any(|r| r.worktree && p.starts_with(&r.path))
            });
            named(v)
        });
    Tree {
        path: top.to_string_lossy().into_owned(),
        files_only_here: files,
        commits_only_here: Ok(0),
        used_from_outside: Ok(Vec::new()),
    }
}

/// A folder on another device, which counts as not read.
fn not_searched(p: &Path) -> Tree {
    Tree {
        path: p.to_string_lossy().into_owned(),
        files_only_here: Err("it lies on another device and was not searched".to_owned()),
        commits_only_here: Ok(0),
        used_from_outside: Ok(Vec::new()),
    }
}

/// The files with what is said of each.
fn named(files: Vec<(String, &str)>) -> Vec<String> {
    files.into_iter().map(|(p, say)| p + say).collect()
}

/// Files under `part` of a worktree that git does not have, each with what
/// is to be said of it. An empty `part` is the whole worktree.
fn files_only_here(top: &Path, part: &Path) -> Result<Vec<(String, &'static str)>, String> {
    let part = part.to_str().ok_or("the path is not UTF-8")?;
    let part = if part.is_empty() { "." } else { part };
    let status = git(
        top,
        &[
            "--literal-pathspecs",
            "--no-optional-locks",
            "-c",
            "core.fsmonitor=false",
            "status",
            "--porcelain",
            "--ignored",
            "--untracked-files=all",
            "--ignore-submodules=none",
            "-z",
            "--",
            part,
        ],
    )?;
    let s = git_text::parse_status_z(&status);
    let ignored = s.ignored.into_iter().filter(|p| !in_cache(top, p));
    let changed = s.changed.into_iter().chain(s.untracked);
    let mut v: Vec<(String, &str)> = changed.map(|p| (p, "")).collect();
    v.extend(ignored.map(|p| (p, " (ignored)")));
    // `git status` is silent about files marked assume-unchanged or
    // skip-worktree, whatever they hold.
    for e in git(
        top,
        &["--literal-pathspecs", "ls-files", "-v", "-z", "--", part],
    )?
    .split('\0')
    {
        let Some((mark, p)) = e.split_once(' ') else {
            continue;
        };
        let hidden = mark == "S" || mark.starts_with(|c: char| c.is_ascii_lowercase());
        if hidden && fs::symlink_metadata(top.join(p)).is_ok() {
            v.push((p.to_owned(), " (hidden from git status)"));
        }
    }
    Ok(v)
}

/// Whether `rel` lies in a folder below `top` that a `CACHEDIR.TAG` marks as
/// a cache.
fn in_cache(top: &Path, rel: &str) -> bool {
    let tagged = |d: &Path| {
        let mut head = [0u8; CACHE_TAG.len()];
        fs::File::open(top.join(d).join("CACHEDIR.TAG"))
            .and_then(|mut f| f.read_exact(&mut head))
            .is_ok_and(|()| head == CACHE_TAG)
    };
    Path::new(rel)
        .ancestors()
        .filter(|d| !d.as_os_str().is_empty())
        .any(tagged)
}

/// A git repository or worktree found in a folder.
#[derive(Debug, PartialEq, Eq)]
struct Found {
    path: PathBuf,
    /// It has files checked out; otherwise it is a bare repository or a
    /// submodule's.
    worktree: bool,
}

#[derive(Debug, Default)]
struct Search {
    repos: Vec<Found>,
    links_out: usize,
    /// Folders on another device, which were not looked into.
    other_device: Vec<PathBuf>,
}

/// Find every git tree below `folder` and count the links that lead out. It
/// follows no link and stays on the folder's file system.
fn search(folder: &Path) -> Result<Search, String> {
    let at = |p: &Path, e: std::io::Error| format!("{}: {e}", p.display());
    let m = fs::symlink_metadata(folder).map_err(|e| at(folder, e))?;
    search_on(folder, MetadataExt::dev(&m))
}

fn search_on(folder: &Path, device: u64) -> Result<Search, String> {
    let at = |p: &Path, e: std::io::Error| format!("{}: {e}", p.display());
    let mut out = Search::default();
    let mut stack = vec![folder.to_path_buf()];
    while let Some(d) = stack.pop() {
        let mut dirs = Vec::new();
        let mut names = BTreeSet::new();
        for e in fs::read_dir(&d).map_err(|e| at(&d, e))? {
            let e = e.map_err(|e| at(&d, e))?;
            let p = e.path();
            let m = fs::symlink_metadata(&p).map_err(|e| at(&p, e))?;
            if m.is_symlink() {
                out.links_out += usize::from(leads_out(&p, folder));
            } else if m.is_dir() {
                if MetadataExt::dev(&m) == device {
                    dirs.push(p);
                } else {
                    out.other_device.push(p);
                }
            }
            names.insert(e.file_name());
        }
        let has = |n: &str| names.contains(std::ffi::OsStr::new(n));
        let git_dir = has("HEAD") && has("objects") && has("refs");
        if has(".git") {
            out.repos.push(Found {
                path: d.clone(),
                worktree: true,
            });
        }
        if git_dir && d.file_name().is_none_or(|n| n != ".git") {
            out.repos.push(Found {
                path: d.clone(),
                worktree: false,
            });
        }
        stack.extend(
            dirs.into_iter()
                .filter(|p| !(git_dir && p.file_name().is_some_and(|n| n == "objects"))),
        );
    }
    out.repos.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(out)
}

fn leads_out(link: &Path, folder: &Path) -> bool {
    let Ok(to) = fs::read_link(link) else {
        return true;
    };
    let full = link.parent().unwrap_or(folder).join(to);
    let real = fs::canonicalize(&full).unwrap_or_else(|_| {
        // A broken link: go by its text.
        full.components().fold(PathBuf::new(), |mut p, c| {
            if c == Component::ParentDir {
                p.pop();
            } else {
                p.push(c);
            }
            p
        })
    });
    !real.starts_with(folder)
}

fn clock(proc: &Path) -> Clock {
    let uptime = fs::read_to_string(proc.join("uptime")).unwrap_or_default();
    Clock {
        wall: foremain_sys::clock::unix_secs(),
        uptime: uptime
            .split('.')
            .next()
            .and_then(|s| s.parse().ok())
            .unwrap_or(0),
        boot: fs::read_to_string(proc.join("sys/kernel/random/boot_id"))
            .map_or_default(|s| s.trim().to_owned()),
    }
}

fn clock_synced() -> bool {
    let args = ["show", "-p", "NTPSynchronized", "--value"];
    matches!(run_program("timedatectl", args, None, PROBE),
        Outcome::Success(o) if o.stdout.trim() == "yes")
}

fn job(proc: &Path, pid: i64) -> Result<JobSeen, String> {
    fs::metadata(proc.join("self/stat")).map_err(|_| "no process table in /proc".to_owned())?;
    let dir = proc.join(pid.to_string());
    match (procs::start_ticks(pid), dir.exists()) {
        (Some(start), _) => Ok(JobSeen::Alive { start }),
        (None, false) => Ok(JobSeen::Gone),
        (None, true) if state(&dir) == Some('Z') => Ok(JobSeen::Gone),
        (None, true) => Err(format!("{} cannot be read", dir.display())),
    }
}

/// A process's state letter, from its `status` file.
fn state(dir: &Path) -> Option<char> {
    let s = fs::read_to_string(dir.join("status")).ok()?;
    field(&s, "State:")?.chars().next()
}

fn field<'a>(status: &'a str, name: &str) -> Option<&'a str> {
    status
        .lines()
        .find_map(|l| l.strip_prefix(name))
        .map(str::trim)
}

fn mounts_inside(proc: &Path, folder: &Path) -> Result<Vec<String>, String> {
    let p = proc.join("self/mountinfo");
    let text = fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    Ok(text
        .lines()
        .filter_map(|l| l.split(' ').nth(4))
        .map(|m| {
            m.replace("\\040", " ")
                .replace("\\011", "\t")
                .replace("\\012", "\n")
                .replace("\\134", "\\")
        })
        .filter(|m| Path::new(m).starts_with(folder))
        .collect())
}

/// Who holds a lease's lock. No lock file means nobody ever took it.
fn lock_holder(p: &Path) -> Result<Option<String>, String> {
    use rustix::fs::{FlockOperation, flock};
    let f = match fs::File::open(p) {
        Ok(f) => f,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    match flock(&f, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => Ok(None),
        Err(rustix::io::Errno::WOULDBLOCK) => Ok(Some("a process".to_owned())),
        Err(e) => Err(e.to_string()),
    }
}

/// The process table: what each process has open, and which could not be
/// read.
struct Running {
    procs: Vec<(String, BTreeSet<PathBuf>)>,
    unread: Vec<String>,
    passed_over: Vec<String>,
    others: usize,
}

impl Running {
    fn inside(&self, folder: &Path) -> Processes {
        Processes {
            using: self
                .procs
                .iter()
                .filter(|(_, open)| open.iter().any(|p| p.starts_with(folder)))
                .map(|(who, _)| who.clone())
                .collect(),
            unread: self.unread.clone(),
            passed_over: self.passed_over.clone(),
            others_unread: self.others,
        }
    }
}

fn running(proc: &Path, me: u32) -> Result<Running, String> {
    let none = |_| "no process table in /proc".to_owned();
    fs::metadata(proc.join("self/stat")).map_err(none)?;
    let here = fs::read_link(proc.join("self/ns/mnt")).ok();
    let mut r = Running {
        procs: Vec::new(),
        unread: Vec::new(),
        passed_over: Vec::new(),
        others: 0,
    };
    for e in fs::read_dir(proc).map_err(none)?.flatten() {
        let pid = e.file_name().to_string_lossy().into_owned();
        if !pid.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let dir = e.path();
        let status = match fs::read_to_string(dir.join("status")) {
            Ok(s) => s,
            Err(_) if !dir.exists() => continue,
            Err(_) => String::new(),
        };
        // A process that has ended holds nothing open.
        if field(&status, "State:").is_some_and(|s| s.starts_with(['Z', 'X'])) {
            continue;
        }
        let name = field(&status, "Name:").unwrap_or("?").to_owned();
        let who = format!("{name} ({pid})");
        let mut who = who;
        if let Some(open) = open_paths(&dir) {
            // A path of another mount namespace may name another file here,
            // or the folder by another name.
            let same = fs::read_link(dir.join("ns/mnt")).ok() == here;
            let known = same || same_files_here(&dir);
            r.procs.push((who.clone(), open));
            if known {
                continue;
            }
            who.push_str(" in another mount namespace");
        }
        if !dir.exists() || state(&dir) == Some('Z') {
            continue;
        }
        let uid = |s: &str| s.parse() == Ok(me);
        // Real and effective user; a process whose user is unknown is
        // counted as ours.
        let ours = field(&status, "Uid:").is_none_or(|u| u.split_whitespace().take(2).any(uid));
        let args = fs::read(dir.join("cmdline")).unwrap_or_default();
        let args = String::from_utf8_lossy(&args).replace('\0', " ");
        if !ours {
            r.others += 1;
        } else if core::uses_no_folder(&name, &args) {
            r.passed_over.push(who);
        } else {
            r.unread.push(who);
        }
    }
    Ok(r)
}

/// Whether every file and folder a process has open is the same one under
/// the same path here.
fn same_files_here(dir: &Path) -> bool {
    let mut links = vec![dir.join("cwd"), dir.join("root"), dir.join("exe")];
    if let Ok(fds) = fs::read_dir(dir.join("fd")) {
        links.extend(fds.flatten().map(|e| e.path()));
    }
    let open = links.iter().all(|l| {
        let Ok(path) = fs::read_link(l) else {
            return true;
        };
        // Pipes and sockets are no files, and a removed one is in no folder.
        if !path.starts_with("/") || path.to_string_lossy().ends_with(" (deleted)") {
            return true;
        }
        match (fs::metadata(l), fs::metadata(&path)) {
            (Ok(m), _) if !m.is_file() && !m.is_dir() => true,
            (Ok(m), Ok(h)) => (MetadataExt::dev(&m), m.ino()) == (MetadataExt::dev(&h), h.ino()),
            _ => false,
        }
    });
    // `maps`: address, rights, offset, device, inode, path.
    let maps = fs::read(dir.join("maps")).unwrap_or_default();
    let mapped = String::from_utf8_lossy(&maps).lines().all(|l| {
        let Some(path) = l.find('/').map(|i| &l[i..]) else {
            return true;
        };
        let inode = l.split_whitespace().nth(4).and_then(|i| i.parse().ok());
        path.ends_with(" (deleted)") || fs::metadata(path).is_ok_and(|h| Some(h.ino()) == inode)
    });
    open && mapped
}

/// Every path a process has open, mapped or as a directory of its own;
/// `None` when a part of it is not ours to read.
fn open_paths(dir: &Path) -> Option<BTreeSet<PathBuf>> {
    let gone = |e: &std::io::Error| {
        e.kind() == ErrorKind::NotFound
            || e.raw_os_error() == Some(rustix::io::Errno::SRCH.raw_os_error())
    };
    let mut out = BTreeSet::new();
    let mut links = vec![dir.join("cwd"), dir.join("root"), dir.join("exe")];
    match fs::read_dir(dir.join("fd")) {
        Ok(fds) => links.extend(fds.flatten().map(|e| e.path())),
        Err(e) if gone(&e) => {}
        Err(_) => return None,
    }
    for l in links {
        match fs::read_link(&l) {
            Ok(p) => {
                out.insert(p);
            }
            Err(e) if gone(&e) => {}
            Err(_) => return None,
        }
    }
    match fs::read(dir.join("maps")) {
        Ok(maps) => out.extend(
            String::from_utf8_lossy(&maps)
                .lines()
                .filter_map(|l| l.find('/').map(|i| PathBuf::from(&l[i..]))),
        ),
        Err(e) if gone(&e) => {}
        Err(_) => return None,
    }
    Some(out)
}

/// A container and the folders of this machine it mounts.
struct Container {
    name: String,
    mounts: Vec<PathBuf>,
}

/// Every running or stopped container of docker and podman. A program that
/// is not installed has none, unless its service answers here.
fn containers() -> Result<Vec<Container>, String> {
    let mut out = Vec::new();
    for (program, socket) in [("docker", "/var/run/docker.sock"), ("podman", "")] {
        let ids = match run_program(program, ["ps", "-aq", "--no-trunc"], None, PROBE) {
            Outcome::Success(o) => o.stdout,
            Outcome::NotFound if socket.is_empty() || !Path::new(socket).exists() => continue,
            other => return Err(describe(&format!("{program} ps"), &other)),
        };
        let ids: Vec<&str> = ids.split_whitespace().collect();
        if ids.is_empty() {
            continue;
        }
        let format = "{{.Name}}{{range .Mounts}}{{\"\\t\"}}{{.Source}}{{end}}";
        let args = ["inspect", "--type", "container", "--format", format];
        let args: Vec<&str> = args.into_iter().chain(ids).collect();
        match run_program(program, &args, None, PROBE) {
            Outcome::Success(o) => out.extend(o.stdout.lines().map(|l| {
                let mut parts = l.split('\t');
                Container {
                    name: parts
                        .next()
                        .unwrap_or_default()
                        .trim_start_matches('/')
                        .to_owned(),
                    mounts: parts
                        .filter(|p| p.starts_with('/'))
                        .map(|p| fs::canonicalize(p).unwrap_or_else(|_| PathBuf::from(p)))
                        .collect(),
                }
            })),
            other => return Err(describe(&format!("{program} inspect"), &other)),
        }
    }
    Ok(out)
}

fn mounting(all: &[Container], folder: &Path) -> Vec<String> {
    all.iter()
        .filter(|c| {
            c.mounts
                .iter()
                .any(|m| m.starts_with(folder) || folder.starts_with(m))
        })
        .map(|c| c.name.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_a_process_table_nothing_reads_as_gone() {
        let none = Path::new("/no-such-proc");
        assert!(job(none, 1).is_err());
        assert!(running(none, 0).is_err());
        assert!(mounts_inside(none, Path::new("/x")).is_err());
        assert_eq!(clock(none).boot, "");
    }

    #[test]
    fn a_process_in_another_mount_namespace_is_known_only_by_the_same_files() {
        use std::os::unix::fs::symlink;
        let t = tempfile::tempdir().unwrap();
        let proc = t.path().join("proc");
        let folder = t.path().join("folder");
        fs::create_dir_all(&folder).unwrap();
        let me = rustix::process::getuid().as_raw();
        let put = |pid: &str, ns: &str, cwd: &Path| {
            let d = proc.join(pid);
            fs::create_dir_all(d.join("ns")).unwrap();
            fs::create_dir_all(d.join("fd")).unwrap();
            symlink(ns, d.join("ns/mnt")).unwrap();
            symlink(cwd, d.join("cwd")).unwrap();
            let status = format!("Name:\tp{pid}\nState:\tS\nUid:\t{me}\t{me}\t{me}\t{me}\n");
            fs::write(d.join("status"), status).unwrap();
        };
        put("self", "mnt:[1]", &folder);
        fs::write(proc.join("self/stat"), "").unwrap();
        let elsewhere = Path::new("/no-such-folder/inside");
        put("10", "mnt:[1]", elsewhere);
        put("11", "mnt:[2]", elsewhere);
        put("12", "mnt:[2]", &folder);
        let r = running(&proc, me).unwrap().inside(&folder);
        assert_eq!(r.unread, ["p11 (11) in another mount namespace"]);
        assert_eq!(r.using, ["p12 (12)"]);
    }

    #[test]
    fn a_folder_on_another_device_counts_as_not_read() {
        let t = tempfile::tempdir().unwrap();
        fs::create_dir(t.path().join("sub")).unwrap();
        assert_eq!(
            search(t.path()).unwrap().other_device,
            [""; 0].map(PathBuf::from)
        );
        let device = fs::symlink_metadata(t.path()).unwrap().dev();
        let s = search_on(t.path(), device + 1).unwrap();
        assert_eq!(s.other_device, [t.path().join("sub")]);
        assert!(not_searched(&s.other_device[0]).files_only_here.is_err());
    }

    #[test]
    fn a_remotes_address_is_a_folder_only_when_it_is_one() {
        let at = |u| local_path(Path::new("/r"), u);
        assert_eq!(at("file:///a/b"), Some("/a/b".into()));
        assert_eq!(at("/a/b"), Some("/a/b".into()));
        assert_eq!(at("../b"), Some("/r/../b".into()));
        assert_eq!(at("/a:b/c"), Some("/a:b/c".into()));
        assert_eq!(at("https://example.com/a"), None);
        assert_eq!(at("git@example.com:a/b"), None);
    }

    #[test]
    fn a_container_above_or_below_the_folder_has_it() {
        let c = |name: &str, m: &str| Container {
            name: name.into(),
            mounts: vec![m.into()],
        };
        let all = [
            c("same", "/w/a"),
            c("above", "/w"),
            c("part", "/w/a/b"),
            c("beside", "/w/ab"),
        ];
        assert_eq!(mounting(&all, Path::new("/w/a")), ["same", "above", "part"]);
    }
}
