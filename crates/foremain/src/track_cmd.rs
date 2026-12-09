//! `foremain track`: one record per piece of work (design 8.1, 12).
//!
//! Writes touch only the record a command names: a pickup creates one file,
//! an update rewrites one, a release writes one and removes the one it read.
//! Nothing else under the tracker directory is rewritten or removed, so a
//! record keeps its bytes until a command changes it.
//!
//! Every write first reads every record under `tracks/` and
//! `recently_completed/`; if any cannot be read (it does not parse, has a
//! duplicate key, or its `name` differs from its file name) the write is
//! refused and the files are listed. Writes hold a lock in the common git
//! directory and replace files atomically.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use clap::{Arg, ArgAction, ArgMatches, Command};
use foremain_core::track::{
    self, ACTIVE_DIR, COMPLETED_DIR, Completed, DoneWhen, KeyError, ParseError,
    TRACKER_LAYOUT_VERSION, Track,
};
use foremain_core::track_rules::{self as rules, MergeVerdict};
use foremain_core::yaml::Node;
use foremain_git::Outcome;

use crate::repo::{Ctx, GIT_QUERY, Io, Repo, git_out, resolve};
use crate::say;

/// How long `git commit` (with its hooks) may take.
const GIT_COMMIT: Duration = Duration::from_mins(30);
/// How long `gh pr list` may take per remote.
/// How long a write waits for another track command's lock.
const LOCK_WAIT: Duration = Duration::from_secs(10);

const TOOL: &str = "foremain track";

/// Verbs that are built.
pub const BUILT: &[&str] = &[
    "pickup",
    "update",
    "release",
    "list",
    "commit",
    "lint",
    "whoami",
    "check-stale",
    "start",
    "status",
    "stop",
];

fn flag(name: &'static str, help: &'static str) -> Arg {
    Arg::new(name)
        .long(name)
        .action(ArgAction::SetTrue)
        .help(help)
}

fn opt(name: &'static str, value: &'static str, help: &'static str) -> Arg {
    Arg::new(name).long(name).value_name(value).help(help)
}

fn name_arg() -> Arg {
    Arg::new("name")
        .required(true)
        .value_name("NAME")
        .help("Track name (the record's file stem)")
}

fn json() -> Arg {
    flag("json", "Print the result as JSON")
}

/// The `track` command tree.
pub fn command() -> Command {
    Command::new("track")
        .about("Track records and worktree per track")
        .subcommand_required(true)
        .subcommand(
            Command::new("pickup")
                .about("Claim a track: write its record and stage only that file")
                .arg(name_arg())
                .arg(opt("scope", "PATHS", "Comma-separated paths or areas the track covers"))
                .arg(opt("eta", "WHEN", "Expected time to finish, free form"))
                .arg(opt("note", "TEXT", "What the track is for"))
                .arg(opt("cross-refs", "REFS", "Comma-separated related tracks, PRs or documents"))
                .arg(opt("cluster", "NAME", "Cluster name (kept for records that use it)").hide(true))
                .arg(flag("master", "Record the work as happening in the main worktree")),
        )
        .subcommand(
            Command::new("update")
                .about("Change status, notes, scope or ETA on a record; bumps its activity time")
                .arg(name_arg())
                .arg(opt("status", "STATUS", "active, review, blocked:<reason>, ..."))
                .arg(opt("scope", "PATHS", "Comma-separated paths (replaces the scope)"))
                .arg(opt("note", "TEXT", "Replaces the notes"))
                .arg(opt("eta", "WHEN", "Expected time to finish"))
                .arg(opt("cluster", "NAME", "Cluster name; empty clears it").hide(true))
                .arg(opt("done-when", "ITEM", "Add a done-when item, or name the one --evidence is for"))
                .arg(
                    opt("evidence", "EVIDENCE", "Evidence the --done-when item is met: ran: <command> -> <output>, test: <name>, read: <path>:<line>, or code: <path>:<line> `<code>` <what it does>")
                        .requires("done-when"),
                ),
        )
        .subcommand(
            Command::new("release")
                .about("Release a track once its branch is merged on some remote")
                .arg(name_arg())
                .arg(opt("final-commit", "SHA", "The commit that finished the work"))
                .arg(opt(
                    "allow-unmerged",
                    "REASON",
                    "Release although the branch is not merged; the reason is recorded",
                ))
                .arg(flag("keep-worktree", "Do not remove the track's worktree")),
        )
        .subcommand(
            Command::new("list")
                .about("List active tracks, oldest pickup first; from the main checkout, also tracks whose record is only in their unmerged worktree (marked; worktree_only in --json)")
                .arg(opt("owner", "OWNER", "Only tracks held by this owner"))
                .arg(opt("status", "PREFIX", "Only tracks whose status starts with this"))
                .arg(opt("cluster", "NAME", "Only tracks in this cluster").hide(true))
                .arg(json()),
        )
        .subcommand(
            Command::new("commit")
                .about("Commit exactly the named paths with the track trailer")
                .arg(name_arg())
                .arg(
                    Arg::new("message")
                        .short('m')
                        .long("message")
                        .alias("m")
                        .value_name("MSG")
                        .help("Commit message; `[track: <name>]` is appended"),
                )
                .arg(
                    Arg::new("paths")
                        .long("paths")
                        .value_name("PATHS")
                        .value_delimiter(',')
                        .action(ArgAction::Append)
                        .help("Paths to commit, comma-separated or repeated (required)"),
                ),
        )
        .subcommand(
            Command::new("lint")
                .about("Strict check of every record: parses, no duplicate keys, name equals file stem")
                .arg(json()),
        )
        .subcommand(Command::new("whoami").about("The owner handle this session records"))
        .subcommand(
            Command::new("check-stale")
                .about("Tracks idle past a threshold; exits 1 when there are any")
                .arg(
                    opt("threshold", "DURATION", "Idle time, as 24h, 90m or 1h30m")
                        .default_value("24h"),
                )
                .arg(json()),
        )
        .subcommand(crate::track_start::start_command())
        .subcommand(crate::track_start::status_command())
        .subcommand(crate::track_start::stop_command())
}

/// Run `foremain track <verb>`; returns the exit code.
pub fn run(m: &ArgMatches, ctx: &Ctx, io: &mut Io<'_>) -> u8 {
    let Some((verb, vm)) = m.subcommand() else {
        return 2;
    };
    match verb {
        "start" => return crate::track_start::start(vm, ctx, io),
        "status" => return crate::track_start::status(vm, ctx, io),
        "stop" => return crate::track_start::stop(vm, ctx, io),
        _ => {}
    }
    if verb == "whoami" {
        say!(io.out, "{}", owner(ctx));
        return 0;
    }
    if !BUILT.contains(&verb) {
        say!(
            io.err,
            "{TOOL} {verb}: {} (it launches harnesses through the adapters, which arrive in phase 2)",
            foremain_core::NOT_BUILT
        );
        return 2;
    }
    let repo = match Repo::discover(ctx) {
        Ok(r) => r,
        Err(e) => {
            say!(io.err, "{TOOL} {verb}: {e}");
            return 1;
        }
    };
    if repo.config.source == foremain_core::marker::Source::InferredV1 {
        say!(io.err, "{}", foremain_core::marker::INFERRED_V1_NOTICE);
    }
    let result = match verb {
        "pickup" => pickup(vm, ctx, &repo, io),
        "update" => update(vm, ctx, &repo, io),
        "release" => release(vm, ctx, &repo, io),
        "list" => Ok(list(vm, &repo, io)),
        "commit" => commit(vm, ctx, &repo, io),
        "lint" => lint(vm.get_flag("json"), &repo, io),
        "check-stale" => check_stale(vm, ctx, &repo, io),
        _ => Ok(0),
    };
    match result {
        Ok(code) => code,
        Err(msg) => {
            say!(io.err, "{TOOL} {verb}: {msg}");
            1
        }
    }
}

fn s(m: &ArgMatches, k: &str) -> String {
    m.get_one::<String>(k).cloned().unwrap_or_default()
}

fn o(m: &ArgMatches, k: &str) -> Option<String> {
    m.get_one::<String>(k).cloned()
}

/// This person's party (design 20.1), from the bus configuration
/// (`config.yaml` `party`, or its environment override); empty when none is
/// set or the configuration does not load.
pub fn party(ctx: &Ctx) -> String {
    let env = ctx.bus_env();
    foremain_bus::location::load_config(&env).map_or_else(|_| String::new(), |c| c.party)
}

/// The owner this session records.
pub fn owner(ctx: &Ctx) -> String {
    let email = git_out(&ctx.cwd, &["config", "--get", "user.email"]);
    rules::owner(&|k| ctx.var(k), email.as_deref(), Some(&ctx.host))
}

// ------------------------------------------------------------------ store

/// Why a record file could not be used.
#[derive(Debug)]
enum Unreadable {
    Io(std::io::Error),
    Parse(ParseError),
    Key(KeyError),
}

impl std::fmt::Display for Unreadable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Unreadable::Io(e) => write!(f, "could not be read: {e}"),
            Unreadable::Parse(e) => write!(f, "{e}"),
            Unreadable::Key(e) => write!(f, "{e}"),
        }
    }
}

struct Bad {
    path: PathBuf,
    why: Unreadable,
}

/// The records of one kind in one subdirectory, and the files that could
/// not be read.
struct Scan<T> {
    records: Vec<(PathBuf, T)>,
    bad: Vec<Bad>,
}

fn record_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.extension().is_some_and(|x| x == "yaml")
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| !n.starts_with('_') && !n.starts_with('.'))
        })
        .collect();
    files.sort();
    files
}

fn stem(p: &Path) -> String {
    p.file_stem()
        .map_or_else(String::new, |s| s.to_string_lossy().into_owned())
}

fn read_one<T>(
    path: &Path,
    parse: fn(&[u8]) -> Result<T, ParseError>,
    name: fn(&T) -> &str,
) -> Result<T, Unreadable> {
    let bytes = fs::read(path).map_err(Unreadable::Io)?;
    let rec = parse(&bytes).map_err(Unreadable::Parse)?;
    track::check_key(name(&rec), &stem(path)).map_err(Unreadable::Key)?;
    Ok(rec)
}

fn scan<T>(dir: &Path, parse: fn(&[u8]) -> Result<T, ParseError>, name: fn(&T) -> &str) -> Scan<T> {
    let mut out = Scan {
        records: Vec::new(),
        bad: Vec::new(),
    };
    for path in record_files(dir) {
        match read_one(&path, parse, name) {
            Ok(r) => out.records.push((path, r)),
            Err(why) => out.bad.push(Bad { path, why }),
        }
    }
    out
}

fn track_name(t: &Track) -> &str {
    &t.name
}

fn completed_name(c: &Completed) -> &str {
    &c.name
}

/// The tracker directory of a repo, its records, and its write lock.
/// Every readable record: the active ones and the released ones.
type Records = (Vec<(PathBuf, Track)>, Vec<(PathBuf, Completed)>);

struct Store<'a> {
    repo: &'a Repo,
    dir: PathBuf,
}

impl<'a> Store<'a> {
    fn new(repo: &'a Repo) -> Self {
        Self {
            repo,
            dir: repo.tracker_dir(),
        }
    }

    fn active_path(&self, name: &str) -> PathBuf {
        self.dir.join(ACTIVE_DIR).join(format!("{name}.yaml"))
    }

    fn completed_path(&self, name: &str) -> PathBuf {
        self.dir.join(COMPLETED_DIR).join(format!("{name}.yaml"))
    }

    fn active(&self) -> Scan<Track> {
        scan(&self.dir.join(ACTIVE_DIR), Track::parse, track_name)
    }

    fn completed(&self) -> Scan<Completed> {
        scan(
            &self.dir.join(COMPLETED_DIR),
            Completed::parse,
            completed_name,
        )
    }

    /// The single-file layout that preceded per-record files.
    fn legacy_file(&self) -> PathBuf {
        let mut p = self.dir.clone().into_os_string();
        p.push(".yaml");
        PathBuf::from(p)
    }

    /// Refuse a write unless every record reads; the error lists each file.
    fn check_writable(&self) -> Result<Records, String> {
        let legacy = self.legacy_file();
        if legacy.exists() {
            return Err(format!(
                "the single-file tracker {} is present beside {}\n  why: records in two layouts cannot both be kept current\n  fix: split it into per-record files with the `work migrate` of the tool that wrote it, then remove {}",
                self.repo.rel(&legacy),
                self.repo.rel(&self.dir),
                self.repo.rel(&legacy)
            ));
        }
        let a = self.active();
        let c = self.completed();
        let bad: Vec<&Bad> = a.bad.iter().chain(&c.bad).collect();
        if bad.is_empty() {
            return Ok((a.records, c.records));
        }
        let mut msg = format!("refused: {} record file(s) could not be read:\n", bad.len());
        for b in &bad {
            msg.push_str(&format!("  {}\n      {}\n", self.repo.rel(&b.path), b.why));
        }
        msg.push_str(
            "  why: foremAIn writes track records only when it has read every one, so a record it cannot read is never overwritten, renamed or removed\n",
        );
        msg.push_str("  fix: correct each file above, then re-run.");
        if bad
            .iter()
            .any(|b| matches!(&b.why, Unreadable::Parse(p) if p.is_duplicate_key()))
        {
            msg.push_str(
                " A DUPLICATE KEY usually means a second value (often a second `notes:`) was added below the first: merge the values into one key rather than deleting either.",
            );
        }
        if bad.iter().any(|b| matches!(b.why, Unreadable::Key(_))) {
            msg.push_str(" A record whose name: is missing or differs from its file name: set name: to the file name.");
        }
        msg.push_str(
            " `foremain track lint` lists every problem; `foremain track list` still runs.",
        );
        Err(msg)
    }

    /// Hold the tracker's write lock until the guard drops.
    fn lock(&self) -> Result<Option<fs::File>, String> {
        let dir = self
            .repo
            .common_dir
            .clone()
            .unwrap_or_else(|| self.repo.root.join(".git"));
        if !dir.is_dir() {
            return Ok(None);
        }
        let path = dir.join("foremain-tracks.lock");
        let file = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)
            .map_err(|e| format!("could not open the lock {}: {e}", path.display()))?;
        let start = Instant::now();
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Some(file)),
                Err(fs::TryLockError::WouldBlock) if start.elapsed() < LOCK_WAIT => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(fs::TryLockError::WouldBlock) => {
                    return Err(format!(
                        "another track command has held {} for {}s\n  why: two writers at once could each miss the other's record\n  fix: wait for it to finish, then re-run",
                        path.display(),
                        LOCK_WAIT.as_secs()
                    ));
                }
                Err(fs::TryLockError::Error(e)) => {
                    return Err(format!("could not lock {}: {e}", path.display()));
                }
            }
        }
    }

    /// Write the `_schema_version` layout sentinel when it is missing, and
    /// stage it: an untracked file there makes a later `git pull` that brings
    /// the same path stop.
    fn write_sentinel(&self, io: &mut Io<'_>) -> Result<(), String> {
        let p = self.dir.join("_schema_version");
        if p.exists() {
            return Ok(());
        }
        write_atomic(&p, format!("{TRACKER_LAYOUT_VERSION}\n").as_bytes())?;
        let rel = self.repo.rel(&p);
        if let other @ (Outcome::Failed(_)
        | Outcome::NotFound
        | Outcome::TimedOut(_)
        | Outcome::Error(_)) = foremain_git::git(
            ["add", "--", rel.as_str()],
            Some(&self.repo.root),
            GIT_QUERY,
        ) {
            say!(
                io.err,
                "warning: could not stage {rel} ({}); fix: git add -- {rel}",
                describe(&other)
            );
        }
        Ok(())
    }
}

/// Write `data` to `path` through a temporary file in the same directory
/// and a rename, so no reader ever sees half a record. Records are 0644
/// (committed) and flushed to disk.
fn write_atomic(path: &Path, data: &[u8]) -> Result<(), String> {
    foremain_sys::fsx::write_atomic(
        path,
        data,
        foremain_sys::fsx::Mode::Shared,
        foremain_sys::fsx::Durability::Durable,
    )
    .map_err(|e| format!("could not write {}: {e}", path.display()))
}

/// `git add -- <path>`, best effort: the record is written either way.
fn stage(repo: &Repo, path: &Path, verb: &str, name: &str, io: &mut Io<'_>) {
    let rel = repo.rel(path);
    match foremain_git::git(["add", "--", rel.as_str()], Some(&repo.root), GIT_QUERY) {
        Outcome::Success(_) => {
            say!(io.err, "staged (git add): {rel}");
            say!(
                io.err,
                "  next: git -C {} commit -m \"chore(track): {verb} {name}\"",
                repo.root.display()
            );
        }
        other => {
            say!(
                io.err,
                "warning: could not stage {rel} ({})",
                describe(&other)
            );
            say!(
                io.err,
                "  fix: git add -- {rel} && git commit -m \"chore(track): {verb} {name}\""
            );
        }
    }
}

/// Stage the removal of a released record, only when git tracks that path.
fn stage_removal(repo: &Repo, path: &Path, name: &str, io: &mut Io<'_>) {
    let rel = repo.rel(path);
    match foremain_git::git(
        ["ls-files", "-z", "--", rel.as_str()],
        Some(&repo.root),
        GIT_QUERY,
    ) {
        Outcome::Success(o) if o.stdout.is_empty() => {}
        Outcome::Success(_) => {
            if let other @ (Outcome::Failed(_)
            | Outcome::NotFound
            | Outcome::TimedOut(_)
            | Outcome::Error(_)) =
                foremain_git::git(["add", "--", rel.as_str()], Some(&repo.root), GIT_QUERY)
            {
                say!(
                    io.err,
                    "warning: could not stage the removal of {rel} ({}); fix: git add -- {rel} before committing the release of {name}",
                    describe(&other)
                );
            }
        }
        other => say!(
            io.err,
            "warning: could not check whether git tracks {rel} ({}); fix: git add -- {rel} if it is tracked",
            describe(&other)
        ),
    }
}

fn describe(o: &Outcome) -> String {
    match o {
        Outcome::Success(_) => "ok".into(),
        Outcome::Failed(out) => out.stderr.trim().to_owned(),
        Outcome::NotFound => "git not found".into(),
        Outcome::TimedOut(d) => format!("timed out after {}s", d.as_secs()),
        Outcome::Error(e) => e.to_string(),
    }
}

pub(crate) fn check_name(name: &str) -> Result<(), String> {
    match track::invalid_name(name) {
        None => Ok(()),
        Some(why) => Err(format!(
            "{name:?} cannot be a track name: {why}\n  fix: use a kebab-case name such as fix-login-timeout"
        )),
    }
}

fn no_active(name: &str) -> String {
    format!(
        "no active track named {name:?}\n  fix: `foremain track list` shows the active tracks; `foremain track pickup {name}` claims a new one"
    )
}

// ------------------------------------------------------------------ verbs

fn pickup(m: &ArgMatches, ctx: &Ctx, repo: &Repo, io: &mut Io<'_>) -> Result<u8, String> {
    let name = s(m, "name");
    check_name(&name)?;
    let store = Store::new(repo);
    let _lock = store.lock()?;
    let (active, _) = store.check_writable()?;
    if let Some((_, t)) = active.iter().find(|(_, t)| t.name == name) {
        return Err(format!(
            "track {name:?} is already active (owner {}, picked up {})\n  fix: `foremain track update {name}` to change it, or pick up a different name",
            t.owner, t.picked_up_at
        ));
    }
    if store.completed_path(&name).exists() {
        say!(
            io.err,
            "warning: an earlier release of {name:?} is recorded at {}; releasing this track will need that file renamed first (both name: and file)",
            repo.rel(&store.completed_path(&name))
        );
    }
    // A claim posted on the bus by another person holds the name on every
    // teammate's machine before their record is pushed.
    let claims = crate::claims::ClaimBus::from_vars(&ctx.vars, &ctx.cwd)?;
    if let Some(b) = &claims {
        let (me, my_party) = b.me();
        if let Some(h) = b.held().get(&format!("track:{name}"))
            && let Some(other) = h
                .holders
                .iter()
                .find(|x| x.owner != me || x.party != my_party)
        {
            return Err(format!(
                "track {name:?} is claimed by {}@{} on the bus (since {})\n  why: two people on one track write over each other's work\n  fix: pick another name, or ask {} to release it (foremain asks raise --route person:{} ...)",
                other.owner, other.party, other.ts, other.owner, other.owner
            ));
        }
    }
    let place = work_place(ctx, repo, &name, m.get_flag("master"));
    let flags = rules::Pickup {
        scope: s(m, "scope"),
        eta: s(m, "eta"),
        note: s(m, "note"),
        cross_refs: s(m, "cross-refs"),
        cluster: s(m, "cluster"),
    };
    let mut t = rules::picked_up(&name, &owner(ctx), ctx.now, &flags, &place, &ctx.host);
    t.party = party(ctx);
    store.write_sentinel(io)?;
    let path = store.active_path(&name);
    write_atomic(&path, t.to_yaml().as_bytes())?;
    say!(
        io.err,
        "picked up {name:?} (owner {}) in {}",
        t.owner,
        repo.rel(&path)
    );
    if !t.mode.is_empty() {
        say!(
            io.err,
            "  mode={} worktree={} branch={} host={}",
            t.mode,
            t.worktree_path,
            t.branch,
            t.host
        );
    }
    stage(repo, &path, "pickup", &name, io);
    if let Some(b) = &claims {
        let paths = if t.paths.is_empty() {
            t.scope.clone()
        } else {
            t.paths.clone()
        };
        for o in b.overlaps(&paths) {
            say!(io.err, "warning: {}", o.warning());
        }
        let mut c = foremain_core::claim::Claim::new(
            &format!("track:{name}"),
            foremain_core::claim::Action::Take,
        );
        c.paths = paths;
        if !t.eta.is_empty() {
            c.eta = Some(t.eta.clone());
        }
        match b.post(&c) {
            Ok((ns, note)) => {
                say!(io.err, "  claim posted on {ns}");
                if let Some(n) = note {
                    say!(io.err, "  {n}");
                }
            }
            Err(e) => say!(io.err, "  claim not posted: {e}"),
        }
    }
    Ok(0)
}

/// Where the work happens, from git; empty when git cannot tell.
fn work_place(ctx: &Ctx, repo: &Repo, name: &str, master: bool) -> rules::WorkPlace {
    if master {
        return rules::WorkPlace {
            mode: "master".into(),
            worktree_path: rules::MASTER_SENTINEL.into(),
            branch: repo.config.trunk.clone(),
        };
    }
    let empty = rules::WorkPlace {
        mode: String::new(),
        worktree_path: String::new(),
        branch: String::new(),
    };
    let (Some(git_dir), Some(common)) = (
        git_out(&ctx.cwd, &["rev-parse", "--git-dir"]),
        git_out(&ctx.cwd, &["rev-parse", "--git-common-dir"]),
    ) else {
        return empty;
    };
    let git_dir = resolve(&ctx.cwd, &git_dir);
    let common = resolve(&ctx.cwd, &common);
    let branch =
        git_out(&ctx.cwd, &["symbolic-ref", "--quiet", "--short", "HEAD"]).unwrap_or_default();
    let is_main = git_dir == common;
    let canonical = if is_main {
        canonical_worktree(repo, name)
    } else {
        None
    };
    let rel_top = if is_main {
        String::new()
    } else {
        let main = if common.file_name().is_some_and(|n| n == ".git") {
            common
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or(common.clone())
        } else {
            common.clone()
        };
        git_out(&ctx.cwd, &["rev-parse", "--show-toplevel"]).map_or_else(String::new, |t| {
            let top = resolve(&ctx.cwd, &t);
            top.strip_prefix(&main)
                .map_or_else(|_| top.display().to_string(), |r| r.display().to_string())
        })
    };
    rules::work_place(is_main, &rel_top, &branch, canonical.as_deref(), name)
}

/// `<worktrees_dir>/<name>` relative to the root, when a worktree exists
/// there on branch `track/<name>`.
fn canonical_worktree(repo: &Repo, name: &str) -> Option<String> {
    let rel = format!("{}/{name}", repo.config.worktrees_dir);
    let abs = repo.root.join(&rel);
    if !abs.exists() {
        return None;
    }
    let branch = git_out(&abs, &["symbolic-ref", "--quiet", "--short", "HEAD"])?;
    (branch == format!("track/{name}")).then_some(rel)
}

fn update(m: &ArgMatches, ctx: &Ctx, repo: &Repo, io: &mut Io<'_>) -> Result<u8, String> {
    let name = s(m, "name");
    check_name(&name)?;
    let store = Store::new(repo);
    let _lock = store.lock()?;
    let (active, _) = store.check_writable()?;
    let Some((path, t)) = active.into_iter().find(|(_, t)| t.name == name) else {
        return Err(no_active(&name));
    };
    let u = rules::Update {
        status: o(m, "status"),
        scope: o(m, "scope"),
        note: o(m, "note"),
        eta: o(m, "eta"),
        cluster: o(m, "cluster"),
    };
    let mut t = rules::updated(t, ctx.now, &u);
    if let Some(item) = o(m, "done-when") {
        let evidence = s(m, "evidence");
        if !evidence.is_empty()
            && let Err(why) = rules::evidence(&evidence)
        {
            return Err(format!(
                "refused: {evidence:?} is not evidence: {why}\n  why: release checks each done-when item's evidence, so it must be in a form that can be checked\n  fix: foremain track update {name} --done-when {item:?} --evidence \"ran: <command> -> <output>\" (or test: <name>, read: <path>:<line>, code: <path>:<line> `<code>` <what it does>)"
            ));
        }
        match t.done_when.iter_mut().find(|d| d.item == item) {
            Some(d) if !evidence.is_empty() => d.evidence = evidence,
            Some(_) => {}
            None => t.done_when.push(DoneWhen { item, evidence }),
        }
    }
    store.write_sentinel(io)?;
    write_atomic(&path, t.to_yaml().as_bytes())?;
    say!(io.err, "updated {name:?} (status {})", t.status);
    Ok(0)
}

/// A file's text at `HEAD`, exactly as committed.
fn file_at_head(repo: &Repo, path: &str) -> Option<String> {
    match foremain_git::git(
        ["show", &format!("HEAD:{path}")],
        Some(&repo.root),
        Duration::from_secs(30),
    ) {
        Outcome::Success(o) => Some(o.stdout),
        _ => None,
    }
}

/// Each done-when item whose evidence is missing or does not hold at
/// `HEAD`, with why.
fn done_when_problems(repo: &Repo, items: &[DoneWhen]) -> Vec<(String, String)> {
    use rules::Evidence;
    items
        .iter()
        .filter_map(|d| {
            let why = match rules::evidence(&d.evidence) {
                Err(why) => Some(why),
                Ok(Evidence::Ran | Evidence::Test) => None,
                Ok(Evidence::Read { path, line }) => match file_at_head(repo, &path) {
                    None => Some(format!("{path} does not exist at HEAD")),
                    Some(t) if t.lines().count() < line => Some(format!(
                        "{path} has {} lines at HEAD; the evidence cites line {line}",
                        t.lines().count()
                    )),
                    Some(_) => None,
                },
                Ok(Evidence::Code(c)) => {
                    foremain_core::code_claims::check(&c, file_at_head(repo, &c.path).as_deref())
                }
            };
            why.map(|w| (d.item.clone(), w))
        })
        .collect()
}

/// The outcome of the merge check.
enum MergeCheck {
    /// The check could not run; the release proceeds, as with `work`.
    Skipped(String),
    /// Unmerged commits (one line each, `<short sha> <subject>`) against the
    /// remote that left the fewest, and that remote.
    Ran {
        unmerged: Vec<String>,
        remote: String,
    },
}

/// Every remote that has the trunk branch, `origin` first. With none,
/// `origin` alone, so the check reports why it could not run.
fn remotes_with_trunk(repo: &Repo) -> Vec<String> {
    let trunk = &repo.config.trunk;
    let remotes = git_out(&repo.root, &["remote"]).unwrap_or_default();
    let with: Vec<String> = remotes
        .split_whitespace()
        .filter(|r| {
            git_out(
                &repo.root,
                &["rev-parse", "--verify", "--quiet", &format!("{r}/{trunk}")],
            )
            .is_some()
        })
        .map(str::to_owned)
        .collect();
    if with.is_empty() {
        vec!["origin".to_owned()]
    } else {
        rules::origin_first(with)
    }
}

fn merge_check(repo: &Repo, branch: &str) -> MergeCheck {
    if git_out(&repo.root, &["rev-parse", "--verify", "--quiet", branch]).is_none() {
        return MergeCheck::Skipped(format!("branch {branch} not found locally"));
    }
    let trunk = &repo.config.trunk;
    let mut best: Option<(Vec<String>, String)> = None;
    let mut first_err = None;
    for remote in remotes_with_trunk(repo) {
        let upstream = format!("{remote}/{trunk}");
        let out = match foremain_git::git(
            ["cherry", upstream.as_str(), branch],
            Some(&repo.root),
            GIT_QUERY,
        ) {
            Outcome::Success(o) => o.stdout,
            other => {
                first_err.get_or_insert_with(|| {
                    format!("git cherry {upstream} {branch}: {}", describe(&other))
                });
                continue;
            }
        };
        let unmerged: Vec<String> = rules::parse_cherry(&out)
            .into_iter()
            .map(|sha| git_out(&repo.root, &["log", "-1", "--format=%h %s", &sha]).unwrap_or(sha))
            .collect();
        if best.as_ref().is_none_or(|(b, _)| unmerged.len() < b.len()) {
            best = Some((unmerged, remote));
        }
        if best.as_ref().is_some_and(|(b, _)| b.is_empty()) {
            break;
        }
    }
    match best {
        Some((unmerged, remote)) => MergeCheck::Ran { unmerged, remote },
        None => MergeCheck::Skipped(first_err.unwrap_or_else(|| "no remote to check".into())),
    }
}

/// True when some hosted remote's forge has a merged PR from `branch`.
/// Asked only when the patch-id check finds unmerged commits (a squash
/// merge defeats it). Local remotes are never asked; a forge that cannot be
/// asked counts as no PR. The forge is the repo's (design 21.3): GitHub
/// through `gh`, Forgejo or Gitea through their API.
fn merged_via_pr(repo: &Repo, vars: &foremain_sys::ctx::Vars, branch: &str) -> bool {
    let dir = repo.main_root.as_deref().unwrap_or(&repo.root);
    for remote in remotes_with_trunk(repo) {
        let Some(url) = git_out(&repo.root, &["remote", "get-url", &remote]) else {
            continue;
        };
        if rules::remote_slug(&url).is_none() {
            continue;
        }
        let Ok(d) = crate::forge_cmd::detect_for(dir, &remote, &repo.config, vars) else {
            continue;
        };
        if let Ok(Some(_)) = d.forge.merged_proof(branch, None) {
            return true;
        }
    }
    false
}

fn release(m: &ArgMatches, ctx: &Ctx, repo: &Repo, io: &mut Io<'_>) -> Result<u8, String> {
    let name = s(m, "name");
    check_name(&name)?;
    let allow = s(m, "allow-unmerged");
    let store = Store::new(repo);
    let _lock = store.lock()?;
    let (active, _) = store.check_writable()?;
    let Some((path, t)) = active.into_iter().find(|(_, t)| t.name == name) else {
        return Err(no_active(&name));
    };
    let done_path = store.completed_path(&name);
    if done_path.exists() {
        return Err(format!(
            "an earlier release of {name:?} is recorded at {}\n  why: releasing again would replace that record and its summary\n  fix: rename that file and its name: (for example to {name}-1), commit it, then re-run",
            repo.rel(&done_path)
        ));
    }
    let branch = if t.branch.is_empty() {
        format!("track/{name}")
    } else {
        t.branch.clone()
    };
    if allow.is_empty() {
        let problems = done_when_problems(repo, &t.done_when);
        if !problems.is_empty() {
            return Err(rules::evidence_refusal(&name, &problems));
        }
    } else if !t.done_when.is_empty() {
        say!(
            io.err,
            "  done-when: not checked; released with --allow-unmerged: {allow}"
        );
    }
    let verdict = release_verdict(repo, &ctx.vars, &name, &branch, &allow, io)?;
    let c = rules::released(
        &t,
        ctx.now,
        &s(m, "final-commit"),
        &allow,
        verdict.map(|(v, n)| (v, n, branch.as_str())),
    );
    store.write_sentinel(io)?;
    write_atomic(&done_path, c.to_yaml().as_bytes())?;
    fs::remove_file(&path).map_err(|e| {
        format!(
            "wrote {} but could not remove {}: {e}\n  fix: remove it by hand so the track is not listed as active",
            repo.rel(&done_path),
            repo.rel(&path)
        )
    })?;
    say!(io.err, "released {name:?}: {}", repo.rel(&done_path));
    match crate::claims::ClaimBus::from_vars(&ctx.vars, &ctx.cwd) {
        Ok(Some(bus)) => {
            let claim = foremain_core::claim::Claim::new(
                &format!("track:{name}"),
                foremain_core::claim::Action::Release,
            );
            match bus.post(&claim) {
                Ok((ns, _)) => say!(io.err, "  release posted on {ns}"),
                Err(e) => say!(io.err, "  release not posted: {e}"),
            }
        }
        Ok(None) => {}
        Err(e) => say!(io.err, "  release not posted: {e}"),
    }
    say!(
        io.err,
        "  next: fill in summary: (goal, work and result, one plain paragraph for a cold reader)"
    );
    stage(repo, &done_path, "release", &name, io);
    stage_removal(repo, &path, &name, io);
    if !m.get_flag("keep-worktree") {
        if t.mode == "worktree" && !t.worktree_path.is_empty() {
            cleanup_worktree(ctx, repo, &t.worktree_path, io);
        } else if let Some(rel) = canonical_worktree(repo, &name) {
            say!(
                io.err,
                "  worktree: {rel} (branch track/{name}) is still there; the record says mode {:?}, so it was left alone",
                t.mode
            );
            say!(
                io.err,
                "  fix: git -C {rel} status, then git worktree remove {rel} and git branch -d track/{name}"
            );
        }
    }
    Ok(0)
}

/// The merge check's verdict for a release: `None` when the check could not
/// run and a reason or a merged PR stands in; `Err` when the release is refused.
fn release_verdict(
    repo: &Repo,
    vars: &foremain_sys::ctx::Vars,
    name: &str,
    branch: &str,
    allow: &str,
    io: &mut Io<'_>,
) -> Result<Option<(MergeVerdict, usize)>, String> {
    let trunk = &repo.config.trunk;
    let verdict = match merge_check(repo, branch) {
        MergeCheck::Skipped(why) if !allow.is_empty() => {
            say!(
                io.err,
                "  merge check: skipped ({why}); released with --allow-unmerged: {allow}"
            );
            None
        }
        MergeCheck::Skipped(why) => {
            // Nothing proves the work merged; a forge's merged PR still can.
            if !merged_via_pr(repo, vars, branch) {
                return Err(format!(
                    "refused: the merge check could not run ({why}) and no merged PR was found for {branch:?}\n  why: releasing marks the work done, and nothing shows it reached {trunk}\n  fix: fetch or check out {branch:?} so the check can run, then re-run `foremain track release {name}`;\n       if the work was abandoned or landed another way: `foremain track release {name} --allow-unmerged \"<reason>\"`"
                ));
            }
            say!(
                io.err,
                "  merge check: skipped ({why}); PASS, branch {branch} has a merged PR"
            );
            None
        }
        MergeCheck::Ran { unmerged, remote } => {
            let pr = !unmerged.is_empty() && merged_via_pr(repo, vars, branch);
            let v = rules::merge_verdict(unmerged.len(), pr, allow);
            match v {
                MergeVerdict::Pass if unmerged.is_empty() => say!(
                    io.err,
                    "  merge check: PASS, branch {branch} is reachable from {remote}/{trunk}"
                ),
                MergeVerdict::Pass => say!(
                    io.err,
                    "  merge check: PASS, branch {branch} has a merged PR; {} commit(s) not matched by patch id (squash merge)",
                    unmerged.len()
                ),
                MergeVerdict::Refuse => {
                    return Err(format!(
                        "refused: branch {branch:?} has {} commit(s) on no remote's {trunk} and no merged PR was found:\n{}\n  why: releasing marks the work done; unmerged work would be recorded as finished\n  fix: push the branch and merge it, then re-run `foremain track release {name}`;\n       if the work was abandoned on purpose: `foremain track release {name} --allow-unmerged \"<reason>\"`",
                        unmerged.len(),
                        unmerged
                            .iter()
                            .map(|l| format!("    {l}"))
                            .collect::<Vec<_>>()
                            .join("\n")
                    ));
                }
                MergeVerdict::AllowUnmerged => say!(
                    io.err,
                    "  merge check: ALLOW-UNMERGED, {} commit(s) on {branch} are on no remote's {trunk}; reason: {allow}",
                    unmerged.len()
                ),
            }
            Some((v, unmerged.len()))
        }
    };
    Ok(verdict)
}

/// Remove a released track's worktree with `git worktree remove` (never
/// forced); refuse while the current directory is inside it.
fn cleanup_worktree(ctx: &Ctx, repo: &Repo, rel: &str, io: &mut Io<'_>) {
    let Some(main) = repo.main_root.clone() else {
        say!(
            io.err,
            "  worktree: left in place (could not find the main worktree)"
        );
        return;
    };
    let abs = fs::canonicalize(main.join(rel)).unwrap_or_else(|_| main.join(rel));
    let cwd = fs::canonicalize(&ctx.cwd).unwrap_or_else(|_| ctx.cwd.clone());
    if cwd.starts_with(&abs) {
        say!(
            io.err,
            "  worktree: left in place, the current directory is inside {rel}"
        );
        say!(
            io.err,
            "  fix: cd out of it, then git worktree remove {rel}"
        );
        return;
    }
    match foremain_git::git(["worktree", "remove", rel], Some(&main), GIT_QUERY) {
        Outcome::Success(_) => say!(io.err, "  worktree: removed {rel}"),
        other => {
            say!(io.err, "  worktree: left in place: {}", describe(&other));
            say!(
                io.err,
                "  fix: git -C {rel} status to see what it holds; keep it, or remove it with git worktree remove --force {rel} (discards its uncommitted changes)"
            );
        }
    }
}

fn record_json(n: &Node) -> serde_json::Value {
    use serde_json::Value;
    match n {
        Node::Str(s) => Value::String(s.clone()),
        Node::Plain(s) => match s.as_str() {
            "null" => Value::Null,
            "true" => Value::Bool(true),
            "false" => Value::Bool(false),
            _ => s
                .parse::<i64>()
                .map(Value::from)
                .or_else(|_| s.parse::<f64>().map(Value::from))
                .unwrap_or_else(|_| Value::String(s.clone())),
        },
        Node::Seq(items) => Value::Array(items.iter().map(record_json).collect()),
        Node::Map(items) => Value::Object(
            items
                .iter()
                .map(|(k, v)| {
                    let key = match k {
                        Node::Str(s) | Node::Plain(s) => s.clone(),
                        other => record_json(other).to_string(),
                    };
                    (key, record_json(v))
                })
                .collect(),
        ),
    }
}

fn warn_unreadable(bad: &[Bad], repo: &Repo, io: &mut Io<'_>) {
    for b in bad {
        say!(
            io.err,
            "  warning: skipping {}: {}",
            repo.rel(&b.path),
            b.why
        );
    }
}

/// How `track list` marks a track whose record is only in its worktree.
const WORKTREE_ONLY: &str = "worktree only; record not on main yet";

fn list(m: &ArgMatches, repo: &Repo, io: &mut Io<'_>) -> u8 {
    let store = Store::new(repo);
    let a = store.active();
    warn_unreadable(&a.bad, repo, io);
    let mut tracks: Vec<Track> = a.records.into_iter().map(|(_, t)| t).collect();
    let (only, bad) = worktree_only(repo, &store, &tracks);
    warn_unreadable(&bad, repo, io);
    let marked: Vec<String> = only.iter().map(|t| t.name.clone()).collect();
    tracks.extend(only);
    let f = rules::ListFilter {
        owner: o(m, "owner"),
        status: o(m, "status"),
        cluster: o(m, "cluster"),
    };
    let shown = rules::listed(&tracks, &f);
    if m.get_flag("json") {
        let v: Vec<serde_json::Value> = shown
            .iter()
            .map(|t| {
                let mut v = record_json(&t.to_node());
                if marked.contains(&t.name)
                    && let Some(o) = v.as_object_mut()
                {
                    o.insert("worktree_only".into(), serde_json::Value::Bool(true));
                }
                v
            })
            .collect();
        say!(io.out, "{}", serde_json::Value::Array(v));
    } else if tracks.is_empty() {
        say!(io.out, "(no active tracks)");
    } else {
        let labelled: Vec<Track> = shown
            .iter()
            .map(|t| {
                let mut t = (*t).clone();
                if marked.contains(&t.name) {
                    t.name = format!("{} ({WORKTREE_ONLY})", t.name);
                }
                t
            })
            .collect();
        let rows: Vec<&Track> = labelled.iter().collect();
        let _ = write!(io.out, "{}", rules::list_table(&rows));
    }
    0
}

/// From the main checkout: the records of track worktrees (branch
/// `track/<name>`) that main does not hold yet, because the track was
/// picked up inside its worktree and the branch is not merged. Elsewhere,
/// none: a linked worktree already lists what it holds.
fn worktree_only(repo: &Repo, store: &Store<'_>, on_main: &[Track]) -> (Vec<Track>, Vec<Bad>) {
    let canon = |p: &Path| fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let mut found = Vec::new();
    let mut bad = Vec::new();
    let Some(main) = repo.main_root.as_deref() else {
        return (found, bad);
    };
    if canon(main) != canon(&repo.root) {
        return (found, bad);
    }
    let released: Vec<String> = store
        .completed()
        .records
        .into_iter()
        .map(|(_, c)| c.name)
        .collect();
    for w in crate::track_start::worktrees(main) {
        let Some(name) = w.branch.as_deref().and_then(|b| b.strip_prefix("track/")) else {
            continue;
        };
        if canon(&w.path) == canon(main)
            || on_main.iter().any(|t| t.name == name)
            || released.iter().any(|r| r == name)
        {
            continue;
        }
        let path = w
            .path
            .join(&repo.config.tracker_dir)
            .join(ACTIVE_DIR)
            .join(format!("{name}.yaml"));
        if !path.is_file() {
            continue;
        }
        match read_one(&path, Track::parse, track_name) {
            Ok(t) => found.push(t),
            Err(why) => bad.push(Bad { path, why }),
        }
    }
    (found, bad)
}

fn check_stale(m: &ArgMatches, ctx: &Ctx, repo: &Repo, io: &mut Io<'_>) -> Result<u8, String> {
    let raw = s(m, "threshold");
    let threshold = rules::parse_duration(&raw).ok_or_else(|| {
        format!("--threshold {raw:?} is not a duration\n  fix: write it like 24h, 90m or 1h30m")
    })?;
    let a = Store::new(repo).active();
    warn_unreadable(&a.bad, repo, io);
    let tracks: Vec<Track> = a.records.into_iter().map(|(_, t)| t).collect();
    let stale = rules::stale(&tracks, ctx.now, threshold);
    if m.get_flag("json") {
        let v: Vec<serde_json::Value> = stale
            .iter()
            .map(|st| {
                serde_json::json!({
                    "name": st.name,
                    "owner": st.owner,
                    "last_activity_at": st.last_activity_at.to_string(),
                    "hours": st.hours,
                })
            })
            .collect();
        say!(io.out, "{}", serde_json::Value::Array(v));
    } else {
        for st in &stale {
            say!(
                io.out,
                "STALE: {}\towner={}\tlast_activity={} ({:.1}h ago)",
                st.name,
                st.owner,
                st.last_activity_at.rfc3339_seconds(),
                st.hours
            );
        }
    }
    Ok(u8::from(!stale.is_empty()))
}

fn commit(m: &ArgMatches, ctx: &Ctx, repo: &Repo, io: &mut Io<'_>) -> Result<u8, String> {
    let name = s(m, "name");
    check_name(&name)?;
    let msg = s(m, "message");
    if msg.is_empty() {
        return Err("a message is required\n  fix: foremain track commit <name> -m \"<message>\" --paths <paths>".into());
    }
    let paths: Vec<String> = m
        .get_many::<String>("paths")
        .map_or_else(Vec::new, |v| v.filter(|p| !p.is_empty()).cloned().collect());
    if paths.is_empty() {
        let staged = git_out(&ctx.cwd, &["diff", "--cached", "--name-only"]).unwrap_or_default();
        let untracked =
            git_out(&ctx.cwd, &["ls-files", "--others", "--exclude-standard"]).unwrap_or_default();
        let ind = |t: &str| {
            if t.is_empty() {
                "  (none)".to_owned()
            } else {
                t.lines()
                    .map(|l| format!("  {l}"))
                    .collect::<Vec<_>>()
                    .join("\n")
            }
        };
        return Err(format!(
            "--paths is required\n  why: sessions share one git index; committing without paths would take whatever another session staged\nstaged now:\n{}\nuntracked now:\n{}\n  fix: foremain track commit {name} -m \"<message>\" --paths <your,paths>",
            ind(&staged),
            ind(&untracked)
        ));
    }
    let store = Store::new(repo);
    let active_path = store.active_path(&name);
    if !active_path.exists() {
        say!(
            io.err,
            "warning: {name:?} is not an active track; committing anyway"
        );
    }
    // The activity bump goes into the same commit as the named paths, so the
    // tree is clean afterwards (a loop run refuses a dirty tree). The record
    // joins the commit only when git already knows it; an unstaged new record
    // stays out, as before. A failed commit puts the record back.
    let bumped = if active_path.exists() {
        match bump_activity(&store, &name, ctx, io) {
            Ok(b) => b,
            Err(e) => {
                say!(
                    io.err,
                    "warning: {name:?}'s activity time was not updated: {e}"
                );
                None
            }
        }
    } else {
        None
    };
    let mut commit_paths = paths;
    // The record's index entry before the add, to put back if the commit fails.
    let mut entry = None;
    if let Some((path, _)) = &bumped {
        entry = index_entry(repo, path);
        if entry.is_some() {
            commit_paths.push(path.display().to_string());
            // The bump writes the layout marker when it is missing.
            let marker = store.dir.join("_schema_version");
            if index_entry(repo, &marker).is_some() {
                commit_paths.push(marker.display().to_string());
            }
        }
    }
    // A new file is not known to git, and `git commit -- <path>` refuses it:
    // add exactly the paths to commit first (this touches no other path in the index).
    let mut add = vec!["add".to_owned(), "--".to_owned()];
    add.extend(commit_paths.iter().cloned());
    let outcome = match foremain_git::git(&add, Some(&ctx.cwd), GIT_QUERY) {
        Outcome::Success(_) => {
            let full = rules::commit_message(&msg, &name);
            let mut args = vec!["commit".to_owned(), "-m".to_owned(), full, "--".to_owned()];
            args.extend(commit_paths);
            match foremain_git::run_attached("git", &args, Some(&ctx.cwd), GIT_COMMIT) {
                Outcome::Success(_) => Ok(0),
                Outcome::Failed(o) => Ok(o
                    .code
                    .and_then(|c| u8::try_from(c).ok())
                    .unwrap_or(1)
                    .max(1)),
                other => Err(format!("git commit: {}", describe(&other))),
            }
        }
        other => Err(format!("git add -- <paths>: {}", describe(&other))),
    };
    if !matches!(outcome, Ok(0))
        && let Some((path, before)) = bumped
    {
        restore_record(repo, &store, &path, &before, entry.as_deref(), io);
    }
    outcome
}

/// Set the active record's `last_activity_at` to now. Returns its path and
/// its bytes before the change, or `None` when there is no such record.
fn bump_activity(
    store: &Store<'_>,
    name: &str,
    ctx: &Ctx,
    io: &mut Io<'_>,
) -> Result<Option<(PathBuf, Vec<u8>)>, String> {
    let _lock = store.lock()?;
    let (active, _) = store.check_writable()?;
    let Some((path, mut t)) = active.into_iter().find(|(_, t)| t.name == name) else {
        return Ok(None);
    };
    let before = fs::read(&path).map_err(|e| format!("could not read {}: {e}", path.display()))?;
    t.last_activity_at = ctx.now;
    store.write_sentinel(io)?;
    write_atomic(&path, t.to_yaml().as_bytes())?;
    Ok(Some((path, before)))
}

/// Put a record back as it was before a commit that did not happen: its
/// bytes, and its index entry (`<mode> <object>`) when it had one.
fn restore_record(
    repo: &Repo,
    store: &Store<'_>,
    path: &Path,
    before: &[u8],
    entry: Option<&str>,
    io: &mut Io<'_>,
) {
    let rel = repo.rel(path);
    let restored = store.lock().and_then(|_lock| {
        write_atomic(path, before)?;
        let Some(entry) = entry else { return Ok(()) };
        let info = format!("{},{rel}", entry.replacen(' ', ",", 1));
        match foremain_git::git(
            ["update-index", "--cacheinfo", info.as_str()],
            Some(&repo.root),
            GIT_QUERY,
        ) {
            Outcome::Success(_) => Ok(()),
            other => Err(format!("git update-index: {}", describe(&other))),
        }
    });
    if let Err(e) = restored {
        say!(
            io.err,
            "warning: the commit did not happen and {} keeps the new activity time: {e}",
            repo.rel(path)
        );
    }
}

/// The index entry for `path` as `<mode> <object>`, when git's index has
/// one (tracked, or staged new).
fn index_entry(repo: &Repo, path: &Path) -> Option<String> {
    let rel = repo.rel(path);
    match foremain_git::git(
        ["ls-files", "-s", "--", rel.as_str()],
        Some(&repo.root),
        GIT_QUERY,
    ) {
        Outcome::Success(o) => {
            let mut f = o.stdout.split_whitespace();
            Some(format!("{} {}", f.next()?, f.next()?))
        }
        _ => None,
    }
}

/// One problem `track lint` found.
#[derive(Debug, serde::Serialize)]
struct LintFinding {
    path: String,
    problem: String,
    fix: String,
}

/// Check every record under the tracker directory. Returns the findings and
/// the number of records checked.
fn lint_findings(repo: &Repo) -> (Vec<LintFinding>, usize) {
    let store = Store::new(repo);
    let mut findings = Vec::new();
    let mut checked = 0;
    let legacy = store.legacy_file();
    if legacy.exists() {
        findings.push(LintFinding {
            path: repo.rel(&legacy),
            problem: "the single-file tracker layout is present beside per-record files".into(),
            fix: "split it with the `work migrate` of the tool that wrote it, then remove it"
                .into(),
        });
    }
    let sentinel = store.dir.join("_schema_version");
    if let Ok(v) = fs::read_to_string(&sentinel)
        && !matches!(v.trim(), "1" | "2")
    {
        findings.push(LintFinding {
            path: repo.rel(&sentinel),
            problem: format!(
                "layout version {:?} is not one this foremAIn reads (1 or 2)",
                v.trim()
            ),
            fix: "upgrade foremain, or restore the file to 2".into(),
        });
    }
    let fix_for = |why: &Unreadable| match why {
        Unreadable::Parse(p) if p.is_duplicate_key() => {
            "merge the two values into one key rather than deleting either".to_owned()
        }
        Unreadable::Parse(_) => "correct the YAML".to_owned(),
        Unreadable::Key(_) => "set name: to the file name, or rename the file".to_owned(),
        Unreadable::Io(_) => "check the file's permissions".to_owned(),
    };
    let a = store.active();
    let c = store.completed();
    checked += a.records.len() + a.bad.len() + c.records.len() + c.bad.len();
    for b in a.bad.iter().chain(&c.bad) {
        findings.push(LintFinding {
            path: repo.rel(&b.path),
            problem: b.why.to_string(),
            fix: fix_for(&b.why),
        });
    }
    let Ok(entries) = fs::read_dir(&store.dir) else {
        return (findings, checked);
    };
    let mut subdirs: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_dir()
                && p.file_name()
                    .is_some_and(|n| n != ACTIVE_DIR && n != COMPLETED_DIR)
        })
        .collect();
    subdirs.sort();
    for dir in subdirs {
        let keyed = !dir
            .file_name()
            .is_some_and(|n| n == "file_claims" || n == "pending_decisions");
        for path in record_files(&dir) {
            checked += 1;
            let result = fs::read(&path)
                .map_err(|e| e.to_string())
                .and_then(|b| track::check_other_record(&b, &stem(&path), keyed));
            if let Err(problem) = result {
                let fix = if problem.contains("duplicate") {
                    "merge the two values into one key rather than deleting either"
                } else if problem.contains("name") {
                    "set name: to the file name, or rename the file"
                } else {
                    "correct the YAML"
                };
                findings.push(LintFinding {
                    path: repo.rel(&path),
                    problem,
                    fix: fix.into(),
                });
            }
        }
    }
    (findings, checked)
}

/// `foremain track lint` and `foremain ci track-lint`.
pub fn lint(json: bool, repo: &Repo, io: &mut Io<'_>) -> Result<u8, String> {
    let (findings, checked) = lint_findings(repo);
    if json {
        say!(
            io.out,
            "{}",
            serde_json::json!({
                "schema_version": 1,
                "tracker_dir": repo.config.tracker_dir,
                "checked": checked,
                "ok": findings.is_empty(),
                "findings": findings,
            })
        );
    } else {
        for f in &findings {
            say!(io.out, "{}: {}", f.path, f.problem);
            say!(io.out, "  fix: {}", f.fix);
        }
        if !findings.is_empty() {
            say!(
                io.out,
                "why: track commands write records only after reading every one, so a record that does not parse or is misnamed stops pickup, update and release"
            );
        }
        say!(
            io.out,
            "{checked} record(s) under {}, {} problem(s)",
            repo.config.tracker_dir,
            findings.len()
        );
    }
    Ok(u8::from(!findings.is_empty()))
}

/// The repo's active track records (for `foremain map`); records that do
/// not parse are left out.
pub fn active_tracks(repo: &Repo) -> Vec<Track> {
    Store::new(repo)
        .active()
        .records
        .into_iter()
        .map(|(_, t)| t)
        .collect()
}

// ------------------------------------------------------------------ for track start

/// Pick up `name` in `repo` (the track's worktree) unless it is already
/// active; returns whether a record was written.
pub(crate) fn pickup_if_absent(
    name: &str,
    ctx: &Ctx,
    repo: &Repo,
    io: &mut Io<'_>,
) -> Result<bool, String> {
    let store = Store::new(repo);
    if store.active_path(name).is_file() {
        return Ok(false);
    }
    let m = command()
        .try_get_matches_from(["track", "pickup", name])
        .map_err(|e| e.to_string())?;
    let (_, pm) = m.subcommand().ok_or("pickup did not parse")?;
    pickup(pm, ctx, repo, io).map(|_| true)
}

/// Record `issue: <key>` on an active record (design 21.5): the agent
/// hooks read it to check who holds the issue. Stage it.
pub(crate) fn record_issue(
    repo: &Repo,
    name: &str,
    key: &str,
    io: &mut Io<'_>,
) -> Result<(), String> {
    let store = Store::new(repo);
    let _lock = store.lock()?;
    let path = store.active_path(name);
    let bytes = fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut t = Track::parse(&bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    if foremain_core::issue_claim::track_issue(&t.extra).is_some_and(|i| i.key() == key) {
        return Ok(());
    }
    t.extra.retain(|(k, _)| k != "issue");
    t.extra.push(("issue".into(), Node::str(key)));
    write_atomic(&path, t.to_yaml().as_bytes())?;
    stage(repo, &path, "pickup", name, io);
    Ok(())
}

/// Record `baseline: {result, commit}` and `harness` on an active record
/// (design 15.7, `track-record` v2 fields), and stage it.
pub(crate) fn record_baseline(
    repo: &Repo,
    name: &str,
    result: &str,
    commit: &str,
    harness: &str,
    io: &mut Io<'_>,
) -> Result<(), String> {
    let store = Store::new(repo);
    let _lock = store.lock()?;
    let path = store.active_path(name);
    let bytes = fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut t = Track::parse(&bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    t.extra.retain(|(k, _)| k != "baseline" && k != "harness");
    t.extra.push(("harness".into(), Node::str(harness)));
    t.extra.push((
        "baseline".into(),
        Node::Map(vec![
            (Node::str("result"), Node::str(result)),
            (Node::str("commit"), Node::str(commit)),
        ]),
    ));
    write_atomic(&path, t.to_yaml().as_bytes())?;
    stage(repo, &path, "pickup", name, io);
    Ok(())
}
