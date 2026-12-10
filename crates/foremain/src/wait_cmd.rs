//! `foremain wait`: one way to wait for a change, in the shell, at no token
//! cost (design 25.1, "Scripts wait, models do not").
//!
//! Each kind polls with backoff, prints nothing while the condition holds,
//! and exits on the change with one line: 0 when the awaited state arrived,
//! 1 when it arrived bad (a failed check, a pull request closed unmerged, a
//! failed job), 3 when the time limit passed first, 2 on an error that does
//! not clear (five failed polls in a row) or bad arguments.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use clap::{Arg, ArgMatches, Command};
use foremain_forge::{Check, CheckState, Detected, Op, Pr, PrState, Support};
use regex::Regex;

/// What one poll saw.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Seen {
    /// Not there yet; the text is the state, for the timeout line.
    Pending(String),
    /// The awaited state arrived.
    Done(String),
    /// A final state that is not the one awaited.
    Bad(String),
    /// An error that waiting will not clear (credentials, a missing
    /// program): the wait ends at once with exit 2.
    Broken(String),
}

/// How long to wait between polls: `first`, doubling, at most `cap`.
#[derive(Debug, Clone, Copy)]
pub struct Backoff {
    /// The first interval.
    pub first: Duration,
    /// The longest interval.
    pub cap: Duration,
}

/// Failed polls in a row before the wait gives up with exit 2.
pub const MAX_ERRORS: u32 = 5;

/// The clock the loop runs on; tests pass one that only counts.
pub trait Clock {
    /// Time since the wait began.
    fn elapsed(&self) -> Duration;
    /// Sleep for `d`.
    fn sleep(&mut self, d: Duration);
}

pub(crate) struct Real(pub(crate) Instant);

impl Clock for Real {
    fn elapsed(&self) -> Duration {
        self.0.elapsed()
    }
    fn sleep(&mut self, d: Duration) {
        std::thread::sleep(d);
    }
}

/// How a wait ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum End {
    /// Exit 0 with this line.
    Done(String),
    /// Exit 1 with this line.
    Bad(String),
    /// Exit 3: the limit passed; the last state seen.
    TimedOut(String),
    /// Exit 2: polling kept failing; the last error.
    Failed(String),
}

impl End {
    /// The exit code.
    pub fn code(&self) -> u8 {
        match self {
            End::Done(_) => 0,
            End::Bad(_) => 1,
            End::Failed(_) => 2,
            End::TimedOut(_) => 3,
        }
    }
}

/// Poll `probe` until it reports a final state, `limit` passes, or it fails
/// [`MAX_ERRORS`] times in a row. The first poll is immediate.
pub fn poll(
    probe: &mut dyn FnMut() -> Result<Seen, String>,
    every: Backoff,
    limit: Duration,
    clock: &mut dyn Clock,
) -> End {
    let mut gap = every.first;
    let mut errors = 0;
    let mut last: String;
    loop {
        match probe() {
            Ok(Seen::Done(s)) => return End::Done(s),
            Ok(Seen::Bad(s)) => return End::Bad(s),
            Ok(Seen::Broken(e)) => return End::Failed(e),
            Ok(Seen::Pending(s)) => {
                errors = 0;
                last = s;
            }
            Err(e) => {
                errors += 1;
                if errors >= MAX_ERRORS {
                    return End::Failed(e);
                }
                last = format!("last poll failed: {e}");
            }
        }
        let left = limit.saturating_sub(clock.elapsed());
        if left.is_zero() {
            return End::TimedOut(last);
        }
        clock.sleep(gap.min(left));
        gap = (gap * 2).min(every.cap);
    }
}

/// The checks of a pull request's head: done when the required ones passed
/// (every reported one when the base requires none), bad when one failed.
pub fn checks_seen(pr: &Pr, checks: &[Check]) -> Seen {
    let what = format!("pr #{} checks", pr.number);
    match pr.state {
        PrState::Merged => return Seen::Done(format!("{what}: merged")),
        PrState::Closed => return Seen::Bad(format!("{what}: closed without merging")),
        PrState::Open => {}
    }
    let sha = pr.head_sha.as_deref().map_or("?", foremain_forge::short);
    let any_required = checks.iter().any(|c| c.required);
    let set: Vec<&Check> = checks
        .iter()
        .filter(|c| c.required || !any_required)
        .collect();
    if set.is_empty() {
        return Seen::Pending(format!("{what}: none reported yet on {sha}"));
    }
    let failed: Vec<&str> = set
        .iter()
        .filter(|c| {
            matches!(c.state, CheckState::Failure | CheckState::Error)
                || (c.required
                    && (c.state == CheckState::Skipped
                        || (c.state == CheckState::Success && !c.source.trusted())))
        })
        .map(|c| c.name.as_str())
        .collect();
    if !failed.is_empty() {
        return Seen::Bad(format!("{what}: FAIL on {sha}: {}", failed.join(", ")));
    }
    let open = set
        .iter()
        .filter(|c| matches!(c.state, CheckState::Pending | CheckState::Missing))
        .count();
    let kind = if any_required { "required" } else { "reported" };
    if open == 0 {
        Seen::Done(format!(
            "{what}: PASS on {sha} ({n} of {n} {kind})",
            n = set.len()
        ))
    } else {
        Seen::Pending(format!(
            "{what}: {} of {} {kind} done on {sha}",
            set.len() - open,
            set.len()
        ))
    }
}

/// A pull request's state: done when merged, bad when closed unmerged.
pub fn merged_seen(pr: &Pr) -> Seen {
    let what = format!("pr #{}", pr.number);
    match pr.state {
        PrState::Merged => Seen::Done(match pr.merge_commit.as_deref() {
            Some(c) => format!("{what}: merged as {}", foremain_forge::short(c)),
            None => format!("{what}: merged"),
        }),
        PrState::Closed => Seen::Bad(format!("{what}: closed without merging")),
        PrState::Open => Seen::Pending(format!("{what}: open")),
    }
}

/// A job folder: done when its `result.json` says it passed, bad when it
/// failed; pending with no result.
pub fn job_seen(dir: &Path, name: &str) -> Seen {
    if !dir.is_dir() {
        return Seen::Pending(format!("job {name}: no folder {} yet", dir.display()));
    }
    let (state, step, why) = crate::review::collect::job_summary(dir);
    let tail = |s: &str| {
        let mut out = String::new();
        if !step.is_empty() {
            out.push_str(&format!(" at step {step}"));
        }
        if !why.is_empty() {
            out.push_str(&format!(": {why}"));
        }
        format!("job {name}: {s}{out}")
    };
    match state.as_str() {
        "pass" => Seen::Done(tail("pass")),
        "no result" => Seen::Pending(tail("running")),
        _ => Seen::Bad(tail(&state)),
    }
}

/// A file: done when it exists and is not empty, or, with `pattern`, when a
/// line matches it (the last matching line is shown).
pub fn file_seen(path: &Path, pattern: Option<&Regex>) -> Seen {
    let shown = path.display();
    let Ok(bytes) = std::fs::read(path) else {
        return Seen::Pending(format!("file {shown}: absent"));
    };
    if bytes.is_empty() {
        return Seen::Pending(format!("file {shown}: empty"));
    }
    let Some(re) = pattern else {
        return Seen::Done(format!("file {shown}: {} bytes", bytes.len()));
    };
    let text = String::from_utf8_lossy(&bytes);
    match text.lines().rev().find(|l| re.is_match(l)) {
        Some(l) => Seen::Done(format!("file {shown}: {}", clip(l.trim(), 300))),
        None => Seen::Pending(format!("file {shown}: no line matches {}", re.as_str())),
    }
}

pub(crate) fn clip(s: &str, n: usize) -> String {
    let one: String = s
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if one.chars().count() <= n {
        one
    } else {
        format!("{}…", one.chars().take(n).collect::<String>())
    }
}

/// Whether a bus event is from `from`: a session id prefix (at least four
/// characters), or exactly its agent, owner or track.
pub fn bus_from(ev: &foremain_core::bus::Event, from: &str) -> bool {
    (from.len() >= 4 && ev.session_id.starts_with(from))
        || ev.agent == from
        || ev.owner == from
        || ev.track == from
}

pub(crate) fn s<'a>(m: &'a ArgMatches, k: &str) -> Option<&'a str> {
    m.try_get_one::<String>(k)
        .ok()
        .flatten()
        .map(String::as_str)
}

fn limit_arg() -> Arg {
    Arg::new("timeout")
        .long("timeout")
        .value_name("DURATION")
        .default_value("60m")
        .help("Give up after this long and exit 3 (90s, 25m, 2h)")
}

/// `foremain wait`.
pub fn command() -> Command {
    Command::new("wait")
        .about("Wait in the shell for a change, then print one line (no model turn polls)")
        .long_about(
            "Wait in the shell for a change, then print one line. Run it as a background \
             command: the harness wakes the session once, with the result.\n\n\
             Exit 0: the awaited state arrived. 1: a final state that is not it (a failed \
             check, a pull request closed unmerged, a failed job). 3: --timeout passed first. \
             2: bad arguments, or five polls in a row failed.",
        )
        .subcommand_required(true)
        .arg_required_else_help(true)
        .subcommand(
            Command::new("pr")
                .about("A pull request's checks pass, or it merges")
                .arg(Arg::new("pr").required(true).value_name("NUMBER|BRANCH"))
                .arg(
                    Arg::new("until")
                        .required(true)
                        .value_parser(["checks", "merged"])
                        .help("checks: the required checks on its head pass; merged: it merges"),
                )
                .arg(
                    Arg::new("remote")
                        .long("remote")
                        .value_name("NAME")
                        .help("The remote whose forge to ask [default: the first]"),
                )
                .arg(
                    Arg::new("repo")
                        .long("repo")
                        .value_name("OWNER/NAME")
                        .help("A GitHub repository, in place of the remote's forge [default: $GH_REPO]"),
                )
                .arg(limit_arg()),
        )
        .subcommand(
            Command::new("job")
                .about("A job folder gets its result.json")
                .arg(Arg::new("name").required(true).value_name("NAME"))
                .arg(
                    Arg::new("dir")
                        .long("dir")
                        .value_name("DIR")
                        .help("Folder of job folders [default: $FOREMAIN_JOBS_DIR, else ~/state/jobs]"),
                )
                .arg(limit_arg()),
        )
        .subcommand(
            Command::new("bus")
                .about("A bus message arrives from a session, agent, owner or track")
                .arg(
                    Arg::new("from")
                        .long("from")
                        .required(true)
                        .value_name("SESSION|NAME")
                        .help("A session id prefix (4+ characters), or an agent, owner or track name"),
                )
                .arg(Arg::new("topic").long("topic").help("Only messages with this topic"))
                .arg(
                    Arg::new("since")
                        .long("since")
                        .value_name("DURATION")
                        .help("Also count messages written this long before the wait began [default: only new ones]"),
                )
                .arg(Arg::new("bus").long("bus").value_name("NAME").help("Bus name [default: this directory's]"))
                .arg(limit_arg()),
        )
        .subcommand(
            Command::new("file")
                .about("A file appears and is not empty, or a line of it matches")
                .arg(Arg::new("path").required(true).value_name("PATH"))
                .arg(
                    Arg::new("match")
                        .long("match")
                        .value_name("REGEX")
                        .help("Wait for a line matching this (Rust regex syntax)"),
                )
                .arg(limit_arg()),
        )
}

fn usage_error(err: &mut dyn std::io::Write, verb: &str, msg: &str) -> u8 {
    crate::say!(err, "foremain wait {verb}: {msg}");
    2
}

/// Run `foremain wait ...`.
pub fn run(m: &ArgMatches, sys: &crate::repo::Ctx, io: &mut crate::repo::Io<'_>) -> u8 {
    let Some((verb, vm)) = m.subcommand() else {
        return 2;
    };
    let Some(limit) = s(vm, "timeout")
        .and_then(foremain_core::inchworm_gate::parse_duration)
        .map(Duration::from_secs)
    else {
        return usage_error(
            io.err,
            verb,
            "--timeout takes a duration such as 90s, 25m or 2h",
        );
    };
    let quick = Backoff {
        first: Duration::from_secs(2),
        cap: Duration::from_secs(30),
    };
    let (mut probe, every): (Box<dyn FnMut() -> Result<Seen, String>>, Backoff) = match verb {
        "pr" => match pr_probe(vm, sys, io.err) {
            Ok(p) => (
                p,
                Backoff {
                    first: Duration::from_secs(20),
                    cap: Duration::from_secs(120),
                },
            ),
            Err(c) => return c,
        },
        "job" => {
            let name = s(vm, "name").unwrap_or_default().to_owned();
            let root =
                match s(vm, "dir").map_or_else(|| jobs_dir(&sys.vars), |d| Ok(PathBuf::from(d))) {
                    Ok(r) => r,
                    Err(e) => return usage_error(io.err, verb, &e),
                };
            let dir = root.join(&name);
            (Box::new(move || Ok(job_seen(&dir, &name))), quick)
        }
        "file" => {
            let path = PathBuf::from(s(vm, "path").unwrap_or_default());
            let re = match s(vm, "match").map(Regex::new).transpose() {
                Ok(r) => r,
                Err(e) => return usage_error(io.err, verb, &format!("--match: {e}")),
            };
            (Box::new(move || Ok(file_seen(&path, re.as_ref()))), quick)
        }
        "bus" => match bus_probe(vm) {
            Ok(p) => (p, quick),
            Err(e) => return usage_error(io.err, verb, &e),
        },
        _ => return 2,
    };
    let end = poll(&mut probe, every, limit, &mut Real(Instant::now()));
    match &end {
        End::Done(l) | End::Bad(l) => crate::say!(io.out, "{l}"),
        End::TimedOut(l) => crate::say!(
            io.out,
            "timed out after {}: {l}",
            s(vm, "timeout").unwrap_or_default()
        ),
        End::Failed(e) => crate::say!(io.err, "foremain wait {verb}: {e}"),
    }
    end.code()
}

/// `FOREMAIN_JOBS_DIR`, else `~/state/jobs`; an error when neither is set
/// and HOME is not an absolute path.
fn jobs_dir(vars: &foremain_sys::ctx::Vars) -> Result<PathBuf, String> {
    if let Some(d) = vars.get("FOREMAIN_JOBS_DIR") {
        return Ok(PathBuf::from(d));
    }
    vars.paths()
        .home()
        .map(|h| h.join("state/jobs"))
        .ok_or_else(|| {
            "no jobs folder: HOME is not an absolute path\nfix: set HOME or FOREMAIN_JOBS_DIR, or pass --dir".to_owned()
        })
}

pub(crate) type Probe = Box<dyn FnMut() -> Result<Seen, String>>;

/// The forge for `--remote` (else the first remote), or the GitHub
/// repository `--repo` or `GH_REPO` names, as in `closeout check`.
pub(crate) fn detect_in(
    m: &ArgMatches,
    verb: &str,
    ctx: &crate::repo::Ctx,
    err: &mut dyn std::io::Write,
) -> Result<Detected, u8> {
    detect_at(m, verb, &ctx.cwd, &ctx.vars, err)
}

fn detect_at(
    m: &ArgMatches,
    verb: &str,
    dir: &Path,
    vars: &foremain_sys::ctx::Vars,
    err: &mut dyn std::io::Write,
) -> Result<Detected, u8> {
    let repo = crate::tools::common::Repo::here_in(verb, dir, err)?;
    let fail = |err: &mut dyn std::io::Write, msg: &str| {
        crate::say!(err, "foremain {verb}: {msg}");
        2
    };
    let remote = match s(m, "remote") {
        Some(r) => r.to_owned(),
        None => match repo.remotes().into_iter().next() {
            Some(r) => r,
            None => return Err(fail(err, "no remote: a forge is found through one")),
        },
    };
    // --repo and GH_REPO name a GitHub repository, as in `closeout check`.
    let named = s(m, "repo")
        .map(str::to_owned)
        .or_else(|| vars.get("GH_REPO").map(str::to_owned));
    crate::forge_cmd::detect_with(&repo.main, &remote, &repo.config, named.as_deref(), vars)
        .map_err(|e| fail(err, &e.to_string()))
}

fn pr_probe(
    m: &ArgMatches,
    sys: &crate::repo::Ctx,
    err: &mut dyn std::io::Write,
) -> Result<Probe, u8> {
    let d = detect_in(m, "wait pr", sys, err)?;
    let which = s(m, "pr").unwrap_or_default().to_owned();
    let checks = s(m, "until") == Some("checks");
    let protected = d.forge.support(Op::ProtectionGet) == Support::Full;
    // A branch names its open pull request once; after that the number is
    // asked for, so the wait still sees it merge or close.
    let mut number: Option<u64> = None;
    Ok(Box::new(move || {
        let pr = match number {
            Some(n) => d.forge.pr_get(n),
            None => crate::forge_cmd::find_pr(&d, &which),
        };
        let pr = match pr {
            Ok(p) => p,
            Err(e) => return forge_error(&e),
        };
        if pr.number != 0 {
            number = Some(pr.number);
        }
        if !checks || pr.state != PrState::Open {
            return Ok(if checks {
                checks_seen(&pr, &[])
            } else {
                merged_seen(&pr)
            });
        }
        let Some(sha) = pr.head_sha.as_deref() else {
            return Err("the forge reported no head commit".into());
        };
        match d
            .forge
            .checks_list(sha, protected.then_some(pr.base.as_str()))
        {
            Ok(list) => Ok(checks_seen(&pr, &list)),
            Err(e) => forge_error(&e),
        }
    }))
}

/// A forge error: refused credentials, a missing `gh` or an operation the
/// forge does not do end the wait; a rate limit or anything else is polled
/// again.
pub(crate) fn forge_error(e: &foremain_forge::ForgeError) -> Result<Seen, String> {
    use foremain_forge::ErrorKind;
    let text = e.to_string();
    let lasting = matches!(
        e.kind,
        ErrorKind::Auth | ErrorKind::NotInstalled | ErrorKind::Unsupported
    ) && !text.to_ascii_lowercase().contains("rate limit");
    if lasting {
        Ok(Seen::Broken(text))
    } else {
        Err(text)
    }
}

pub(crate) fn now_secs() -> i64 {
    foremain_sys::clock::unix_secs()
}

fn bus_probe(m: &ArgMatches) -> Result<Probe, String> {
    let env = foremain_bus::Env::from_process();
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let o = foremain_bus::ops::open(&env, &cwd, s(m, "bus")).map_err(|e| format!("{e:#}"))?;
    let from = s(m, "from").unwrap_or_default().to_owned();
    let topic = s(m, "topic").map(str::to_owned);
    let since = match s(m, "since") {
        None => None,
        Some(d) => Some(
            foremain_core::inchworm_gate::parse_duration(d)
                .ok_or("--since takes a duration such as 10m")?,
        ),
    };
    // Where each namespace is read from: its end when the wait began, or its
    // start when --since asks for recent messages (filtered by time below).
    let mut at: HashMap<String, u64> = HashMap::new();
    let cutoff = since.map(|d| now_secs() - i64::try_from(d).unwrap_or(i64::MAX));
    if cutoff.is_none() {
        for ns in o.bus.namespaces().map_err(|e| format!("{e:#}"))? {
            let (_, end) = o.bus.read(&ns, u64::MAX).map_err(|e| format!("{e:#}"))?;
            at.insert(ns, end);
        }
    }
    let bus = o.bus;
    Ok(Box::new(move || {
        for ns in bus.namespaces().map_err(|e| format!("{e:#}"))? {
            let start = at.get(&ns).copied().unwrap_or(0);
            let (recs, end) = bus.read(&ns, start).map_err(|e| format!("{e:#}"))?;
            at.insert(ns.clone(), end);
            let hit = recs.into_iter().find(|r| {
                let ev = &r.event;
                bus_from(ev, &from)
                    && topic.as_deref().is_none_or(|t| ev.effective_topic() == t)
                    && cutoff.is_none_or(|c| {
                        foremain_core::time::parse_utc_seconds(&ev.ts).is_some_and(|t| t >= c)
                    })
            });
            if let Some(r) = hit {
                let ev = r.event;
                let who = if ev.agent.is_empty() {
                    ev.session_id.chars().take(8).collect()
                } else {
                    ev.agent.clone()
                };
                return Ok(Seen::Done(format!(
                    "{}\nbus {ns}: {} {who} [{}] {}",
                    foremain_bus::ops::FRAMING,
                    ev.ts,
                    ev.effective_topic(),
                    clip(&ev.msg, 600)
                )));
            }
        }
        Ok(Seen::Pending(format!("bus: nothing from {from} yet")))
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use foremain_forge::Source;

    struct Fake(Duration);
    impl Clock for Fake {
        fn elapsed(&self) -> Duration {
            self.0
        }
        fn sleep(&mut self, d: Duration) {
            self.0 += d;
        }
    }

    fn pr(state: PrState) -> Pr {
        Pr {
            number: 7,
            title: "t".into(),
            state,
            head: "track/x".into(),
            head_sha: Some("0123456789abcdef".into()),
            base: "main".into(),
            url: None,
            author: None,
            mergeable: None,
            merge_commit: Some("fedcba9876543210".into()),
        }
    }

    fn check(name: &str, state: CheckState, required: bool) -> Check {
        Check {
            name: name.into(),
            state,
            required,
            source: Source::Forge,
        }
    }

    struct Rec<'a>(&'a mut Fake, &'a mut Vec<u64>);
    impl Clock for Rec<'_> {
        fn elapsed(&self) -> Duration {
            self.0.elapsed()
        }
        fn sleep(&mut self, d: Duration) {
            self.1.push(d.as_secs());
            self.0.sleep(d);
        }
    }

    const EVERY: Backoff = Backoff {
        first: Duration::from_secs(2),
        cap: Duration::from_secs(30),
    };

    #[test]
    fn the_first_poll_is_immediate_and_the_gaps_double_to_the_cap() {
        let mut gaps = Vec::new();
        let mut clock = Fake(Duration::ZERO);
        let mut n = 0;
        let mut probe = || {
            n += 1;
            Ok(if n == 7 {
                Seen::Done("ok".into())
            } else {
                Seen::Pending("p".into())
            })
        };
        let end = poll(
            &mut probe,
            EVERY,
            Duration::from_secs(3600),
            &mut Rec(&mut clock, &mut gaps),
        );
        assert_eq!(end, End::Done("ok".into()));
        assert_eq!(gaps, [2, 4, 8, 16, 30, 30]);
    }

    #[test]
    fn the_limit_ends_the_wait_with_the_last_state_and_exit_3() {
        let mut probe = || Ok(Seen::Pending("2 of 5 done".into()));
        let end = poll(
            &mut probe,
            EVERY,
            Duration::from_secs(45),
            &mut Fake(Duration::ZERO),
        );
        assert_eq!(end, End::TimedOut("2 of 5 done".into()));
        assert_eq!(end.code(), 3);
    }

    #[test]
    fn errors_are_retried_and_only_five_in_a_row_end_it() {
        let mut n = 0;
        let mut flaky = || {
            n += 1;
            if n % 2 == 0 {
                Ok(Seen::Pending("p".into()))
            } else if n < 9 {
                Err("network".into())
            } else {
                Ok(Seen::Bad("closed".into()))
            }
        };
        let end = poll(
            &mut flaky,
            EVERY,
            Duration::from_secs(3600),
            &mut Fake(Duration::ZERO),
        );
        assert_eq!(end, End::Bad("closed".into()));
        let mut broken = || Err::<Seen, _>("no gh".to_string());
        let end = poll(
            &mut broken,
            EVERY,
            Duration::from_secs(3600),
            &mut Fake(Duration::ZERO),
        );
        assert_eq!(end, End::Failed("no gh".into()));
        assert_eq!(end.code(), 2);
        let mut polls = 0;
        let mut denied = || {
            polls += 1;
            Ok(Seen::Broken("HTTP 403".into()))
        };
        let end = poll(
            &mut denied,
            EVERY,
            Duration::from_secs(3600),
            &mut Fake(Duration::ZERO),
        );
        assert_eq!((end, polls), (End::Failed("HTTP 403".into()), 1));
    }

    #[test]
    fn refused_credentials_end_the_wait_and_a_rate_limit_does_not() {
        use foremain_forge::{ErrorKind, ForgeError};
        let auth = ForgeError::new(
            ErrorKind::Auth,
            "gh api failed",
            "HTTP 403: not accessible",
            "gh auth status",
        );
        assert!(matches!(forge_error(&auth), Ok(Seen::Broken(_))));
        let limit = ForgeError::new(
            ErrorKind::Auth,
            "gh api failed",
            "HTTP 403: API rate limit exceeded",
            "wait",
        );
        assert!(forge_error(&limit).is_err());
        let net = ForgeError::new(ErrorKind::Failed, "gh api failed", "timeout", "re-run");
        assert!(forge_error(&net).is_err());
    }

    #[test]
    fn checks_wait_on_the_required_ones_and_name_a_failure() {
        let open = pr(PrState::Open);
        assert!(matches!(checks_seen(&open, &[]), Seen::Pending(_)));
        let pending = [
            check("test", CheckState::Success, true),
            check("lint", CheckState::Missing, true),
            check("extra", CheckState::Failure, false),
        ];
        assert_eq!(
            checks_seen(&open, &pending),
            Seen::Pending("pr #7 checks: 1 of 2 required done on 0123456789ab".into())
        );
        let passed = [
            check("test", CheckState::Success, true),
            check("lint", CheckState::Success, true),
            check("extra", CheckState::Failure, false),
        ];
        assert_eq!(
            checks_seen(&open, &passed),
            Seen::Done("pr #7 checks: PASS on 0123456789ab (2 of 2 required)".into())
        );
        let failed = [
            check("test", CheckState::Error, true),
            check("lint", CheckState::Pending, true),
        ];
        assert_eq!(
            checks_seen(&open, &failed),
            Seen::Bad("pr #7 checks: FAIL on 0123456789ab: test".into())
        );
    }

    #[test]
    fn with_nothing_required_every_reported_check_counts() {
        let open = pr(PrState::Open);
        let running = [
            check("a", CheckState::Success, false),
            check("b", CheckState::Pending, false),
        ];
        assert!(matches!(checks_seen(&open, &running), Seen::Pending(_)));
        let done = [
            check("a", CheckState::Success, false),
            check("b", CheckState::Skipped, false),
        ];
        assert_eq!(
            checks_seen(&open, &done),
            Seen::Done("pr #7 checks: PASS on 0123456789ab (2 of 2 reported)".into())
        );
    }

    #[test]
    fn a_skipped_or_unverified_required_check_is_bad() {
        let open = pr(PrState::Open);
        let skipped = [check("test", CheckState::Skipped, true)];
        assert!(matches!(checks_seen(&open, &skipped), Seen::Bad(_)));
        let mut unverified = check("test", CheckState::Success, true);
        unverified.source = Source::UnverifiedNote;
        assert!(matches!(checks_seen(&open, &[unverified]), Seen::Bad(_)));
    }

    #[test]
    fn merged_and_closed_end_both_kinds_of_pr_wait() {
        assert_eq!(
            merged_seen(&pr(PrState::Merged)),
            Seen::Done("pr #7: merged as fedcba987654".into())
        );
        assert!(matches!(merged_seen(&pr(PrState::Closed)), Seen::Bad(_)));
        assert!(matches!(merged_seen(&pr(PrState::Open)), Seen::Pending(_)));
        assert!(matches!(
            checks_seen(&pr(PrState::Merged), &[]),
            Seen::Done(_)
        ));
        assert!(matches!(
            checks_seen(&pr(PrState::Closed), &[]),
            Seen::Bad(_)
        ));
    }

    #[test]
    fn a_file_waits_for_content_or_a_matching_line() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("out.log");
        assert!(matches!(file_seen(&p, None), Seen::Pending(_)));
        std::fs::write(&p, "").unwrap();
        assert!(matches!(file_seen(&p, None), Seen::Pending(_)));
        std::fs::write(&p, "compiling\n").unwrap();
        assert!(matches!(file_seen(&p, None), Seen::Done(_)));
        let re = Regex::new(r"^test result|panicked").unwrap();
        assert!(matches!(file_seen(&p, Some(&re)), Seen::Pending(_)));
        std::fs::write(&p, "compiling\ntest result: ok. 3 passed\n").unwrap();
        match file_seen(&p, Some(&re)) {
            Seen::Done(l) => assert!(l.ends_with("test result: ok. 3 passed"), "{l}"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_job_is_pending_until_its_result_says_pass_or_fail() {
        let d = tempfile::tempdir().unwrap();
        let j = d.path().join("build-1");
        assert!(matches!(job_seen(&j, "build-1"), Seen::Pending(_)));
        std::fs::create_dir_all(&j).unwrap();
        std::fs::write(j.join("run.log"), "step build\n").unwrap();
        assert!(matches!(job_seen(&j, "build-1"), Seen::Pending(_)));
        std::fs::write(
            j.join("result.json"),
            r#"{"ok":false,"steps":[{"step":"build","ok":true},{"step":"test","ok":false,"why":"2 failed"}]}"#,
        )
        .unwrap();
        assert_eq!(
            job_seen(&j, "build-1"),
            Seen::Bad("job build-1: fail at step test: 2 failed".into())
        );
        std::fs::write(j.join("result.json"), r#"{"ok":true}"#).unwrap();
        assert_eq!(
            job_seen(&j, "build-1"),
            Seen::Done("job build-1: pass".into())
        );
    }

    #[test]
    fn a_bus_sender_is_a_session_prefix_or_an_exact_name() {
        let ev = foremain_core::bus::Event {
            session_id: "97d849b2-aaaa".into(),
            agent: "coordinator".into(),
            owner: "o".into(),
            track: "foremain-wait".into(),
            ..Default::default()
        };
        assert!(bus_from(&ev, "97d849b2"));
        assert!(bus_from(&ev, "coordinator"));
        assert!(bus_from(&ev, "foremain-wait"));
        assert!(
            !bus_from(&ev, "97d"),
            "a prefix under four characters matches nothing"
        );
        assert!(!bus_from(&ev, "coord"));
    }
}
