//! `foremain inchworm`: the gate for long runs (design 38). `check` runs the
//! four steps over one job script against a record root; `fix` records what
//! solves a failure; `status` lists held jobs.
//!
//! The record root is a job runner relay's queue folder or any folder
//! laid out the same way (design 38.3). Git questions are answered from the
//! `--repo` clones and from every clone under `<root>/inchworm/mirrors/`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command as Proc;

use clap::{Arg, ArgAction, ArgMatches, Command};
use foremain_core::inchworm_gate::{self as g, Decision, Fix, Git, Job, Opts, Records};
use foremain_core::resubmit::parse_ledger;

fn root_arg() -> Arg {
    Arg::new("root")
        .long("root")
        .default_value(".")
        .help("The record root: failures.tsv, runs.tsv, fixes.tsv, approvals/, held/, gate.log")
}

/// The `inchworm` command tree.
pub fn command() -> Command {
    Command::new("inchworm")
        .about("The inchworm gate for runs over 30 minutes (design 38)")
        .subcommand_required(true)
        .subcommand(
            Command::new("check")
                .about("Run the gate over one job script: exit 0 run, 3 held, 2 unreadable input")
                .arg(Arg::new("script").required(true).help("The job script"))
                .arg(
                    Arg::new("name")
                        .long("name")
                        .help("The job's name [default: the script's file name]"),
                )
                .arg(root_arg())
                .arg(
                    Arg::new("repo")
                        .long("repo")
                        .action(ArgAction::Append)
                        .help("A local clone that answers git questions (repeatable)"),
                )
                .arg(
                    Arg::new("commits")
                        .long("commits")
                        .help("The job's commits, comma-separated [default: read from the script]"),
                )
                .arg(
                    Arg::new("long-after")
                        .long("long-after")
                        .default_value("30m")
                        .help("Jobs expected to run longer than this are gated"),
                )
                .arg(
                    Arg::new("max-behind")
                        .long("max-behind")
                        .default_value("20")
                        .value_parser(clap::value_parser!(u64))
                        .help("How many commits back a never-failed class's last pass may be"),
                )
                .arg(
                    Arg::new("dry-run")
                        .long("dry-run")
                        .action(ArgAction::SetTrue)
                        .help("Decide only: write no approval, held file or log line"),
                ),
        )
        .subcommand(
            Command::new("fix")
                .about(
                    "Record that a commit fixes a failure fingerprint, and the probe that shows it",
                )
                .arg(root_arg())
                .arg(Arg::new("fingerprint").long("fingerprint").required(true))
                .arg(Arg::new("class").long("class").required(true))
                .arg(Arg::new("step").long("step").required(true))
                .arg(
                    Arg::new("fix")
                        .long("fix")
                        .required(true)
                        .help("The fixing commit"),
                )
                .arg(
                    Arg::new("probe")
                        .long("probe")
                        .required(true)
                        .help("The probe class that runs only the failing step"),
                )
                .arg(
                    Arg::new("path")
                        .long("path")
                        .action(ArgAction::Append)
                        .help("A glob of paths the step depends on (repeatable)"),
                )
                .arg(Arg::new("by").long("by").default_value("")),
        )
        .subcommand(
            Command::new("status")
                .about("Held jobs and what each waits on")
                .arg(root_arg())
                .arg(crate::output::json_flag().help("Print the result as JSON")),
        )
}

/// Run `foremain inchworm <verb>`.
pub fn run(m: &ArgMatches, io: &mut crate::repo::Io<'_>) -> u8 {
    match m.subcommand() {
        Some(("check", cm)) => check(cm, io),
        Some(("fix", fm)) => fix(fm, io),
        Some(("status", sm)) => status(sm, io),
        _ => 2,
    }
}

fn now() -> String {
    let secs = foremain_sys::clock::since_epoch().as_secs();
    foremain_core::time::utc_seconds(i64::try_from(secs).unwrap_or(0))
}

fn read_opt(p: &Path) -> Result<String, String> {
    match fs::read_to_string(p) {
        Ok(s) => Ok(s),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(format!("{}: {e}", p.display())),
    }
}

/// Read every record the gate needs for `class`.
pub fn read_records(root: &Path, class: &str) -> Result<Records, String> {
    let mut r = Records {
        failures: parse_ledger(&read_opt(&root.join("failures.tsv"))?),
        runs: g::parse_runs(&read_opt(&root.join("runs.tsv"))?),
        fixes: g::parse_fixes(&read_opt(&root.join("fixes.tsv"))?),
        approvals: Vec::new(),
    };
    let dir = root.join("approvals").join(class);
    if let Ok(entries) = fs::read_dir(&dir) {
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if let Some(a) = fs::read_to_string(e.path())
                .ok()
                .and_then(|t| g::parse_approval(&t))
            {
                r.approvals.push((name, a));
            }
        }
    }
    Ok(r)
}

fn write_atomic(p: &Path, text: &str) -> std::io::Result<()> {
    if let Some(d) = p.parent() {
        fs::create_dir_all(d)?;
    }
    let tmp = p.with_extension(format!("tmp-{}", std::process::id()));
    fs::write(&tmp, text)?;
    fs::rename(&tmp, p)
}

fn append(p: &Path, line: &str) -> std::io::Result<()> {
    let mut f = fs::OpenOptions::new().create(true).append(true).open(p)?;
    writeln!(f, "{line}")
}

fn check(m: &ArgMatches, io: &mut crate::repo::Io<'_>) -> u8 {
    let script_path = PathBuf::from(m.get_one::<String>("script").map_or("", String::as_str));
    let root = PathBuf::from(m.get_one::<String>("root").map_or(".", String::as_str));
    let script = match fs::read_to_string(&script_path) {
        Ok(s) => s,
        Err(e) => {
            crate::say!(
                io.err,
                "foremain inchworm check: {}: {e}",
                script_path.display()
            );
            return 2;
        }
    };
    let name = m.get_one::<String>("name").cloned().unwrap_or_else(|| {
        script_path
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
    });
    let Some(long_after) = m
        .get_one::<String>("long-after")
        .and_then(|s| g::parse_duration(s))
    else {
        crate::say!(
            io.err,
            "foremain inchworm check: --long-after: not a duration (90s, 25m, 3h)"
        );
        return 2;
    };
    let class = g::class_of(&name);
    let records = match read_records(&root, &class) {
        Ok(r) => r,
        Err(e) => {
            crate::say!(io.err, "foremain inchworm check: {e}");
            return 2;
        }
    };
    let git = LocalGit::new(repos(m, &root));
    let opts = Opts {
        now: now(),
        long_after,
        max_behind: m
            .get_one::<u64>("max-behind")
            .copied()
            .unwrap_or(g::MAX_BEHIND),
        commits: m.get_one::<String>("commits").map(|s| commit_list(s)),
    };
    let job = Job {
        name: &name,
        script: &script,
    };
    let d = g::check(&job, &records, &git, &opts);
    let line = d.line();
    crate::say!(io.out, "{line}");
    if let Decision::Hold { needs } = &d {
        for n in needs {
            crate::say!(
                io.out,
                "  need {} (step {}, seen in {}): {}{}",
                n.fingerprint,
                n.step,
                n.seen_in,
                n.why,
                n.probe_class
                    .as_deref()
                    .map_or_else(String::new, |p| format!("; probe class {p}"))
            );
        }
    }
    if m.get_flag("dry-run") {
        return d.exit_code();
    }
    if let Err(e) = record(&root, &job, &d, &opts.now, &line) {
        crate::say!(
            io.err,
            "foremain inchworm check: writing records under {}: {e}",
            root.display()
        );
        return 2;
    }
    d.exit_code()
}

/// The `--repo` clones, then every clone under `<root>/inchworm/mirrors/`.
fn repos(m: &ArgMatches, root: &Path) -> Vec<PathBuf> {
    let mut repos: Vec<PathBuf> = m
        .get_many::<String>("repo")
        .map_or_else(Vec::new, |v| v.map(PathBuf::from).collect());
    if let Ok(entries) = fs::read_dir(root.join("inchworm").join("mirrors")) {
        let mut found: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        found.sort();
        repos.extend(found);
    }
    repos
}

fn commit_list(s: &str) -> Vec<String> {
    let mut c: Vec<String> = s
        .split(',')
        .map(|c| c.trim().to_ascii_lowercase())
        .filter(|c| !c.is_empty())
        .collect();
    c.sort();
    c.dedup();
    c
}

/// Write the decision's record (an approval, or the held file) and its
/// `gate.log` line.
fn record(root: &Path, job: &Job<'_>, d: &Decision, now: &str, line: &str) -> std::io::Result<()> {
    let name = job.name;
    let held = root.join("held").join(name);
    let wrote = match d {
        Decision::Approve { approval, .. } | Decision::Override { approval, .. } => {
            let p = root
                .join("approvals")
                .join(&approval.class)
                .join(g::approval_file_name(&approval.commits));
            write_atomic(&p, &g::approval_text(approval)).map(|()| remove_held(&held))
        }
        Decision::Hold { needs } => write_atomic(&held, &g::held_text(job, needs, now)),
        _ => {
            remove_held(&held);
            Ok(())
        }
    };
    let logged = append(
        &root.join("gate.log"),
        &[now, name, decision_word(d), line]
            .map(foremain_core::resubmit::one_line)
            .join("\t"),
    );
    wrote.and(logged)
}

fn remove_held(p: &Path) {
    if p.exists() {
        let _ = fs::remove_file(p);
    }
}

fn decision_word(d: &Decision) -> &'static str {
    match d {
        Decision::Probe => "probe",
        Decision::Short { .. } => "short",
        Decision::Override { .. } => "override",
        Decision::Approved { .. } => "approved",
        Decision::Approve { .. } => "approve",
        Decision::Hold { .. } => "held",
    }
}

fn fix(m: &ArgMatches, io: &mut crate::repo::Io<'_>) -> u8 {
    let root = PathBuf::from(m.get_one::<String>("root").map_or(".", String::as_str));
    let get = |k: &str| m.get_one::<String>(k).cloned().unwrap_or_default();
    let x = Fix {
        time: now(),
        fingerprint: get("fingerprint"),
        class: get("class"),
        step: get("step"),
        fix: get("fix"),
        probe_class: g::class_of(&get("probe")),
        paths: m
            .get_many::<String>("path")
            .map_or_else(Vec::new, |v| v.cloned().collect()),
        by: get("by"),
    };
    if let Err(e) =
        fs::create_dir_all(&root).and_then(|()| append(&root.join("fixes.tsv"), &g::fix_line(&x)))
    {
        crate::say!(io.err, "foremain inchworm fix: {}: {e}", root.display());
        return 2;
    }
    crate::say!(io.out, "{}", g::fix_line(&x));
    0
}

fn status(m: &ArgMatches, io: &mut crate::repo::Io<'_>) -> u8 {
    let root = PathBuf::from(m.get_one::<String>("root").map_or(".", String::as_str));
    let mut held: Vec<(String, String)> = fs::read_dir(root.join("held")).map_or_else(
        |_| Vec::new(),
        |it| {
            it.flatten()
                .filter(|e| e.path().is_file())
                .map(|e| {
                    (
                        e.file_name().to_string_lossy().into_owned(),
                        fs::read_to_string(e.path()).unwrap_or_default(),
                    )
                })
                .collect()
        },
    );
    held.sort();
    if m.get_flag("json") {
        let v: Vec<serde_json::Value> = held
            .iter()
            .map(|(name, text)| {
                let field = |k: &str| {
                    text.lines()
                        .find_map(|l| l.strip_prefix(&format!("{k}: ")))
                        .unwrap_or("")
                        .to_owned()
                };
                let needs: Vec<&str> = text
                    .lines()
                    .filter_map(|l| l.strip_prefix("need: "))
                    .collect();
                serde_json::json!({
                    "name": name, "class": field("class"), "commit": field("commit"),
                    "step": field("step"), "since": field("since"), "needs": needs,
                })
            })
            .collect();
        crate::say!(io.out, "{}", serde_json::Value::Array(v));
        return 0;
    }
    if held.is_empty() {
        crate::say!(io.out, "inchworm: no job held");
    }
    for (name, text) in &held {
        let since = text
            .lines()
            .find_map(|l| l.strip_prefix("since: "))
            .unwrap_or("?");
        let step = text
            .lines()
            .find_map(|l| l.strip_prefix("step: "))
            .unwrap_or("3");
        crate::say!(io.out, "{name}  held at step {step} since {since}");
        for n in text.lines().filter_map(|l| l.strip_prefix("need: ")) {
            crate::say!(io.out, "  need: {n}");
        }
    }
    0
}

/// Answers git questions from local clones: the first one that holds both
/// commits.
struct LocalGit {
    repos: Vec<PathBuf>,
    has: RefCell<HashMap<(usize, String), bool>>,
}

impl LocalGit {
    fn new(repos: Vec<PathBuf>) -> Self {
        LocalGit {
            repos,
            has: RefCell::new(HashMap::new()),
        }
    }

    fn git(repo: &Path, args: &[&str]) -> Option<(bool, String)> {
        let o = Proc::new("git")
            .arg("-C")
            .arg(repo)
            .args(args)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .output()
            .ok()?;
        Some((
            o.status.success(),
            String::from_utf8_lossy(&o.stdout).into_owned(),
        ))
    }

    fn holds(&self, i: usize, c: &str) -> bool {
        let key = (i, c.to_owned());
        if let Some(v) = self.has.borrow().get(&key) {
            return *v;
        }
        let v = Self::git(
            &self.repos[i],
            &["cat-file", "-e", &format!("{c}^{{commit}}")],
        )
        .is_some_and(|(ok, _)| ok);
        self.has.borrow_mut().insert(key, v);
        v
    }

    fn repo_for(&self, a: &str, b: &str) -> Option<&Path> {
        (0..self.repos.len())
            .find(|&i| self.holds(i, a) && self.holds(i, b))
            .map(|i| self.repos[i].as_path())
    }
}

impl Git for LocalGit {
    fn is_ancestor(&self, a: &str, b: &str) -> Option<bool> {
        let r = self.repo_for(a, b)?;
        Self::git(r, &["merge-base", "--is-ancestor", a, b]).map(|(ok, _)| ok)
    }

    fn behind(&self, a: &str, b: &str) -> Option<u64> {
        if !self.is_ancestor(a, b)? {
            return None;
        }
        let r = self.repo_for(a, b)?;
        let (ok, out) = Self::git(r, &["rev-list", "--count", &format!("{a}..{b}")])?;
        if ok { out.trim().parse().ok() } else { None }
    }

    fn unchanged(&self, a: &str, b: &str, paths: &[String]) -> Option<bool> {
        let r = self.repo_for(a, b)?;
        let (ok, out) = Self::git(r, &["diff", "--name-only", a, b])?;
        if !ok {
            return None;
        }
        Some(
            !out.lines()
                .any(|f| paths.iter().any(|p| g::glob_match(p, f))),
        )
    }
}
