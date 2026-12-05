//! The inchworm gate for long runs (design 38): before a job expected to run
//! longer than 30 minutes takes a slot, decide in seconds from local records
//! whether it may run.
//!
//! 1. **Approved?** An approval names the job's commits, or earlier commits
//!    whose diff to them touches none of the approval's paths, and the class
//!    has not failed since.
//! 2. **Should it be approved?** The class never failed and passed on a
//!    recent ancestor; or every failure since its last pass has a fix in the
//!    job's commits and a passing probe of the failing step. Writes the
//!    approval.
//! 3. **Assess piece by piece.** Otherwise the job is held, with what each
//!    unsolved failure needs: a fix, or a passing probe.
//! 4. **Pre-run fixes** follow from a failed probe; the runner and the lanes
//!    handle them, and step 2 approves once the probe passes.
//!
//! Pure: the caller reads the records and passes them in, and answers git
//! questions through [`Git`]. Record formats are the ones a job runner's
//! relay writes (design 38.3); `failures.tsv` is [`crate::resubmit`]'s ledger.

use std::sync::LazyLock;

use regex::Regex;

use crate::resubmit::FailedJob;

/// Jobs expected to run longer than this many seconds are gated.
pub const LONG_AFTER_SECS: u64 = 30 * 60;

/// How many commits behind the job a never-failed class's last pass may be.
pub const MAX_BEHIND: u64 = 20;

/// How many of a class's latest runs give its median length.
pub const MEDIAN_OF: usize = 5;

/// One line of `runs.tsv`: a finished job, passed or failed.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Run {
    /// When it ended (RFC 3339).
    pub end: String,
    /// The job's name.
    pub name: String,
    /// Its class ([`class_of`]).
    pub class: String,
    /// Its script's key.
    pub key: String,
    /// The commits it checked out.
    pub commits: Vec<String>,
    /// Its exit status; `0` is a pass.
    pub exit: String,
    /// How long it ran, in seconds.
    pub secs: Option<u64>,
}

impl Run {
    /// True when it exited 0.
    pub fn passed(&self) -> bool {
        self.exit == "0"
    }
}

/// One line of `fixes.tsv`: a failure fingerprint and what solves it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Fix {
    /// When it was recorded (RFC 3339).
    pub time: String,
    /// The failure fingerprint, or one of its line fingerprints.
    pub fingerprint: String,
    /// The class it was seen in.
    pub class: String,
    /// The step that failed.
    pub step: String,
    /// The commit that fixes it.
    pub fix: String,
    /// The class of the probe job that runs only that step.
    pub probe_class: String,
    /// Globs of the paths the step depends on.
    pub paths: Vec<String>,
    /// Who recorded it.
    pub by: String,
}

/// An approval file: `approvals/<class>/<commits joined by +>`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Approval {
    /// The job class.
    pub class: String,
    /// The commits approved.
    pub commits: Vec<String>,
    /// When (RFC 3339).
    pub approved: String,
    /// `step2` or `override`.
    pub by: String,
    /// The probe runs relied on: `<job> <commits>`.
    pub probes: Vec<String>,
    /// Globs of the paths the approval depends on.
    pub paths: Vec<String>,
}

/// Every record the gate reads.
#[derive(Debug, Clone, Default)]
pub struct Records {
    /// `failures.tsv`.
    pub failures: Vec<FailedJob>,
    /// `runs.tsv`.
    pub runs: Vec<Run>,
    /// `fixes.tsv`.
    pub fixes: Vec<Fix>,
    /// The class's approvals, each with its file name.
    pub approvals: Vec<(String, Approval)>,
}

/// The git questions the gate asks, answered from a local clone. `None`
/// means git could not say (an unknown commit); the gate then treats the
/// commits as unrelated.
pub trait Git {
    /// Is `a` an ancestor of `b`, or the same commit?
    fn is_ancestor(&self, a: &str, b: &str) -> Option<bool>;
    /// How many commits `b` is ahead of its ancestor `a`.
    fn behind(&self, a: &str, b: &str) -> Option<u64>;
    /// True when no file matching `paths` differs between `a` and `b`.
    fn unchanged(&self, a: &str, b: &str, paths: &[String]) -> Option<bool>;
}

/// A git that knows nothing: only identical commits match.
#[derive(Debug, Clone, Copy)]
pub struct NoGit;

impl Git for NoGit {
    fn is_ancestor(&self, _: &str, _: &str) -> Option<bool> {
        None
    }
    fn behind(&self, _: &str, _: &str) -> Option<u64> {
        None
    }
    fn unchanged(&self, _: &str, _: &str, _: &[String]) -> Option<bool> {
        None
    }
}

/// The job being checked.
#[derive(Debug, Clone, Copy)]
pub struct Job<'a> {
    /// Its name (`a-j15-founder-full-11`).
    pub name: &'a str,
    /// Its script's text.
    pub script: &'a str,
}

/// Knobs.
#[derive(Debug, Clone)]
pub struct Opts {
    /// The time now (RFC 3339), written into a new approval.
    pub now: String,
    /// Seconds above which a job is gated.
    pub long_after: u64,
    /// See [`MAX_BEHIND`].
    pub max_behind: u64,
    /// The job's commits when the caller names them; else read from the script.
    pub commits: Option<Vec<String>>,
}

impl Default for Opts {
    fn default() -> Self {
        Opts {
            now: String::new(),
            long_after: LONG_AFTER_SECS,
            max_behind: MAX_BEHIND,
            commits: None,
        }
    }
}

/// What one unsolved failure needs before the job may run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Need {
    /// The failure fingerprint.
    pub fingerprint: String,
    /// The failing step, `-` when no fix names it.
    pub step: String,
    /// The probe class that answers it, when a fix names one.
    pub probe_class: Option<String>,
    /// The failed job it was seen in.
    pub seen_in: String,
    /// Why it is unsolved, in words.
    pub why: String,
    /// The latest run of its probe class failed: a pre-run fix (step 4).
    pub probe_failed: bool,
}

/// The gate's answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// A probe job: never gated.
    Probe,
    /// Expected to finish within the limit: not gated.
    Short {
        /// Expected seconds.
        expected: u64,
    },
    /// `# inchworm: override <reason>`: runs; write the approval and warn.
    Override {
        /// The reason given.
        reason: String,
        /// The approval to write.
        approval: Approval,
    },
    /// Step 1: an approval stands.
    Approved {
        /// Its file name.
        record: String,
    },
    /// Step 2: approved now; write the approval.
    Approve {
        /// The approval to write.
        approval: Approval,
        /// Why, in words.
        why: String,
    },
    /// Step 3: held until each need is met.
    Hold {
        /// What each unsolved failure needs.
        needs: Vec<Need>,
    },
}

impl Decision {
    /// 0 to run, 3 to hold.
    pub fn exit_code(&self) -> u8 {
        match self {
            Decision::Hold { .. } => 3,
            _ => 0,
        }
    }

    /// The one-line log of the decision.
    pub fn line(&self) -> String {
        match self {
            Decision::Probe => "inchworm: probe (never gated)".into(),
            Decision::Short { expected } => {
                format!("inchworm: short (expected {})", show_secs(*expected))
            }
            Decision::Override { reason, .. } => format!("inchworm: override ({reason})"),
            Decision::Approved { record } => format!("inchworm: approved ({record})"),
            Decision::Approve { approval, why } => format!(
                "inchworm: approved now ({why}; approvals/{}/{})",
                approval.class,
                approval_file_name(&approval.commits)
            ),
            Decision::Hold { needs } => {
                let parts: Vec<String> = needs
                    .iter()
                    .map(|n| format!("{}: {}", n.fingerprint, n.why))
                    .collect();
                let step = if needs.iter().any(|n| n.probe_failed) {
                    4
                } else {
                    3
                };
                format!("inchworm: held at step {step} ({})", parts.join("; "))
            }
        }
    }
}

fn show_secs(s: u64) -> String {
    if s >= 3600 && s.is_multiple_of(3600) {
        format!("{}h", s / 3600)
    } else if s >= 60 && s.is_multiple_of(60) {
        format!("{}m", s / 60)
    } else {
        format!("{s}s")
    }
}

/// The job class: the name without a trailing `-<digits>` run counter.
pub fn class_of(name: &str) -> String {
    match name.rsplit_once('-') {
        Some((head, tail))
            if !head.is_empty() && !tail.is_empty() && tail.bytes().all(|b| b.is_ascii_digit()) =>
        {
            head.to_owned()
        }
        _ => name.to_owned(),
    }
}

/// `90s`, `25m`, `3h`, `1h30m`, or a bare number of seconds.
pub fn parse_duration(s: &str) -> Option<u64> {
    let s = s.trim();
    if let Ok(n) = s.parse::<u64>() {
        return Some(n);
    }
    let mut total = 0u64;
    let mut num = String::new();
    let mut any = false;
    for c in s.chars() {
        if c.is_ascii_digit() {
            num.push(c);
            continue;
        }
        let n: u64 = num.parse().ok()?;
        num.clear();
        total += n * match c {
            's' => 1,
            'm' => 60,
            'h' => 3600,
            'd' => 86400,
            _ => return None,
        };
        any = true;
    }
    (any && num.is_empty()).then_some(total)
}

static CHECKOUT_LINE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(git(\s+-[Cc]\s+\S+)*\s+(checkout|switch|reset|fetch|worktree\s+add|merge-base|rev-parse)|[A-Za-z_]*(REF|COMMIT|SHA)[A-Za-z_]*=)",
    )
    .expect("valid")
});
static HEX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[0-9a-fA-F]{7,40}").expect("valid"));

/// The commits a script checks out, as the relay guard's `ch_commits` reads
/// them: 7 to 40 hex digits with at least one digit, on a line that checks
/// out, resets, fetches or switches, or sets a `*REF*`, `*COMMIT*` or `*SHA*`
/// variable; not on an inline patch's lines. Lowercase, sorted, once each.
pub fn script_commits(script: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in script.lines() {
        if line.starts_with(['+', '-'])
            || line.starts_with("@@")
            || line.starts_with("index ")
            || line.starts_with("diff --git")
            || !CHECKOUT_LINE.is_match(line)
        {
            continue;
        }
        let b = line.as_bytes();
        for m in HEX.find_iter(line) {
            let before_ok = m.start() == 0 || {
                let c = b[m.start() - 1];
                !(c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'/' | b'-'))
            };
            let after_ok = m.end() == b.len() || {
                let c = b[m.end()];
                !(c.is_ascii_alphanumeric() || c == b'_')
            };
            let s = m.as_str();
            if before_ok && after_ok && s.bytes().any(|c| c.is_ascii_digit()) {
                out.push(s.to_ascii_lowercase());
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

fn header_value<'a>(script: &'a str, keys: &[&str]) -> Option<&'a str> {
    script.lines().find_map(|l| {
        let l = l.trim_start().strip_prefix('#')?.trim_start();
        keys.iter()
            .find_map(|k| l.strip_prefix(k))
            .map(|v| v.trim_start_matches(':').trim())
    })
}

/// The reason of a `# inchworm: override <reason>` line.
pub fn override_reason(script: &str) -> Option<String> {
    let v = header_value(script, &["inchworm:"])?;
    let r = v.strip_prefix("override")?.trim();
    (!r.is_empty()).then(|| r.to_owned())
}

/// Expected seconds: the script's `# inchworm-expect:` line, else the median of the class's last
/// [`MEDIAN_OF`] runs that were not killed (exit 143), else `None` (counts
/// as long).
pub fn expected_secs(script: &str, runs: &[Run], class: &str) -> Option<u64> {
    if let Some(s) = header_value(script, &["inchworm-expect"]).and_then(parse_duration) {
        return Some(s);
    }
    let mut last: Vec<&Run> = runs
        .iter()
        .filter(|r| r.class == class && r.secs.is_some() && r.exit != "143")
        .collect();
    last.sort_by(|a, b| a.end.cmp(&b.end));
    let mut secs: Vec<u64> = last
        .iter()
        .rev()
        .take(MEDIAN_OF)
        .filter_map(|r| r.secs)
        .collect();
    if secs.is_empty() {
        return None;
    }
    secs.sort_unstable();
    let mid = secs.len() / 2;
    Some(if secs.len() % 2 == 1 {
        secs[mid]
    } else {
        u64::midpoint(secs[mid - 1], secs[mid])
    })
}

/// A glob over a path: `**` any run of characters, `*` any run without `/`,
/// `?` one character; a glob with no wildcard also matches everything under
/// it as a folder.
pub fn glob_match(glob: &str, path: &str) -> bool {
    fn rec(g: &[u8], p: &[u8]) -> bool {
        match g.first() {
            None => p.is_empty(),
            Some(b'*') if g.get(1) == Some(&b'*') => {
                let rest = g[2..].strip_prefix(b"/").unwrap_or(&g[2..]);
                (0..=p.len()).any(|i| rec(rest, &p[i..]) || rec(&g[2..], &p[i..]))
            }
            Some(b'*') => (0..=p.len())
                .take_while(|&i| i == 0 || p[i - 1] != b'/')
                .any(|i| rec(&g[1..], &p[i..])),
            Some(b'?') => !p.is_empty() && rec(&g[1..], &p[1..]),
            Some(c) => p.first() == Some(c) && rec(&g[1..], &p[1..]),
        }
    }
    let g = glob.trim_end_matches('/');
    rec(g.as_bytes(), path.as_bytes())
        || (!g.contains(['*', '?']) && path.starts_with(&format!("{g}/")))
}

/// Same commit, allowing an abbreviated one (7 or more digits).
pub fn same_commit(a: &str, b: &str) -> bool {
    let (a, b) = (a.to_ascii_lowercase(), b.to_ascii_lowercase());
    a.len() >= 7 && b.len() >= 7 && (a.starts_with(&b) || b.starts_with(&a))
}

/// True when every commit in `to` is one of `from`, or (with `paths`) has a
/// commit of `from` whose diff to it touches none of `paths`. With
/// `ancestor`, that commit of `from` must also be its ancestor.
fn covers(git: &dyn Git, from: &[String], to: &[String], paths: &[String], ancestor: bool) -> bool {
    !to.is_empty()
        && to.iter().all(|b| {
            from.iter().any(|a| {
                same_commit(a, b)
                    || (!paths.is_empty()
                        && (!ancestor || git.is_ancestor(a, b) == Some(true))
                        && git.unchanged(a, b, paths) == Some(true))
            })
        })
}

fn is_ancestor_of_any(git: &dyn Git, a: &str, job: &[String]) -> bool {
    job.iter()
        .any(|b| same_commit(a, b) || git.is_ancestor(a, b) == Some(true))
}

fn approval(class: String, commits: Vec<String>, opts: &Opts, by: &str) -> Approval {
    Approval {
        class,
        commits,
        approved: opts.now.clone(),
        by: by.into(),
        probes: vec![],
        paths: vec![],
    }
}

fn hold_one(job: &Job<'_>, why: String) -> Decision {
    Decision::Hold {
        needs: vec![Need {
            fingerprint: "-".into(),
            step: "-".into(),
            probe_class: None,
            seen_in: job.name.into(),
            why,
            probe_failed: false,
        }],
    }
}

/// Run the gate over one job.
pub fn check(job: &Job<'_>, records: &Records, git: &dyn Git, opts: &Opts) -> Decision {
    if job.name.contains("probe") {
        return Decision::Probe;
    }
    let class = class_of(job.name);
    let commits = opts
        .commits
        .clone()
        .unwrap_or_else(|| script_commits(job.script));
    if let Some(reason) = override_reason(job.script) {
        return Decision::Override {
            reason,
            approval: approval(class, commits, opts, "override"),
        };
    }
    if let Some(expected) = expected_secs(job.script, &records.runs, &class)
        && expected <= opts.long_after
    {
        return Decision::Short { expected };
    }
    let failures: Vec<&FailedJob> = records
        .failures
        .iter()
        .filter(|f| class_of(&f.name) == class)
        .collect();
    if let Some(d) = step1(&class, &commits, &failures, records, git) {
        return d;
    }
    if commits.is_empty() {
        return hold_one(
            job,
            "the script pins no commit, so no approval or probe can match it".into(),
        );
    }
    let passes: Vec<&Run> = records
        .runs
        .iter()
        .filter(|r| r.class == class && r.passed())
        .collect();
    if failures.is_empty() {
        return never_failed(job, class, commits, (&passes, &records.runs), git, opts);
    }
    let last_pass = passes.iter().map(|r| r.end.as_str()).max().unwrap_or("");
    let mut seen: Vec<&str> = Vec::new();
    let mut needs = Vec::new();
    let mut a = approval(class, commits, opts, "step2");
    for f in failures.iter().filter(|f| f.time.as_str() > last_pass) {
        if seen.contains(&f.failure_fp.as_str()) {
            continue;
        }
        seen.push(&f.failure_fp);
        if let Some(n) = solve(f, records, git, &mut a) {
            needs.push(n);
        }
    }
    if needs.is_empty() {
        return Decision::Approve {
            approval: a,
            why: format!(
                "{} failure(s) since the last pass, each fixed and probed",
                seen.len()
            ),
        };
    }
    Decision::Hold { needs }
}

/// Step 1: an approval of this class that no failure followed and whose
/// commits cover the job's.
fn step1(
    class: &str,
    commits: &[String],
    failures: &[&FailedJob],
    records: &Records,
    git: &dyn Git,
) -> Option<Decision> {
    records
        .approvals
        .iter()
        .filter(|(_, a)| a.class == class)
        .filter(|(_, a)| !failures.iter().any(|f| f.time > a.approved))
        .find(|(_, a)| covers(git, &a.commits, commits, &a.paths, true))
        .map(|(file, _)| Decision::Approved {
            record: format!("approvals/{class}/{file}"),
        })
}

/// Step 2 for a class that never failed: approve when it passed on the
/// job's commit or an ancestor at most `max_behind` commits back.
fn never_failed(
    job: &Job<'_>,
    class: String,
    commits: Vec<String>,
    (passes, runs): (&[&Run], &[Run]),
    git: &dyn Git,
    opts: &Opts,
) -> Decision {
    let recent = passes.iter().any(|r| {
        r.commits.iter().any(|a| {
            commits.iter().any(|b| {
                same_commit(a, b) || git.behind(a, b).is_some_and(|n| n <= opts.max_behind)
            })
        })
    });
    if recent {
        return Decision::Approve {
            approval: approval(class, commits, opts, "step2"),
            why: "never failed; passed on a recent ancestor".into(),
        };
    }
    if passes.is_empty() {
        return first_run(job, class, commits, runs, opts);
    }
    hold_one(job, {
        format!(
            "never failed, but no pass within {} commits of this one",
            opts.max_behind
        )
    })
}

/// The probe classes a script names: `# inchworm-probes: <class> ...`.
pub fn named_probes(script: &str) -> Vec<String> {
    header_value(script, &["inchworm-probes"]).map_or_else(Vec::new, |v| {
        v.split_whitespace().map(str::to_owned).collect()
    })
}

/// Step 2 for a class that has never run: approve once every probe class
/// the script names has passed on one of the job's commits.
fn first_run(
    job: &Job<'_>,
    class: String,
    commits: Vec<String>,
    runs: &[Run],
    opts: &Opts,
) -> Decision {
    let named = named_probes(job.script);
    if named.is_empty() {
        return hold_one(
            job,
            "never run: run its steps as probes and name them in the job (# inchworm-probes: <probe class> ...)"
                .to_owned(),
        );
    }
    let mut a = approval(class, commits, opts, "step2");
    let mut missing = Vec::new();
    for pc in &named {
        let hit = runs.iter().rev().find(|r| {
            r.class == class_of(pc)
                && r.passed()
                && r.commits
                    .iter()
                    .any(|c| a.commits.iter().any(|j| same_commit(c, j)))
        });
        match hit {
            Some(r) => a.probes.push(format!("{} {}", r.name, r.commits.join(","))),
            None => missing.push(pc.as_str()),
        }
    }
    if missing.is_empty() {
        return Decision::Approve {
            approval: a,
            why: format!("first run; its probes passed: {}", named.join(" ")),
        };
    }
    hold_one(
        job,
        format!(
            "never run: no pass on its commit yet for {}",
            missing.join(" ")
        ),
    )
}

/// Step 2 for one failure: solved when a fix names it, the fix is in the
/// job's commits, and its probe passed on commits that cover the job's. A
/// solved failure adds its probe and paths to `a`; an unsolved one is a need.
fn solve(f: &FailedJob, records: &Records, git: &dyn Git, a: &mut Approval) -> Option<Need> {
    let named: Vec<&Fix> = records
        .fixes
        .iter()
        .filter(|x| x.class == a.class || x.class == "*")
        .filter(|x| x.fingerprint == f.failure_fp || f.line_fps.contains(&x.fingerprint))
        .collect();
    let need = |step: &str, probe: Option<&str>, why: String, probe_failed: bool| Need {
        fingerprint: f.failure_fp.clone(),
        step: step.into(),
        probe_class: probe.map(str::to_owned),
        seen_in: f.name.clone(),
        why,
        probe_failed,
    };
    let Some(first) = named.first() else {
        return Some(need("-", None, "no fix named".to_owned(), false));
    };
    let mut why = String::new();
    let mut probe_failed = false;
    for x in &named {
        if !is_ancestor_of_any(git, &x.fix, &a.commits) {
            why = format!(
                "fix {} is not an ancestor of the job's commit",
                short(&x.fix)
            );
            continue;
        }
        let probe = records.runs.iter().rev().find(|r| {
            r.class == class_of(&x.probe_class)
                && r.passed()
                && covers(git, &r.commits, &a.commits, &x.paths, false)
        });
        if let Some(p) = probe {
            a.probes.push(format!("{} {}", p.name, p.commits.join(",")));
            for g in &x.paths {
                if !a.paths.contains(g) {
                    a.paths.push(g.clone());
                }
            }
            return None;
        }
        let latest = records
            .runs
            .iter()
            .filter(|r| r.class == class_of(&x.probe_class))
            .max_by(|p, q| p.end.cmp(&q.end));
        if latest.is_some_and(|r| !r.passed()) {
            probe_failed = true;
            why = format!("{} {} probe failed: pre-run fix", x.step, x.probe_class);
            continue;
        }
        why = format!(
            "probe {} has not passed on this commit (or one with no change in {})",
            x.probe_class,
            if x.paths.is_empty() {
                "its paths".to_owned()
            } else {
                x.paths.join(",")
            }
        );
    }
    Some(need(
        &first.step,
        Some(&first.probe_class),
        why,
        probe_failed,
    ))
}

fn short(c: &str) -> &str {
    &c[..c.len().min(12)]
}

fn cols(l: &str) -> Vec<&str> {
    l.trim_end_matches('\r').split('\t').collect()
}

fn list(s: &str) -> Vec<String> {
    s.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

fn records_of(text: &str, min: usize) -> impl Iterator<Item = Vec<&str>> {
    text.lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .map(cols)
        .filter(move |f| f.len() >= min)
}

fn clean(s: &str) -> String {
    crate::resubmit::one_line(s)
}

/// Parse `runs.tsv`: `end name class key commits exit secs`.
pub fn parse_runs(text: &str) -> Vec<Run> {
    records_of(text, 6)
        .map(|f| {
            let get = |i: usize| f.get(i).copied().unwrap_or("").to_owned();
            let name = get(1);
            let class = if get(2).is_empty() {
                class_of(&name)
            } else {
                get(2)
            };
            Run {
                end: get(0),
                name,
                class,
                key: get(3),
                commits: list(&get(4)),
                exit: get(5),
                secs: get(6).parse().ok(),
            }
        })
        .collect()
}

/// One `runs.tsv` line, no newline.
pub fn run_line(r: &Run) -> String {
    [
        clean(&r.end),
        clean(&r.name),
        clean(&r.class),
        clean(&r.key),
        clean(&r.commits.join(",")),
        clean(&r.exit),
        r.secs.map_or_else(String::new, |s| s.to_string()),
    ]
    .join("\t")
}

/// Parse `fixes.tsv`: `time fingerprint class step fix probe-class paths by`.
pub fn parse_fixes(text: &str) -> Vec<Fix> {
    records_of(text, 6)
        .map(|f| {
            let get = |i: usize| f.get(i).copied().unwrap_or("").to_owned();
            Fix {
                time: get(0),
                fingerprint: get(1),
                class: get(2),
                step: get(3),
                fix: get(4),
                probe_class: get(5),
                paths: list(&get(6)),
                by: get(7),
            }
        })
        .collect()
}

/// One `fixes.tsv` line, no newline.
pub fn fix_line(x: &Fix) -> String {
    [
        clean(&x.time),
        clean(&x.fingerprint),
        clean(&x.class),
        clean(&x.step),
        clean(&x.fix),
        clean(&x.probe_class),
        clean(&x.paths.join(",")),
        clean(&x.by),
    ]
    .join("\t")
}

/// The file name of an approval: its commits joined by `+`.
pub fn approval_file_name(commits: &[String]) -> String {
    if commits.is_empty() {
        "none".into()
    } else {
        commits.join("+")
    }
}

/// An approval file's text: `key: value` lines.
pub fn approval_text(a: &Approval) -> String {
    let mut s = format!("class: {}\n", clean(&a.class));
    for c in &a.commits {
        s.push_str(&format!("commit: {}\n", clean(c)));
    }
    s.push_str(&format!(
        "approved: {}\nby: {}\n",
        clean(&a.approved),
        clean(&a.by)
    ));
    for p in &a.probes {
        s.push_str(&format!("probe: {}\n", clean(p)));
    }
    for p in &a.paths {
        s.push_str(&format!("path: {}\n", clean(p)));
    }
    s
}

/// Parse an approval file; `None` without a class or a commit.
pub fn parse_approval(text: &str) -> Option<Approval> {
    let mut a = Approval::default();
    for l in text.lines() {
        let Some((k, v)) = l.split_once(':') else {
            continue;
        };
        let v = v.trim().to_owned();
        match k.trim() {
            "class" => a.class = v,
            "commit" => a.commits.push(v),
            "approved" => a.approved = v,
            "by" => a.by = v,
            "probe" => a.probes.push(v),
            "path" => a.paths.push(v),
            _ => {}
        }
    }
    (!a.class.is_empty() && !a.commits.is_empty()).then_some(a)
}

/// The text of `held/<name>`.
pub fn held_text(job: &Job<'_>, needs: &[Need], now: &str) -> String {
    let mut s = format!(
        "class: {}\ncommit: {}\nstep: {}\nsince: {}\n",
        class_of(job.name),
        script_commits(job.script).join(","),
        if needs.iter().any(|n| n.probe_failed) {
            4
        } else {
            3
        },
        clean(now)
    );
    for n in needs {
        s.push_str(&format!(
            "need: {} {} {}\n",
            clean(&n.fingerprint),
            clean(&n.step),
            n.probe_class
                .as_deref()
                .map_or_else(|| "\"no fix named\"".to_owned(), clean)
        ));
    }
    s
}

/// What `held/<name>` says, for the views that show held jobs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Held {
    /// `3`, or `4` once a needed probe failed.
    pub step: String,
    /// When the job was first held (RFC 3339).
    pub since: String,
    /// Each unsolved need: the probe class that answers it, or `no fix named`.
    pub needs: Vec<String>,
}

/// Parse the text [`held_text`] writes.
pub fn parse_held(text: &str) -> Held {
    let mut h = Held {
        step: String::new(),
        since: String::new(),
        needs: Vec::new(),
    };
    for line in text.lines() {
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let v = v.trim();
        match k.trim() {
            "step" => v.clone_into(&mut h.step),
            "since" => v.clone_into(&mut h.since),
            // `<fingerprint> <step> <probe class or "no fix named">`.
            "need" => h.needs.push(
                v.splitn(3, ' ')
                    .nth(2)
                    .unwrap_or("")
                    .trim_matches('"')
                    .to_owned(),
            ),
            _ => {}
        }
    }
    h
}
