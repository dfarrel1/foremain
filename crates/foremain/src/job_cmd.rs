//! `foremain job`: run one command on whichever of the owner's machines has
//! room, with the files it needs, and get its output and exit code back
//! (design 23.19).
//!
//! ```yaml
//! # ${XDG_CONFIG_HOME}/foremain/config.yaml
//! placement:
//!   roles:
//!     build-1: build     # an SSH name; the role is what opts it in
//! ```
//!
//! The run has two steps on the machine, so that a dropped connection never
//! runs a command twice: the files are sent and unpacked, then the job is
//! started, which can be repeated without effect. From then on the job
//! belongs to the machine, and this command only reads its log.

use std::io::{Read, Write as _};
use std::path::{Path, PathBuf};
use std::process::{ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

use clap::{Arg, ArgAction, ArgGroup, ArgMatches, Command as Cli};
use foremain_core::fleet::FleetConfig;
use foremain_core::placement::{JobNeeds, JobReading, Seat, place_job};
use foremain_sys::ctx::Vars;

use crate::hook::placement as roles;
use crate::hunger_cmd;
use crate::job_remote::{self as remote, Fault, Job, Link, Stands};
use crate::repo::{Ctx, Io, git_out};
use crate::say;
use crate::sessions::ctx::Ctx as SCtx;

/// How long a dropped connection is tried again without one byte or
/// answer, before the job is left to run by itself.
const RECONNECT_FOR: Duration = Duration::from_secs(600);

/// The disk a job is promised on its machine without `--disk`, GiB.
const JOB_GIB: u64 = 10;

/// The command tree.
pub fn command() -> Cli {
    Cli::new("job")
        .about("Run a command on whichever of your machines has room, and get its output and exit code back")
        .subcommand_required(true)
        .arg_required_else_help(true)
        .subcommand(run_command())
        .subcommand(Cli::new("list").about("The jobs of the last 7 days on your machines, newest first"))
        .subcommand(
            Cli::new("logs")
                .about("What a job printed so far")
                .arg(id_arg())
                .arg(flag("follow", "Go on printing until it ends, then return its exit code")),
        )
        .subcommand(
            Cli::new("stop")
                .about("End a job: TERM to its processes, KILL after 10 seconds")
                .arg(id_arg()),
        )
        .subcommand(
            Cli::new("get")
                .about("Bring back the --get paths of a job that ended")
                .arg(id_arg())
                .arg(arg("into", "FOLDER", "Where to put them; a folder in foremAIn's state without it")),
        )
}

fn id_arg() -> Arg {
    Arg::new("id")
        .value_name("ID@MACHINE")
        .required(true)
        .help("The job, as job run and job list print it")
}

fn arg(name: &'static str, value: &'static str, help: &'static str) -> Arg {
    Arg::new(name).long(name).value_name(value).help(help)
}

fn flag(name: &'static str, help: &'static str) -> Arg {
    Arg::new(name)
        .long(name)
        .action(ArgAction::SetTrue)
        .help(help)
}

fn run_command() -> Cli {
    Cli::new("run")
        .about("Send the committed tree (or a folder) to a machine and run a command there")
        .long_about(
            "Send the committed tree (or a folder) to a machine and run a command there.\n\n\
             The machines are those with the role `build` under `placement.roles` in the user \
             config, reached by plain SSH. The command runs under nice in a folder of its own, \
             with the machine's own PATH; no variable, credential or SSH agent of this computer \
             is sent. Its output is printed here and its exit code returned. If the connection \
             drops, the job goes on.",
        )
        .arg(flag(
            "any",
            "The machine with the most room: load, then memory and disk",
        ))
        .arg(arg(
            "on",
            "MACHINE",
            "This machine, however loaded; memory and disk are still checked",
        ))
        .group(ArgGroup::new("where").args(["any", "on"]).required(true))
        .arg(arg(
            "send",
            "FOLDER",
            "Send this folder as it is now, not the committed tree; files git ignores stay out",
        ))
        .arg(flag("no-files", "Send nothing").conflicts_with("send"))
        .arg(flag(
            "allow-dirty",
            "Send the committed tree although there are uncommitted changes, which stay out",
        ))
        .arg(
            arg(
                "get",
                "PATH",
                "A file or folder the command makes, to bring back when it ends; repeatable",
            )
            .action(ArgAction::Append),
        )
        .arg(
            arg(
                "into",
                "FOLDER",
                "Where --get puts them; a folder in foremAIn's state without it",
            )
            .requires("get"),
        )
        .arg(arg(
            "time",
            "LIMIT",
            "End the command after this long, such as 90m; exit 3",
        ))
        .arg(
            arg("memory", "GIB", "Free memory the machine must have")
                .value_parser(clap::value_parser!(u32))
                .default_value("4"),
        )
        .arg(
            arg(
                "disk",
                "GIB",
                "Free disk the machine must have; fleet.min_disk_gib without it",
            )
            .value_parser(clap::value_parser!(u64)),
        )
        .arg(flag("detach", "Return as soon as the command has started"))
        .arg(flag(
            "dry-run",
            "Say where it would run and what every machine answered; send nothing",
        ))
        .arg(
            Arg::new("command")
                .value_name("COMMAND")
                .num_args(1..)
                .last(true)
                .required(true)
                .help("The command and its arguments; use sh -c '...' for a shell line"),
        )
}

/// Run a `job` verb.
pub fn run(m: &ArgMatches, ctx: &Ctx, io: &mut Io<'_>) -> u8 {
    let (verb, r) = match m.subcommand() {
        Some(("run", sm)) => ("run", run_verb(sm, ctx, io)),
        Some(("list", _)) => ("list", list_verb(ctx, io)),
        Some(("logs", sm)) => ("logs", logs_verb(sm, ctx, io)),
        Some(("stop", sm)) => ("stop", stop_verb(sm, ctx, io)),
        Some(("get", sm)) => ("get", get_verb(sm, ctx, io)),
        _ => return 2,
    };
    r.unwrap_or_else(|e| {
        say!(io.err, "foremain job {verb}: {e}");
        1
    })
}

fn one<'a>(m: &'a ArgMatches, name: &str) -> Option<&'a str> {
    m.get_one::<String>(name).map(String::as_str)
}

fn many(m: &ArgMatches, name: &str) -> Vec<String> {
    m.get_many::<String>(name)
        .map_or_default(|v| v.cloned().collect())
}

/// The owner's build machines and how they are reached.
struct Machines {
    names: Vec<String>,
    sctx: SCtx,
    limits: foremain_workgraph::hunger::Limits,
    min_disk_gib: u64,
}

impl Machines {
    fn of(ctx: &Ctx) -> Result<Machines, String> {
        let user = ctx.user_config().required()?;
        let names: Vec<String> = roles::config(&user)
            .0
            .roles
            .into_iter()
            .filter(|(_, role)| role == "build")
            .map(|(name, _)| name)
            .collect();
        if names.is_empty() {
            return Err("no machine takes jobs\nwhy: a job goes only to a machine you gave the role build\nfix: add it to the user config, by its SSH name:\n  placement:\n    roles:\n      build-1: build".into());
        }
        let min_disk_gib = user
            .parse_section::<FleetConfig>("fleet")?
            .unwrap_or_default()
            .min_disk_gib;
        Ok(Machines {
            names,
            limits: hunger_cmd::limits_of(&user)?,
            sctx: SCtx::from_repo(ctx)?,
            min_disk_gib,
        })
    }

    fn known(&self, name: &str) -> Result<String, String> {
        self.names
            .iter()
            .find(|n| *n == name)
            .cloned()
            .ok_or_else(|| {
                format!(
                    "{name} does not take jobs\nwhy: only a machine with the role build does: {}\nfix: name one of them, or give {name} the role under placement.roles in the user config",
                    self.names.join(", ")
                )
            })
    }

    fn links(&self, name: &str) -> Vec<Link> {
        if name == self.sctx.machine {
            vec![Link::Here]
        } else {
            self.sctx
                .config
                .routes_for(name)
                .into_iter()
                .map(Link::Ssh)
                .collect()
        }
    }

    /// Ask `names` all at once.
    fn ask_all(
        &self,
        names: &[String],
        script: &str,
        vars: &Vars,
    ) -> Vec<Result<(Link, String), Fault>> {
        std::thread::scope(|s| {
            let asked: Vec<_> = names
                .iter()
                .map(|n| self.links(n))
                .map(|links| s.spawn(move || ask(links, script, vars)))
                .collect();
            asked
                .into_iter()
                .map(|h| {
                    h.join()
                        .unwrap_or_else(|_| Err(Fault::Link("the question failed".into())))
                })
                .collect()
        })
    }
}

/// Run `script` over the first of a machine's routes that connects.
fn ask(links: Vec<Link>, script: &str, vars: &Vars) -> Result<(Link, String), Fault> {
    let mut last = Fault::Link("it has no route".into());
    for link in links {
        match link.ask(script, vars) {
            Ok(out) => return Ok((link, out)),
            Err(e @ Fault::Link(_)) => last = e,
            Err(e) => return Err(e),
        }
    }
    Err(last)
}

/// What is sent.
enum Files {
    None,
    /// The tree of a commit, without the paths in `out`.
    Commit {
        top: PathBuf,
        commit: String,
        sub: String,
        out: Vec<String>,
    },
    /// These paths of a folder.
    Folder {
        dir: PathBuf,
        paths: Vec<String>,
        out: Vec<String>,
    },
}

/// Paths in NUL-separated output, those that name a credential apart.
fn split_paths(paths: impl Iterator<Item = String>) -> (Vec<String>, Vec<String>) {
    paths.partition(|p| !remote::credential_path(p))
}

fn nul_separated(s: &str) -> impl Iterator<Item = String> + '_ {
    s.split('\0').filter(|p| !p.is_empty()).map(str::to_owned)
}

/// Every file and link under `dir`, relative to it.
fn walk(dir: &Path) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut left = vec![PathBuf::new()];
    while let Some(rel) = left.pop() {
        let here = dir.join(&rel);
        let rd = std::fs::read_dir(&here).map_err(|e| format!("{}: {e}", here.display()))?;
        for e in rd {
            let e = e.map_err(|e| format!("{}: {e}", here.display()))?;
            let path = rel.join(e.file_name());
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                left.push(path);
            } else {
                let text = path.to_str().ok_or_else(|| {
                    format!("{}: the name is not UTF-8", dir.join(&path).display())
                })?;
                out.push(text.to_owned());
            }
        }
    }
    out.sort();
    Ok(out)
}

impl Files {
    fn of(m: &ArgMatches, cwd: &Path) -> Result<Files, String> {
        if m.get_flag("no-files") {
            return Ok(Files::None);
        }
        match one(m, "send") {
            Some(dir) => Files::folder(&cwd.join(dir)),
            None => Files::commit(cwd, m.get_flag("allow-dirty")),
        }
    }

    fn folder(dir: &Path) -> Result<Files, String> {
        if !dir.is_dir() {
            return Err(format!("--send {}: not a folder", dir.display()));
        }
        let listed = git_out(dir, &["ls-files", "-co", "--exclude-standard", "-z"])
            .map(|s| {
                // A submodule is listed as its folder, a deleted file still
                // by its name: neither is a file to send.
                nul_separated(&s)
                    .filter(|p| dir.join(p).symlink_metadata().is_ok_and(|f| !f.is_dir()))
                    .collect::<Vec<_>>()
            })
            .filter(|v| !v.is_empty());
        let all = match listed {
            Some(v) => v,
            // Outside git, or a folder git ignores (build output).
            None => walk(dir)?,
        };
        let (paths, out) = split_paths(all.into_iter());
        Ok(Files::Folder {
            dir: dir.to_owned(),
            paths,
            out,
        })
    }

    fn commit(cwd: &Path, allow_dirty: bool) -> Result<Files, String> {
        let (Some(top), Some(commit)) = (
            git_out(cwd, &["rev-parse", "--show-toplevel"]),
            git_out(cwd, &["rev-parse", "--verify", "HEAD"]),
        ) else {
            return Err("there is no commit here to send\nfix: --send FOLDER sends a folder as it is; --no-files sends nothing".into());
        };
        let top = PathBuf::from(top);
        let changed = git_out(&top, &["status", "--porcelain"])
            .ok_or("git status failed")?
            .lines()
            .count();
        if changed > 0 && !allow_dirty {
            return Err(format!(
                "{changed} changed file(s) are not committed\nwhy: the committed tree is what is sent, so the command would not see them\nfix: commit them, or --send . for the folder as it is now, or --allow-dirty to leave them out"
            ));
        }
        let tracked = git_out(&top, &["ls-tree", "-r", "--name-only", "-z", &commit])
            .ok_or("git ls-tree failed")?;
        let (sent, out) = split_paths(nul_separated(&tracked));
        if sent.is_empty() {
            return Err(format!(
                "commit {} has no file to send\nfix: --no-files sends nothing",
                commit.get(..8).unwrap_or(&commit)
            ));
        }
        Ok(Files::Commit {
            sub: git_out(cwd, &["rev-parse", "--show-prefix"]).unwrap_or_default(),
            top,
            commit,
            out,
        })
    }

    fn left_out(&self) -> &[String] {
        match self {
            Files::None => &[],
            Files::Commit { out, .. } | Files::Folder { out, .. } => out,
        }
    }

    /// The folder of the tree the command runs in.
    fn sub(&self) -> &str {
        match self {
            Files::Commit { sub, .. } => sub,
            _ => "",
        }
    }

    fn describe(&self) -> String {
        match self {
            Files::None => "no files".into(),
            Files::Commit { commit, .. } => {
                format!("commit {}", commit.get(..8).unwrap_or(commit))
            }
            Files::Folder { dir, paths, .. } => {
                format!("{} file(s) of {}", paths.len(), dir.display())
            }
        }
    }

    /// The program that writes the files as a gzipped tar, and the path
    /// list it reads.
    fn packer(&self) -> Option<(Command, Option<Vec<u8>>)> {
        match self {
            Files::None => None,
            Files::Commit {
                top, commit, out, ..
            } => {
                let mut c = Command::new("git");
                c.current_dir(top)
                    .args(["archive", "--format=tar.gz", commit, "--", "."])
                    .args(out.iter().map(|p| format!(":(exclude,top,literal){p}")));
                Some((c, None))
            }
            Files::Folder { dir, paths, .. } => {
                let mut c = Command::new("tar");
                // Without the variable, macOS tar adds a `._` file for each
                // file with extended attributes.
                c.env("COPYFILE_DISABLE", "1")
                    .args(["-czf", "-", "-C"])
                    .arg(dir)
                    .args(["--null", "-T", "-"]);
                let list = paths.iter().flat_map(|p| format!("./{p}\0").into_bytes());
                Some((c, Some(list.collect())))
            }
        }
    }
}

/// Send `files` and unpack them in the job's folder. After an error
/// nothing has run.
fn send(link: &Link, id: &str, files: &Files, gib: u64, vars: &Vars) -> Result<(), String> {
    let Some((mut pack, list)) = files.packer() else {
        return link
            .ask(&remote::receive_script(id, false, gib), vars)
            .map(drop)
            .map_err(|e| e.to_string());
    };
    let mut packer = pack
        .stdin(if list.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{}: {e}", pack.get_program().to_string_lossy()))?;
    let stream = packer.stdout.take().ok_or("no stream from the packer")?;
    let ssh = link
        .command(&remote::receive_script(id, true, gib), vars)
        .stdin(Stdio::from(stream))
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn();
    let ssh = match ssh {
        Ok(r) => r,
        Err(e) => {
            let _ = packer.kill();
            let _ = packer.wait();
            return Err(format!("ssh: {e}"));
        }
    };
    let feeder = packer.stdin.take().map(|mut to| {
        std::thread::spawn(move || {
            // A packer that stopped reading says why itself.
            let _ = to.write_all(&list.unwrap_or_default());
        })
    });
    let here = packer.wait_with_output();
    let there = ssh.wait_with_output();
    if let Some(f) = feeder {
        let _ = f.join();
    }
    let there = there.map_err(|e| e.to_string())?;
    let here = here.map_err(|e| e.to_string())?;
    let lines = |err: &[u8]| {
        let err = String::from_utf8_lossy(err);
        let l: Vec<&str> = err.lines().filter(|l| !l.trim().is_empty()).collect();
        l.join("; ")
    };
    // A machine that stops reading breaks the packer's pipe; any other
    // failure of the packer is the first cause.
    let packing = lines(&here.stderr);
    if !here.status.success() && !packing.is_empty() && !packing.contains("Broken pipe") {
        if there.status.success() {
            let _ = link.ask(&remote::discard_script(id), vars);
        }
        return Err(format!("packing failed: {packing}"));
    }
    if !there.status.success() {
        return Err(lines(&there.stderr));
    }
    if !here.status.success() {
        let _ = link.ask(&remote::discard_script(id), vars);
        return Err(format!("packing failed: {}", here.status));
    }
    Ok(())
}

/// Send the files; on a machine whose foremAIn leases room the job's
/// promise of `gib` is taken there first, under that machine's own lock.
fn leased_send(
    at: &At<'_>,
    leases: bool,
    gib: u64,
    files: &Files,
    vars: &Vars,
    io: &mut Io<'_>,
) -> Result<(), String> {
    if leases {
        say!(
            io.err,
            "{} leases {gib} GiB of disk for the job",
            at.machine
        );
    } else {
        say!(
            io.err,
            "{} has no foremAIn that leases room: its free disk was checked as before, and the job takes no lease",
            at.machine
        );
    }
    send(at.link, at.id, files, gib, vars)
        .map_err(|e| format!("sending to {} failed, and nothing ran: {e}", at.machine))
}

/// Try `f` until it does not fail on the connection, for at most
/// [`RECONNECT_FOR`].
fn retried<T>(mut f: impl FnMut() -> Result<T, Fault>) -> Result<T, Fault> {
    let began = Instant::now();
    let mut gap = Duration::from_secs(1);
    loop {
        match f() {
            Err(Fault::Link(_)) if began.elapsed() < RECONNECT_FOR => {
                std::thread::sleep(gap);
                gap = (gap * 2).min(Duration::from_secs(30));
            }
            r => return r,
        }
    }
}

/// How reading a log ended.
enum Read1 {
    /// The machine said how the job stands.
    Stands(Stands),
    /// The connection dropped, with this message.
    Dropped(String),
    /// Nobody reads the output here any more.
    Closed,
}

/// Copy the log to `io.out` until end of stream, adding to `got`.
fn copy(mut from: ChildStdout, got: &mut u64, io: &mut Io<'_>) -> bool {
    let mut buf = [0u8; 16 * 1024];
    loop {
        match from.read(&mut buf) {
            Ok(0) => return true,
            Ok(n) => {
                if io.out.write_all(&buf[..n]).is_err() || io.out.flush().is_err() {
                    return false;
                }
                *got += n as u64;
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return true,
        }
    }
}

/// One connection that prints the log from byte `got` on.
fn read_log(
    link: &Link,
    id: &str,
    got: &mut u64,
    follow: bool,
    vars: &Vars,
    io: &mut Io<'_>,
) -> Result<Read1, String> {
    let mut child = link
        .command(&remote::follow_script(id, *got, follow), vars)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("ssh: {e}"))?;
    let (Some(out), Some(mut err)) = (child.stdout.take(), child.stderr.take()) else {
        return Err("no stream from ssh".into());
    };
    let said = std::thread::spawn(move || {
        let mut all = Vec::new();
        let _ = err.read_to_end(&mut all);
        String::from_utf8_lossy(&all).into_owned()
    });
    if !copy(out, got, io) {
        let _ = child.kill();
        let _ = child.wait();
        return Ok(Read1::Closed);
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    let said = said.join().unwrap_or_default();
    let end = said
        .lines()
        .filter_map(|l| l.strip_prefix(remote::END_MARK))
        .next_back()
        .and_then(Stands::parse);
    match (end, status.code()) {
        (Some(s), Some(0)) => Ok(Read1::Stands(s)),
        (_, Some(92)) => Err(format!("no job {id} there")),
        _ => Ok(Read1::Dropped(remote::last_line(&said).to_owned())),
    }
}

/// Print a job's log, over as many connections as it takes. `None` when
/// the output here was closed.
fn follow(
    at: &At<'_>,
    follow: bool,
    vars: &Vars,
    io: &mut Io<'_>,
) -> Result<Option<Stands>, String> {
    let mut got = 0;
    let mut since = Instant::now();
    let mut gap = Duration::from_secs(1);
    let mut told = false;
    loop {
        let before = got;
        let began = Instant::now();
        let e = match read_log(at.link, at.id, &mut got, follow, vars, io)? {
            Read1::Stands(s) => return Ok(Some(s)),
            Read1::Closed => return Ok(None),
            Read1::Dropped(e) => e,
        };
        // A connection that carried output or stood for a minute was a
        // good one: its drop starts a new count.
        if got > before || began.elapsed() > Duration::from_secs(60) {
            (since, gap, told) = (Instant::now(), Duration::from_secs(1), false);
        }
        if since.elapsed() > RECONNECT_FOR {
            return Err(format!(
                "{} has not answered for 10 minutes ({e}); the job goes on there\nfix: when it answers, foremain job logs {}@{} --follow",
                at.machine, at.id, at.machine
            ));
        }
        if !told {
            say!(
                io.err,
                "connection to {} dropped ({e}); the job goes on, connecting again",
                at.machine
            );
            told = true;
        }
        std::thread::sleep(gap);
        gap = (gap * 2).min(Duration::from_secs(30));
    }
}

/// A job on a machine.
struct At<'a> {
    machine: &'a str,
    link: &'a Link,
    id: &'a str,
}

/// The exit code of a job that stands so, with a line for each end that is
/// not the command's own.
fn code_of(s: Stands, at: &At<'_>, io: &mut Io<'_>) -> u8 {
    match s {
        Stands::Exited(c) => c,
        Stands::Running => 0,
        Stands::Stopped(c) => {
            say!(io.err, "{}@{} was stopped", at.id, at.machine);
            c
        }
        Stands::OverTime => {
            say!(io.err, "{}@{} reached its time limit", at.id, at.machine);
            3
        }
        Stands::Lost => {
            say!(
                io.err,
                "{}@{} ended without an exit code: {} restarted, or the job's supervisor was killed",
                at.id,
                at.machine,
                at.machine
            );
            1
        }
    }
}

/// `path`, when it stays inside the folder the command runs in.
fn inside(path: &str) -> Result<String, String> {
    use std::path::Component;
    let ok = !path.is_empty()
        && Path::new(path)
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir));
    if ok {
        Ok(path.to_owned())
    } else {
        Err(format!(
            "--get {path}: name a path inside the folder the command runs in"
        ))
    }
}

/// Bring a job's results into `dir`.
fn fetch(at: &At<'_>, dir: &Path, vars: &Vars, io: &mut Io<'_>) -> Result<(), String> {
    let missing =
        retried(|| at.link.ask(&remote::get_errors_script(at.id), vars)).map_err(|e| match e {
            Fault::Script(Some(96), _) => format!("{}@{} kept no results", at.id, at.machine),
            e => e.to_string(),
        })?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let unpacked = retried(|| {
        let broken = |e: std::io::Error| Fault::Script(None, e.to_string());
        let mut from = at
            .link
            .command(&remote::results_script(at.id), vars)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(broken)?;
        let stream = from
            .stdout
            .take()
            .ok_or_else(|| Fault::Script(None, "no stream from ssh".into()))?;
        let tar = Command::new("tar")
            .args(["-xzf", "-", "-C"])
            .arg(dir)
            .stdin(Stdio::from(stream))
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output();
        let sent = from.wait().map_err(broken)?;
        let tar = tar.map_err(broken)?;
        if sent.code() == Some(255) {
            return Err(Fault::Link("the connection dropped".into()));
        }
        if !tar.status.success() || !sent.success() {
            let err = String::from_utf8_lossy(&tar.stderr);
            return Err(Fault::Script(None, remote::last_line(&err).to_owned()));
        }
        Ok(())
    });
    unpacked.map_err(|e| format!("results of {}@{}: {e}", at.id, at.machine))?;
    say!(io.err, "results in {}", dir.display());
    let missing: Vec<&str> = missing.lines().filter(|l| !l.trim().is_empty()).collect();
    if missing.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "not every --get path came back: {}",
            missing.join("; ")
        ))
    }
}

/// How a machine that answered is reached, and whether it leases room.
type Route = Option<(Link, bool)>;

/// Ask `names` and order them, the best first.
fn seats(
    ms: &Machines,
    names: &[String],
    needs: JobNeeds,
    vars: &Vars,
) -> (Vec<Seat>, Vec<JobReading>, Vec<Route>) {
    let mut links = Vec::new();
    let readings: Vec<JobReading> = names
        .iter()
        .zip(ms.ask_all(names, &remote::probe_script(), vars))
        .map(|(name, answer)| {
            let (link, room) = match answer {
                Ok((link, text)) => (
                    Some((link, remote::leases_room(&text))),
                    remote::parse_room(&text),
                ),
                Err(e) => (None, Err(format!("no answer: {e}"))),
            };
            links.push(link);
            JobReading {
                machine: name.clone(),
                high: ms.limits.band_of(name).high,
                room,
            }
        })
        .collect();
    (place_job(&readings, needs), readings, links)
}

/// One machine's line: what it answered and why it was passed over.
fn seat_line(s: &Seat, readings: &[JobReading]) -> String {
    let room = readings
        .iter()
        .find(|r| r.machine == s.machine)
        .and_then(|r| r.room.as_ref().ok());
    let has = room.map(|r| {
        format!(
            "load {:.2} per core, {:.0} GiB of memory and {} GiB of disk free",
            s.load_per_core, r.free_memory_gib, r.free_disk_gib
        )
    });
    match (&s.why_not, has) {
        (Some(w), Some(h)) => format!("{}: {w} ({h})", s.machine),
        (Some(w), None) => format!("{}: {w}", s.machine),
        (None, h) => format!("{}: {}", s.machine, h.unwrap_or_default()),
    }
}

/// A new job id: the time, and digits that tell apart jobs of one second.
fn new_id(now: Duration) -> String {
    format!(
        "{:x}-{:04x}{:04x}",
        now.as_secs(),
        std::process::id() & 0xffff,
        (now.subsec_nanos() >> 8) & 0xffff
    )
}

fn run_verb(m: &ArgMatches, ctx: &Ctx, io: &mut Io<'_>) -> Result<u8, String> {
    let vars = &ctx.vars;
    let command = many(m, "command");
    let get = many(m, "get")
        .iter()
        .map(|p| inside(p))
        .collect::<Result<Vec<_>, _>>()?;
    let limit = match one(m, "time") {
        None => 0,
        Some(t) => foremain_core::track_rules::parse_duration(t)
            .filter(|s| *s > 0)
            .ok_or_else(|| format!("--time {t}: not a length of time such as 90m or 2h"))?,
    };
    let ms = Machines::of(ctx)?;
    let named = one(m, "on").map(|n| ms.known(n)).transpose()?;
    let files = Files::of(m, &ctx.cwd)?;
    let needs = JobNeeds {
        memory_gib: f64::from(m.get_one::<u32>("memory").copied().unwrap_or(4)),
        disk_gib: m.get_one::<u64>("disk").copied().unwrap_or(ms.min_disk_gib),
        named: named.is_some(),
    };
    let candidates = named.map_or_else(|| ms.names.clone(), |n| vec![n]);
    let (order, readings, links) = seats(&ms, &candidates, needs, vars);
    let Some(best) = order.first().filter(|s| s.why_not.is_none()) else {
        let refusals: Vec<String> = order.iter().map(|s| seat_line(s, &readings)).collect();
        return Err(format!(
            "no machine can take it, and nothing was sent\n  {}\nfix: wait, free some room, or ask for less with --memory or --disk; --on MACHINE ignores load",
            refusals.join("\n  ")
        ));
    };
    let (link, leases) = candidates
        .iter()
        .position(|n| *n == best.machine)
        .and_then(|i| links[i].as_ref())
        .map(|(l, leases)| (l, *leases))
        .ok_or("the machine chosen has no route")?;
    say!(io.err, "on {}", seat_line(best, &readings));
    for s in &order[1..] {
        let why = if s.why_not.is_some() {
            "passed over"
        } else {
            "less room"
        };
        say!(io.err, "{why}: {}", seat_line(s, &readings));
    }
    if !files.left_out().is_empty() {
        say!(
            io.err,
            "left out, named like a credential: {}",
            files.left_out().join(", ")
        );
    }
    if m.get_flag("dry-run") {
        say!(io.err, "dry run: {} would be sent", files.describe());
        return Ok(0);
    }

    let id = new_id(foremain_sys::clock::since_epoch());
    let at = At {
        machine: &best.machine,
        link,
        id: &id,
    };
    let gib = m.get_one::<u64>("disk").copied().unwrap_or(JOB_GIB);
    leased_send(&at, leases, gib, &files, vars, io)?;
    let start = remote::start_script(Job {
        id: &id,
        command: &command,
        sub: files.sub(),
        limit,
        get: &get,
    });
    retried(|| link.ask(&start, vars)).map_err(|e| match e {
        Fault::Link(e) => format!(
            "{} stopped answering while the job was started ({e})\nfix: when it answers, foremain job list says whether {id} runs",
            at.machine
        ),
        Fault::Script(..) => format!("{} did not start the job: {e}", at.machine),
    })?;
    say!(
        io.err,
        "job {id}@{} started with {}",
        at.machine,
        files.describe()
    );
    if m.get_flag("detach") {
        say!(io.out, "{id}@{}", at.machine);
        return Ok(0);
    }
    let Some(s) = follow(&at, true, vars, io)? else {
        return Ok(0);
    };
    let code = code_of(s, &at, io);
    if !get.is_empty() && s != Stands::Lost {
        let dir = results_dir(m, &ms, ctx, &id);
        if let Err(e) = fetch(&at, &dir, vars, io) {
            // The command's own failure is the one to report.
            say!(io.err, "foremain job run: {e}");
            return Ok(if code == 0 { 1 } else { code });
        }
    }
    Ok(code)
}

/// Where a job's results go.
fn results_dir(m: &ArgMatches, ms: &Machines, ctx: &Ctx, id: &str) -> PathBuf {
    one(m, "into").map_or_else(
        || ms.sctx.state.join("job-results").join(id),
        |d| ctx.cwd.join(d),
    )
}

/// The machine and id in an `ID@MACHINE` argument.
fn job_named(m: &ArgMatches, ms: &Machines) -> Result<(String, String), String> {
    let text = one(m, "id").unwrap_or_default();
    match text.split_once('@') {
        Some((id, machine)) if remote::valid_id(id) => Ok((id.to_owned(), ms.known(machine)?)),
        _ => Err(format!(
            "{text}: not a job\nfix: name it as foremain job list prints it, such as 6b30265d-8ec6953a@{}",
            ms.names[0]
        )),
    }
}

/// A script's fault on job `id`, in words.
fn job_fault(e: &Fault, id: &str, machine: &str) -> String {
    match e {
        Fault::Script(Some(92), _) => format!("{machine} has no job {id}"),
        Fault::Link(e) => format!("no answer from {machine}: {e}"),
        Fault::Script(..) => format!("{machine}: {e}"),
    }
}

fn list_verb(ctx: &Ctx, io: &mut Io<'_>) -> Result<u8, String> {
    let ms = Machines::of(ctx)?;
    let mut rows: Vec<(i64, String)> = Vec::new();
    let mut unread = Vec::new();
    let answers = ms.ask_all(&ms.names, &remote::list_script(), &ctx.vars);
    for (name, answer) in ms.names.iter().zip(answers) {
        let text = match answer {
            Ok((_, text)) => text,
            Err(e) => {
                unread.push(format!("{name}: no answer: {e}"));
                continue;
            }
        };
        for l in text.lines() {
            let mut f = l.splitn(4, '\t');
            let (Some(id), Some(state), Some(at), Some(cmd)) =
                (f.next(), f.next(), f.next(), f.next())
            else {
                unread.push(format!("{name}: unread line {l:?}"));
                continue;
            };
            let state =
                Stands::parse(state).map_or_else(|| "unknown".to_owned(), |s| s.to_string());
            let at: i64 = at.parse().unwrap_or(0);
            let ago = foremain_core::session_view::ago(ctx.now.unix, at);
            rows.push((at, format!("{id}@{name}  {state}  {ago}  {cmd}")));
        }
    }
    rows.sort_by(|a, b| b.cmp(a));
    for (_, row) in &rows {
        say!(io.out, "{row}");
    }
    if rows.is_empty() && unread.is_empty() {
        say!(io.err, "no jobs in the last 7 days");
    }
    for u in &unread {
        say!(io.err, "{u}");
    }
    Ok(u8::from(!unread.is_empty()))
}

fn logs_verb(m: &ArgMatches, ctx: &Ctx, io: &mut Io<'_>) -> Result<u8, String> {
    let ms = Machines::of(ctx)?;
    let (id, machine) = job_named(m, &ms)?;
    let (link, _) =
        ask(ms.links(&machine), "exit 0", &ctx.vars).map_err(|e| job_fault(&e, &id, &machine))?;
    let at = At {
        machine: &machine,
        link: &link,
        id: &id,
    };
    let to_the_end = m.get_flag("follow");
    let Some(s) = follow(&at, to_the_end, &ctx.vars, io)? else {
        return Ok(0);
    };
    if to_the_end {
        return Ok(code_of(s, &at, io));
    }
    say!(io.err, "{id}@{machine}: {s}");
    Ok(0)
}

fn stop_verb(m: &ArgMatches, ctx: &Ctx, io: &mut Io<'_>) -> Result<u8, String> {
    let ms = Machines::of(ctx)?;
    let (id, machine) = job_named(m, &ms)?;
    let (_, said) = ask(ms.links(&machine), &remote::stop_script(&id), &ctx.vars)
        .map_err(|e| job_fault(&e, &id, &machine))?;
    let said = said.trim();
    if let Some(end) = said.strip_prefix("ended ") {
        // It can end by itself in the second before the stop is seen.
        let how = Stands::parse(end).map_or_else(|| end.to_owned(), |s| s.to_string());
        say!(io.out, "{id}@{machine}: {how}");
        Ok(0)
    } else if let Some(end) = said.strip_prefix("over ") {
        let how = Stands::parse(end).map_or_else(|| end.to_owned(), |s| s.to_string());
        say!(io.out, "{id}@{machine} had ended already: {how}");
        Ok(0)
    } else if said == "lost" {
        say!(
            io.out,
            "{id}@{machine} was not running: its supervisor is gone"
        );
        Ok(0)
    } else {
        Err(format!(
            "{id}@{machine} has not ended 20 seconds after the stop\nfix: foremain job list shows whether it has since"
        ))
    }
}

fn get_verb(m: &ArgMatches, ctx: &Ctx, io: &mut Io<'_>) -> Result<u8, String> {
    let ms = Machines::of(ctx)?;
    let (id, machine) = job_named(m, &ms)?;
    let (link, _) =
        ask(ms.links(&machine), "exit 0", &ctx.vars).map_err(|e| job_fault(&e, &id, &machine))?;
    let at = At {
        machine: &machine,
        link: &link,
        id: &id,
    };
    fetch(&at, &results_dir(m, &ms, ctx, &id), &ctx.vars, io).map(|()| 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_tree_is_sound() {
        command().debug_assert();
    }

    #[test]
    fn a_place_and_a_command_are_required() {
        let ok = |a: &[&str]| command().try_get_matches_from(a).is_ok();
        assert!(ok(&["job", "run", "--any", "--", "ls", "-l"]));
        assert!(ok(&["job", "run", "--on", "host-b", "--", "ls"]));
        assert!(!ok(&["job", "run", "--", "ls"]));
        assert!(!ok(&["job", "run", "--any", "--on", "host-b", "--", "ls"]));
        assert!(!ok(&["job", "run", "--any"]));
    }

    #[test]
    fn a_result_path_stays_inside() {
        assert!(inside("target/report.xml").is_ok());
        for p in ["", "/etc/passwd", "../x", "a/../../x"] {
            assert!(inside(p).is_err(), "{p}");
        }
    }

    #[test]
    fn new_ids_are_valid() {
        assert!(remote::valid_id(
            &new_id(foremain_sys::clock::since_epoch())
        ));
    }
}
