//! Run the user's own `git` and `gh` with explicit timeouts.
//!
//! foremAIn never uses a library git implementation, so the user's config,
//! signing and hooks apply. A timeout or an error is never a pass: every
//! result says which of the outcomes happened (design 7.1).

use std::ffi::OsStr;
use std::io::{self, Read};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// How a command run ended.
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

/// Run `program args...` in `dir` (or the current directory), with stdin
/// closed, and kill it after `timeout`.
pub fn run<I, S>(program: &str, args: I, dir: Option<&Path>, timeout: Duration) -> Outcome
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(d) = dir {
        cmd.current_dir(d);
    }
    let child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Outcome::NotFound,
        Err(e) => return Outcome::Error(e),
    };
    wait_with_timeout(child, timeout)
}

fn drain<R: Read + Send + 'static>(pipe: Option<R>) -> thread::JoinHandle<Vec<u8>> {
    thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut p) = pipe {
            // A read error leaves what was read so far; the exit status still decides.
            let _ = p.read_to_end(&mut buf);
        }
        buf
    })
}

fn wait_with_timeout(mut child: Child, timeout: Duration) -> Outcome {
    let out = drain(child.stdout.take());
    let err = drain(child.stderr.take());
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if start.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Outcome::TimedOut(timeout);
            }
            Ok(None) => thread::sleep(Duration::from_millis(5)),
            Err(e) => return Outcome::Error(e),
        }
    };
    let output = Output {
        code: status.code(),
        stdout: String::from_utf8_lossy(&out.join().unwrap_or_default()).into_owned(),
        stderr: String::from_utf8_lossy(&err.join().unwrap_or_default()).into_owned(),
    };
    if status.success() {
        Outcome::Success(output)
    } else {
        Outcome::Failed(output)
    }
}

/// Run `program args...` in `dir` with the caller's stdin, stdout and stderr,
/// for commands a person may need to see or answer (a commit whose hooks
/// print, or whose signing asks for a passphrase). The outcome carries no
/// captured output; the program is killed after `timeout`.
pub fn run_attached<I, S>(program: &str, args: I, dir: Option<&Path>, timeout: Duration) -> Outcome
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let mut cmd = Command::new(program);
    cmd.args(args);
    if let Some(d) = dir {
        cmd.current_dir(d);
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Outcome::NotFound,
        Err(e) => return Outcome::Error(e),
    };
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if start.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Outcome::TimedOut(timeout);
            }
            Ok(None) => thread::sleep(Duration::from_millis(20)),
            Err(e) => return Outcome::Error(e),
        }
    };
    let output = Output {
        code: status.code(),
        stdout: String::new(),
        stderr: String::new(),
    };
    if status.success() {
        Outcome::Success(output)
    } else {
        Outcome::Failed(output)
    }
}

/// Run `program args...` in `dir` with `input` written to its standard
/// input (for example a message for `ssh-keygen -Y sign`), and kill it
/// after `timeout`. `envs` are added to the inherited environment.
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
    use std::io::Write as _;
    let mut cmd = Command::new(program);
    cmd.args(args)
        .envs(envs.iter().copied())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(d) = dir {
        cmd.current_dir(d);
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Outcome::NotFound,
        Err(e) => return Outcome::Error(e),
    };
    let stdin = child.stdin.take();
    let data = input.to_vec();
    // Written from a thread so a child that fills its output pipes before
    // reading all of its input cannot deadlock us.
    let writer = thread::spawn(move || {
        if let Some(mut s) = stdin {
            let _ = s.write_all(&data);
        }
    });
    let outcome = wait_with_timeout(child, timeout);
    let _ = writer.join();
    outcome
}

/// Run `git args...`.
pub fn git<I, S>(args: I, dir: Option<&Path>, timeout: Duration) -> Outcome
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    run("git", args, dir, timeout)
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
    }

    #[test]
    fn git_version_succeeds() {
        match git(["--version"], None, T) {
            Outcome::Success(o) => assert!(o.stdout.starts_with("git version ")),
            other => panic!("expected success, got {other:?}"),
        }
    }

    #[test]
    fn non_zero_exit_is_failed_with_stderr() {
        let dir = tempfile::tempdir().unwrap();
        match git(["rev-parse", "HEAD"], Some(dir.path()), T) {
            Outcome::Failed(o) => {
                assert_ne!(o.code, Some(0));
                assert_ne!(o.stderr, "");
            }
            other => panic!("expected failure, got {other:?}"),
        }
    }

    #[test]
    fn attached_run_reports_exit_status() {
        let dir = tempfile::tempdir().unwrap();
        assert!(matches!(
            run_attached("git", ["--version"], None, T),
            Outcome::Success(_)
        ));
        assert!(matches!(
            run_attached(
                "git",
                ["rev-parse", "--verify", "--quiet", "HEAD"],
                Some(dir.path()),
                T
            ),
            Outcome::Failed(_)
        ));
        assert!(matches!(
            run_attached("foremain-no-such-program-xyz", ["x"], None, T),
            Outcome::NotFound
        ));
    }

    #[test]
    fn input_reaches_the_program() {
        let dir = tempfile::tempdir().unwrap();
        match run_input(
            "git",
            ["hash-object", "--stdin"],
            Some(dir.path()),
            &[],
            b"hello\n",
            T,
        ) {
            Outcome::Success(o) => {
                assert_eq!(o.stdout.trim(), "ce013625030ba8dba906f756967f9e9ca394464a");
            }
            other => panic!("expected success, got {other:?}"),
        }
    }

    #[cfg(unix)]
    #[test]
    fn slow_program_times_out() {
        let t = Duration::from_millis(100);
        match run("sleep", ["5"], None, t) {
            Outcome::TimedOut(d) => assert_eq!(d, t),
            other => panic!("expected timeout, got {other:?}"),
        }
    }
}
