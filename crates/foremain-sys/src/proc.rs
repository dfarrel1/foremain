//! Child processes with a timeout: run a program, collect what it printed,
//! and kill it when it runs too long. A timeout or an error is never a
//! pass: every result says which outcome happened.
//!
//! How a run waits:
//! - The child is waited on with a blocking `wait()` on its own thread; the
//!   caller takes the result through a channel with a deadline. No polling,
//!   so a 2 ms child returns in 2 ms.
//! - A captured child runs in its own process group. On timeout the whole
//!   group is killed, so helpers it started do not linger. An attached child
//!   (one that may read the terminal) stays in the caller's group, so it can
//!   still read a passphrase, and only the child is killed.
//! - Its stdout and stderr are drained on their own threads. Once the child
//!   has exited, the drains get a short grace period; a grandchild that
//!   keeps a pipe open (an ssh or gpg helper) cannot hold the caller past it.

use std::ffi::{OsStr, OsString};
use std::io::{self, Read, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// How a run ended.
#[derive(Debug)]
pub enum Outcome {
    /// The program exited with status 0.
    Success(Output),
    /// The program exited non-zero or was killed by a signal.
    Failed(Output),
    /// The program was not found.
    NotFound,
    /// The program ran past the timeout and was killed.
    TimedOut(Duration),
    /// Starting or waiting for the program failed for another reason.
    Error(io::Error),
}

impl Outcome {
    /// True for [`Outcome::Success`].
    pub fn is_success(&self) -> bool {
        matches!(self, Outcome::Success(_))
    }

    /// Standard output of a successful run.
    pub fn stdout(self) -> Option<String> {
        match self {
            Outcome::Success(o) => Some(o.stdout),
            _ => None,
        }
    }
}

/// What a finished program printed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    /// Exit code, `None` when killed by a signal.
    pub code: Option<i32>,
    /// Standard output, lossily decoded.
    pub stdout: String,
    /// Standard error, lossily decoded.
    pub stderr: String,
}

/// A deadline for every child this process starts, once set (a hook sets
/// its budget here): a run's timeout is cut to it, and after it no child
/// starts.
static DEADLINE: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();

/// Bound every later run in this process by `at`. The first call wins.
pub fn set_deadline(at: Instant) {
    let _ = DEADLINE.set(at);
}

/// `timeout`, cut to the process deadline; `None` once it has passed.
fn bounded(timeout: Duration) -> Option<Duration> {
    match DEADLINE.get() {
        None => Some(timeout),
        Some(d) => {
            let left = d.saturating_duration_since(Instant::now());
            (!left.is_zero()).then(|| left.min(timeout))
        }
    }
}

/// How long the output drains may run on after the child has exited.
pub const DRAIN_GRACE: Duration = Duration::from_secs(1);

/// One program to run: the builder behind [`run`], [`run_attached`] and
/// [`run_input`].
#[derive(Debug, Clone)]
pub struct Cmd {
    program: OsString,
    args: Vec<OsString>,
    dir: Option<PathBuf>,
    envs: Vec<(OsString, OsString)>,
    removed: Vec<OsString>,
    input: Option<Vec<u8>>,
    attached: bool,
    timeout: Duration,
    own_timeout: bool,
}

impl Cmd {
    /// `program`, with a 30-second timeout until [`Cmd::timeout`] says
    /// otherwise.
    pub fn new(program: impl AsRef<OsStr>) -> Self {
        Cmd {
            program: program.as_ref().to_owned(),
            args: Vec::new(),
            dir: None,
            envs: Vec::new(),
            removed: Vec::new(),
            input: None,
            attached: false,
            timeout: Duration::from_secs(30),
            own_timeout: false,
        }
    }

    /// Add arguments.
    #[must_use]
    pub fn args<I, S>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        self.args
            .extend(args.into_iter().map(|a| a.as_ref().to_owned()));
        self
    }

    /// Run in `dir`.
    #[must_use]
    pub fn dir(mut self, dir: Option<&Path>) -> Self {
        self.dir = dir.map(Path::to_path_buf);
        self
    }

    /// Set an environment variable for the child.
    #[must_use]
    pub fn env(mut self, k: impl AsRef<OsStr>, v: impl AsRef<OsStr>) -> Self {
        self.envs
            .push((k.as_ref().to_owned(), v.as_ref().to_owned()));
        self
    }

    /// Leave an inherited environment variable out of the child's
    /// environment.
    #[must_use]
    pub fn env_remove(mut self, k: impl AsRef<OsStr>) -> Self {
        self.removed.push(k.as_ref().to_owned());
        self
    }

    /// Write `input` to the child's stdin (otherwise stdin is closed).
    #[must_use]
    pub fn input(mut self, input: &[u8]) -> Self {
        self.input = Some(input.to_vec());
        self
    }

    /// Give the child the caller's stdin, stdout and stderr; nothing is
    /// captured.
    #[must_use]
    pub fn attached(mut self) -> Self {
        self.attached = true;
        self
    }

    /// Kill the child after `timeout`.
    #[must_use]
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Bound the child by its own timeout only, not by the process deadline
    /// a hook set: for work that is the hook's purpose and has its own time
    /// limit, such as the repo's `check:` at the end of a turn.
    #[must_use]
    pub fn own_timeout(mut self) -> Self {
        self.own_timeout = true;
        self
    }

    /// Run it.
    pub fn run(mut self) -> Outcome {
        if !self.own_timeout {
            let Some(timeout) = bounded(self.timeout) else {
                return Outcome::TimedOut(Duration::ZERO);
            };
            self.timeout = timeout;
        }
        let mut cmd = Command::new(&self.program);
        for k in &self.removed {
            cmd.env_remove(k);
        }
        cmd.args(&self.args)
            .envs(self.envs.iter().map(|(k, v)| (k, v)));
        if let Some(d) = &self.dir {
            cmd.current_dir(d);
        }
        if !self.attached {
            cmd.stdin(if self.input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
            #[cfg(unix)]
            {
                use std::os::unix::process::CommandExt;
                cmd.process_group(0);
            }
        }
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Outcome::NotFound,
            Err(e) => return Outcome::Error(e),
        };
        let writer = child.stdin.take().zip(self.input).map(|(mut s, data)| {
            // Its own thread, so a child that fills its output pipes before
            // reading all its input cannot deadlock the caller.
            thread::spawn(move || {
                let _ = s.write_all(&data);
            })
        });
        let out = Drain::start(child.stdout.take());
        let err = Drain::start(child.stderr.take());
        let group = !self.attached;
        let ended = wait(child, self.timeout, group);
        if let Some(w) = writer {
            // The writer ends when the child closes or exits; never wait on
            // it past the drains' grace.
            drop(w);
        }
        match ended {
            Ok(Some(status)) => {
                let deadline = Instant::now() + DRAIN_GRACE;
                finish(status, &out.take(deadline), &err.take(deadline))
            }
            Ok(None) => Outcome::TimedOut(self.timeout),
            Err(e) => Outcome::Error(e),
        }
    }
}

/// Wait for `child` on its own thread. `Ok(None)` on timeout, after killing
/// the child (its whole group when `group`) and reaping it.
fn wait(child: Child, timeout: Duration, group: bool) -> io::Result<Option<ExitStatus>> {
    let pid = child.id();
    let (tx, rx) = mpsc::channel();
    let mut child = child;
    thread::spawn(move || {
        let _ = tx.send(child.wait());
    });
    match rx.recv_timeout(timeout) {
        Ok(r) => r.map(Some),
        Err(RecvTimeoutError::Timeout) => {
            // The waiting thread has not reaped the child, so its id (and its
            // group's) still names it: no reuse race.
            kill(pid, group);
            let _ = rx.recv();
            Ok(None)
        }
        Err(RecvTimeoutError::Disconnected) => Err(io::Error::other("wait thread ended")),
    }
}

#[cfg(unix)]
fn kill(pid: u32, group: bool) {
    let Some(p) = i32::try_from(pid)
        .ok()
        .and_then(rustix::process::Pid::from_raw)
    else {
        return;
    };
    let sig = rustix::process::Signal::KILL;
    let _ = if group {
        rustix::process::kill_process_group(p, sig)
    } else {
        rustix::process::kill_process(p, sig)
    };
}

#[cfg(not(unix))]
fn kill(_pid: u32, _group: bool) {}

/// A pipe read to its end on its own thread, into a buffer the caller can
/// take at a deadline whether or not the end came.
struct Drain {
    buf: Arc<Mutex<Vec<u8>>>,
    done: mpsc::Receiver<()>,
}

impl Drain {
    fn start<R: Read + Send + 'static>(pipe: Option<R>) -> Drain {
        let buf = Arc::new(Mutex::new(Vec::new()));
        let (tx, done) = mpsc::channel();
        let b = Arc::clone(&buf);
        thread::spawn(move || {
            if let Some(mut p) = pipe {
                let mut chunk = [0u8; 8192];
                loop {
                    match p.read(&mut chunk) {
                        Ok(0) => break,
                        Ok(n) => b
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .extend_from_slice(&chunk[..n]),
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                        // A read error keeps what was read; the exit status
                        // decides the outcome.
                        Err(_) => break,
                    }
                }
            }
            let _ = tx.send(());
        });
        Drain { buf, done }
    }

    /// What was read, once the pipe ended or `deadline` passed.
    fn take(&self, deadline: Instant) -> Vec<u8> {
        let _ = self
            .done
            .recv_timeout(deadline.saturating_duration_since(Instant::now()));
        std::mem::take(
            &mut *self
                .buf
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        )
    }
}

fn finish(status: ExitStatus, stdout: &[u8], stderr: &[u8]) -> Outcome {
    let output = Output {
        code: status.code(),
        stdout: String::from_utf8_lossy(stdout).into_owned(),
        stderr: String::from_utf8_lossy(stderr).into_owned(),
    };
    if status.success() {
        Outcome::Success(output)
    } else {
        Outcome::Failed(output)
    }
}

/// Run `program args...` in `dir` (or the current directory) with stdin
/// closed, collect its output, and kill its process group after `timeout`.
pub fn run<I, S>(program: &str, args: I, dir: Option<&Path>, timeout: Duration) -> Outcome
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    Cmd::new(program).args(args).dir(dir).timeout(timeout).run()
}

/// Run `program args...` with the caller's stdin, stdout and stderr, for
/// commands a person may need to see or answer (a commit whose hooks print,
/// or whose signing asks for a passphrase). The outcome carries no captured
/// output; the program is killed after `timeout`.
pub fn run_attached<I, S>(program: &str, args: I, dir: Option<&Path>, timeout: Duration) -> Outcome
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    Cmd::new(program)
        .args(args)
        .dir(dir)
        .attached()
        .timeout(timeout)
        .run()
}

/// Run `program args...` with extra environment variables and `input` on
/// its stdin, collect its output, and kill its process group after
/// `timeout`.
pub fn run_input<I, S>(
    program: &str,
    args: I,
    dir: Option<&Path>,
    envs: &[(&str, &str)],
    input: &[u8],
    timeout: Duration,
) -> Outcome
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let mut c = Cmd::new(program).args(args).dir(dir).input(input);
    for (k, v) in envs {
        c = c.env(k, v);
    }
    c.timeout(timeout).run()
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: Duration = Duration::from_secs(10);

    #[test]
    fn missing_program_is_not_found() {
        assert!(matches!(
            run("foremain-no-such-program-xyz", ["x"], None, T),
            Outcome::NotFound
        ));
        assert!(matches!(
            run_attached("foremain-no-such-program-xyz", ["x"], None, T),
            Outcome::NotFound
        ));
    }

    #[cfg(unix)]
    #[test]
    fn output_exit_codes_and_input() {
        match run("sh", ["-c", "printf out; printf err >&2; exit 3"], None, T) {
            Outcome::Failed(o) => {
                assert_eq!(o.code, Some(3));
                assert_eq!(o.stdout, "out");
                assert_eq!(o.stderr, "err");
            }
            other => panic!("expected failure, got {other:?}"),
        }
        assert_eq!(
            run("sh", ["-c", "pwd"], Some(Path::new("/")), T)
                .stdout()
                .as_deref(),
            Some("/\n")
        );
        match run_input(
            "sh",
            ["-c", "printf \"$V\"; cat"],
            None,
            &[("V", "v:")],
            b"in",
            T,
        ) {
            Outcome::Success(o) => assert_eq!(o.stdout, "v:in"),
            other => panic!("expected success, got {other:?}"),
        }
        assert!(run_attached("true", [] as [&str; 0], None, T).is_success());
        assert!(matches!(
            run_attached("false", [] as [&str; 0], None, T),
            Outcome::Failed(_)
        ));
    }

    #[cfg(unix)]
    #[test]
    fn large_input_and_output_do_not_deadlock() {
        let big = vec![b'x'; 1 << 20];
        match run_input("cat", [] as [&str; 0], None, &[], &big, T) {
            Outcome::Success(o) => assert_eq!(o.stdout.len(), big.len()),
            other => panic!("expected success, got {other:?}"),
        }
    }

    #[cfg(unix)]
    #[test]
    fn slow_program_times_out() {
        let t = Duration::from_millis(100);
        let start = Instant::now();
        match run("sleep", ["5"], None, t) {
            Outcome::TimedOut(d) => assert_eq!(d, t),
            other => panic!("expected timeout, got {other:?}"),
        }
        assert!(matches!(
            run_attached("sleep", ["5"], None, t),
            Outcome::TimedOut(_)
        ));
        assert!(start.elapsed() < Duration::from_secs(4));
    }

    #[cfg(unix)]
    #[test]
    fn a_grandchild_holding_stdout_does_not_hold_the_caller() {
        // The child exits at once; the background sleep keeps stdout open.
        let start = Instant::now();
        match run("sh", ["-c", "sleep 5 & echo done"], None, T) {
            Outcome::Success(o) => assert_eq!(o.stdout, "done\n"),
            other => panic!("expected success, got {other:?}"),
        }
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "{:?}",
            start.elapsed()
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_timeout_kills_the_whole_group() {
        let pidfile = tempfile::NamedTempFile::new().unwrap();
        let script = format!("sleep 30 & echo $! > '{}'; wait", pidfile.path().display());
        let t = Duration::from_millis(300);
        assert!(matches!(
            run("sh", ["-c", &script], None, t),
            Outcome::TimedOut(_)
        ));
        let pid: i32 = std::fs::read_to_string(pidfile.path())
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let p = rustix::process::Pid::from_raw(pid).unwrap();
        // The orphaned sleep is gone (reparented and reaped) within a second.
        let gone = (0..50).any(|_| {
            let dead = rustix::process::test_kill_process(p).is_err();
            if !dead {
                thread::sleep(Duration::from_millis(20));
            }
            dead
        });
        assert!(gone, "the grandchild sleep {pid} outlived the timeout");
    }

    #[cfg(unix)]
    #[test]
    fn a_fast_child_returns_quickly() {
        // A generous bound that a busy CI host still meets: a median run of
        // `true` well under 100 ms. It catches a wait that hangs or polls on
        // a coarse tick; the precise comparison is the benchmark below.
        let mut ours: Vec<Duration> = (0..21)
            .map(|_| {
                let t = Instant::now();
                assert!(run("true", [] as [&str; 0], None, T).is_success());
                t.elapsed()
            })
            .collect();
        ours.sort();
        assert!(
            ours[10] < Duration::from_millis(100),
            "median {:?}",
            ours[10]
        );
    }

    /// Benchmark, not a pass/fail test on shared hosts: `cargo test -p
    /// foremain-sys -- --ignored fast_child_benchmark`. The old fixed 5 ms
    /// poll added 3.5 to 4.5 ms to a short child; the bound sits below that.
    #[cfg(unix)]
    #[test]
    #[ignore = "timing benchmark; run with --ignored on a quiet host"]
    fn fast_child_benchmark() {
        let mut raw = Vec::new();
        let mut ours = Vec::new();
        for _ in 0..41 {
            let t = Instant::now();
            assert!(Command::new("true").output().unwrap().status.success());
            raw.push(t.elapsed());
            let t = Instant::now();
            assert!(run("true", [] as [&str; 0], None, T).is_success());
            ours.push(t.elapsed());
        }
        raw.sort();
        ours.sort();
        let (raw, ours) = (raw[20], ours[20]);
        assert!(
            ours < raw + Duration::from_micros(2500),
            "median run {ours:?} against plain exec {raw:?}"
        );
    }
}
