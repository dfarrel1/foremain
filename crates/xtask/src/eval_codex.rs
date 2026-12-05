//! `cargo xtask eval-codex`: run the `evals/` cases (the `claude plugin eval`
//! case format, schema 1.1) through Codex CLI and grade them here (design 15.5).
//!
//! Each case runs twice: with foremAIn's skills in `$HOME/.agents/skills` (where
//! Codex CLI reads skills) and without them, the baseline. Each run gets its own
//! `HOME`, its own `CODEX_HOME` (holding only a link to the person's Codex login
//! and an empty config), and a scratch git repo built by the case's
//! `scaffold_script`. Graders follow `claude plugin eval`: `regex`,
//! `file_exists`, `tool_used` and `llm`, judged by `claude -p --model haiku`
//! under a total spend cap. `tool_used: Skill` without `arm: both` is shown,
//! not scored, as under `claude plugin eval`'s ablation.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use regex::Regex;
use serde::Deserialize;

/// Judge text over this many characters is cut in the middle, as
/// `claude plugin eval` does.
const JUDGE_MAX_CHARS: usize = 100_000;

#[derive(Debug, Deserialize)]
pub struct Case {
    pub name: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub context: Context,
    pub execution: Execution,
    pub graders: Vec<Grader>,
    #[serde(skip)]
    pub dir: PathBuf,
}

#[derive(Debug, Default, Deserialize)]
pub struct Context {
    pub scaffold_script: Option<String>,
    #[serde(default)]
    pub add_dirs: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub struct Execution {
    pub prompt: String,
    #[serde(default = "default_timeout")]
    pub timeout_seconds: u64,
}

const fn default_timeout() -> u64 {
    300
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub enum Target {
    Named(String),
    File { path: String },
}

#[derive(Debug, Deserialize)]
pub struct Grader {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub target: Option<Target>,
    pub focus: Option<Target>,
    pub pattern: Option<String>,
    #[serde(default)]
    pub flags: String,
    #[serde(rename = "match")]
    pub matching: Option<String>,
    pub path: Option<String>,
    pub exists: Option<bool>,
    pub tool: Option<String>,
    pub input_match: Option<String>,
    pub min: Option<usize>,
    pub max: Option<usize>,
    pub arm: Option<String>,
    pub criteria: Option<String>,
    pub weight: Option<f64>,
}

impl Grader {
    fn weight(&self) -> f64 {
        self.weight.unwrap_or(1.0)
    }

    /// `tool_used: Skill` is an indicator unless it says `arm: both`.
    fn scored(&self) -> bool {
        !(self.kind == "tool_used"
            && self.tool.as_deref() == Some("Skill")
            && self.arm.as_deref() != Some("both"))
            && self.arm.as_deref() != Some("with-only")
    }
}

/// Every case under `dir`, in path order.
pub fn load_cases(dir: &Path) -> Result<Vec<Case>, String> {
    let mut files = Vec::new();
    collect(dir, &mut files)?;
    files.sort();
    files
        .iter()
        .map(|f| {
            let text = std::fs::read_to_string(f).map_err(|e| format!("{}: {e}", f.display()))?;
            let mut c: Case =
                serde_norway::from_str(&text).map_err(|e| format!("{}: {e}", f.display()))?;
            c.dir = f.parent().unwrap_or(dir).to_path_buf();
            Ok(c)
        })
        .collect()
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            if p.file_name()
                .is_some_and(|n| n == "results" || n == "fixture")
            {
                continue;
            }
            collect(&p, out)?;
        } else if p.file_name().is_some_and(|n| n == "case.yaml") {
            out.push(p);
        }
    }
    Ok(())
}

/// What one Codex run left behind, as the graders read it.
#[derive(Debug, Default)]
pub struct Run {
    /// Every JSONL event line.
    pub trace: String,
    /// The final agent message.
    pub last_message: String,
    /// Shell commands run, as Codex reported them.
    pub commands: Vec<String>,
    /// File changes Codex made with its own edit tool, as JSON.
    pub file_changes: Vec<String>,
    /// Paths created during the run, relative to the work directory.
    pub created: Vec<String>,
    /// The work directory.
    pub work: PathBuf,
    pub error: Option<String>,
    /// The run's scratch tree, removed when the run is dropped.
    pub scratch: Option<tempfile::TempDir>,
}

/// Read `codex exec --json` output into commands, edits and the last message.
pub fn parse_events(jsonl: &str, run: &mut Run) {
    for line in jsonl.lines() {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        if v["type"] != "item.completed" {
            continue;
        }
        let item = &v["item"];
        match item["type"].as_str() {
            Some("command_execution") => {
                if let Some(c) = item["command"].as_str() {
                    run.commands.push(c.to_owned());
                }
            }
            Some("file_change") => run.file_changes.push(item.to_string()),
            Some("agent_message") => {
                if let Some(t) = item["text"].as_str() {
                    t.clone_into(&mut run.last_message);
                }
            }
            _ => {}
        }
    }
    jsonl.clone_into(&mut run.trace);
}

/// A pattern as `claude plugin eval` writes it (JavaScript syntax). The one
/// JavaScript form the `regex` crate lacks that the cases use, a run of
/// lookaheads `^(?=[\s\S]*A)(?=[\s\S]*B)`, is read as "all of A, B".
pub struct Pattern(Vec<Regex>);

impl Pattern {
    pub fn new(pattern: &str, flags: &str) -> Result<Self, String> {
        let mut prefix = String::new();
        for f in ['i', 'm', 's'] {
            if flags.contains(f) {
                prefix.push(f);
            }
        }
        let prefix = if prefix.is_empty() {
            String::new()
        } else {
            format!("(?{prefix})")
        };
        let parts = lookahead_parts(pattern).unwrap_or_else(|| vec![pattern.to_owned()]);
        parts
            .iter()
            .map(|p| Regex::new(&format!("{prefix}{p}")).map_err(|e| format!("pattern {p:?}: {e}")))
            .collect::<Result<_, _>>()
            .map(Pattern)
    }

    pub fn is_match(&self, text: &str) -> bool {
        self.0.iter().all(|r| r.is_match(text))
    }

    pub fn count(&self, text: &str) -> usize {
        self.0.first().map_or(0, |r| r.find_iter(text).count())
    }
}

fn lookahead_parts(pattern: &str) -> Option<Vec<String>> {
    const OPEN: &str = r"(?=[\s\S]*";
    let mut rest = pattern.strip_prefix('^')?;
    let mut parts = Vec::new();
    while let Some(after) = rest.strip_prefix(OPEN) {
        let mut depth = 1usize;
        let mut end = None;
        let mut escaped = false;
        for (i, ch) in after.char_indices() {
            match ch {
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        end = Some(i);
                        break;
                    }
                }
                _ => {}
            }
        }
        let end = end?;
        parts.push(after[..end].to_owned());
        rest = &after[end + 1..];
    }
    (rest.is_empty() && !parts.is_empty()).then_some(parts)
}

/// One grader's verdict. `None` in `passed` means it was not judged (the
/// judge's spend cap was reached); it then counts as a fail.
#[derive(Debug)]
pub struct Verdict {
    pub name: String,
    pub passed: Option<bool>,
    pub weight: f64,
    pub scored: bool,
    pub why: String,
}

/// Spend on the judge so far, and its cap.
pub struct Judge {
    pub spent: f64,
    pub cap: f64,
    pub dry: bool,
}

fn text_for(target: Option<&Target>, run: &Run) -> Result<String, String> {
    match target {
        None => Ok(run.last_message.clone()),
        Some(Target::Named(n)) => match n.as_str() {
            "last_message" => Ok(run.last_message.clone()),
            "trace" => Ok(run.trace.clone()),
            "files" => Ok(run.created.join("\n")),
            other => Err(format!("target {other:?} is not supported for Codex")),
        },
        Some(Target::File { path, .. }) => {
            std::fs::read_to_string(run.work.join(path)).map_err(|e| format!("{path}: {e}"))
        }
    }
}

/// The calls a `tool_used` grader counts, in Codex terms: `Bash` is a shell
/// command; `Write` and `Edit` are Codex's own edits or a shell command;
/// `Skill` is reading the skill's `SKILL.md`.
fn tool_inputs(tool: &str, skill: &str, run: &Run) -> Vec<String> {
    match tool {
        "Bash" => run.commands.clone(),
        "Write" | "Edit" | "MultiEdit" => run
            .file_changes
            .iter()
            .chain(&run.commands)
            .cloned()
            .collect(),
        "Skill" => {
            let read = format!("skills/{skill}/SKILL.md");
            run.commands
                .iter()
                .filter(|c| c.contains(&read))
                .cloned()
                .collect()
        }
        _ => Vec::new(),
    }
}

pub fn grade(case: &Case, run: &Run, judge: &mut Judge) -> Vec<Verdict> {
    let skill = case.tags.first().map_or("", String::as_str);
    case.graders
        .iter()
        .map(|g| {
            let (passed, why) = match one(g, skill, run, judge) {
                Ok((p, why)) => (p, why),
                Err(e) => (Some(false), e),
            };
            Verdict {
                name: g.name.clone(),
                passed,
                weight: g.weight(),
                scored: g.scored(),
                why,
            }
        })
        .collect()
}

fn one(
    g: &Grader,
    skill: &str,
    run: &Run,
    judge: &mut Judge,
) -> Result<(Option<bool>, String), String> {
    match g.kind.as_str() {
        "regex" => {
            let p = Pattern::new(g.pattern.as_deref().unwrap_or(""), &g.flags)?;
            let text = text_for(g.target.as_ref(), run)?;
            let how = g.matching.as_deref().unwrap_or("contains");
            let passed = match how {
                "contains" => p.is_match(&text),
                "not_contains" => !p.is_match(&text),
                n => {
                    let want: usize = n
                        .strip_prefix("count:")
                        .and_then(|c| c.parse().ok())
                        .ok_or_else(|| {
                            format!("match {n:?} is not contains, not_contains or count:N")
                        })?;
                    p.count(&text) == want
                }
            };
            Ok((
                Some(passed),
                format!("{how} {:?}", g.pattern.as_deref().unwrap_or("")),
            ))
        }
        "file_exists" => {
            let glob = glob_regex(g.path.as_deref().unwrap_or(""))?;
            let found = run.created.iter().any(|p| glob.is_match(p));
            let want = g.exists.unwrap_or(true);
            Ok((Some(found == want), format!("created {found}, want {want}")))
        }
        "tool_used" => {
            let tool = g.tool.as_deref().unwrap_or("");
            let inputs = tool_inputs(tool, skill, run);
            let n = match (tool, &g.input_match) {
                ("Skill", _) | (_, None) => inputs.len(),
                (_, Some(m)) => {
                    let p = Pattern::new(m, "")?;
                    inputs.iter().filter(|i| p.is_match(i)).count()
                }
            };
            let min = g.min.unwrap_or(1);
            let ok = n >= min && g.max.is_none_or(|max| n <= max);
            Ok((Some(ok), format!("{tool} matched {n} time(s)")))
        }
        "llm" => {
            let text = text_for(g.focus.as_ref(), run)?;
            judge_one(g.criteria.as_deref().unwrap_or(""), &text, judge)
        }
        other => Err(format!("grader type {other:?} is not supported for Codex")),
    }
}

fn glob_regex(glob: &str) -> Result<Regex, String> {
    let mut re = String::from("^");
    let mut chars = glob.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '*' if chars.peek() == Some(&'*') => {
                chars.next();
                if chars.peek() == Some(&'/') {
                    chars.next();
                }
                re.push_str("(?:.*/)?");
            }
            '*' => re.push_str("[^/]*"),
            '?' => re.push_str("[^/]"),
            c => re.push_str(&regex::escape(&c.to_string())),
        }
    }
    re.push('$');
    Regex::new(&re).map_err(|e| format!("path {glob:?}: {e}"))
}

fn judge_one(
    criteria: &str,
    text: &str,
    judge: &mut Judge,
) -> Result<(Option<bool>, String), String> {
    if judge.dry {
        return Ok((None, "dry run: not judged".into()));
    }
    if judge.spent >= judge.cap {
        return Ok((
            None,
            format!(
                "not judged: judge spend {:.4} USD reached the cap",
                judge.spent
            ),
        ));
    }
    let text = if text.chars().count() > JUDGE_MAX_CHARS {
        let head: String = text.chars().take(JUDGE_MAX_CHARS / 2).collect();
        let tail: String = text
            .chars()
            .rev()
            .take(JUDGE_MAX_CHARS / 2)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        format!("{head}\n[...]\n{tail}")
    } else {
        text.to_owned()
    };
    let prompt = format!(
        "Criterion:\n{criteria}\n\nAgent output:\n{text}\n\nRespond with exactly one word: PASS or FAIL."
    );
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let remaining = (judge.cap - judge.spent).max(0.01);
    let out = run_with_input(
        Command::new("claude")
            .args([
                "-p",
                "--model",
                "haiku",
                "--tools",
                "",
                "--setting-sources",
                "",
                "--strict-mcp-config",
            ])
            .args([
                "--system-prompt",
                "You grade a coding agent's output against one criterion.",
            ])
            .args(["--output-format", "json", "--no-session-persistence"])
            .args(["--max-budget-usd", &format!("{:.4}", remaining.min(0.25))])
            .current_dir(dir.path()),
        &prompt,
        Duration::from_secs(180),
    )?;
    let v: serde_json::Value =
        serde_json::from_str(&out).map_err(|e| format!("judge output is not JSON ({e}): {out}"))?;
    judge.spent += v["total_cost_usd"].as_f64().unwrap_or(0.0);
    let answer = v["result"]
        .as_str()
        .unwrap_or("")
        .trim()
        .to_ascii_uppercase();
    Ok((Some(answer.starts_with("PASS")), format!("judge: {answer}")))
}

fn run_with_input(cmd: &mut Command, input: &str, limit: Duration) -> Result<String, String> {
    use std::io::Write as _;
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("could not start {}: {e}", cmd.get_program().display()))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(input.as_bytes())
            .map_err(|e| e.to_string())?;
    }
    let out = wait(child, limit)?;
    Ok(out)
}

/// Wait for `child`, killing it after `limit`; return its stdout.
fn wait(mut child: std::process::Child, limit: Duration) -> Result<String, String> {
    use std::io::Read as _;
    let mut stdout = child.stdout.take().ok_or("no stdout")?;
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = stdout.read_to_string(&mut s);
        s
    });
    let start = Instant::now();
    loop {
        if child.try_wait().map_err(|e| e.to_string())?.is_some() {
            break;
        }
        if start.elapsed() > limit {
            let _ = child.kill();
            let _ = child.wait();
            let out = reader.join().unwrap_or_default();
            return Err(format!("timed out after {}s\n{out}", limit.as_secs()));
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    Ok(reader.join().unwrap_or_default())
}

fn listing(dir: &Path) -> Vec<String> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for e in entries.flatten() {
            let p = e.path();
            if p.file_name().is_some_and(|n| n == ".git") {
                continue;
            }
            if p.is_dir() {
                walk(root, &p, out);
            } else if let Ok(rel) = p.strip_prefix(root) {
                out.push(rel.to_string_lossy().into_owned());
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort();
    out
}

fn copy_dir(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::create_dir_all(to).map_err(|e| format!("{}: {e}", to.display()))?;
    for e in std::fs::read_dir(from)
        .map_err(|e| format!("{}: {e}", from.display()))?
        .flatten()
    {
        let (src, dst) = (e.path(), to.join(e.file_name()));
        if src.is_dir() {
            copy_dir(&src, &dst)?;
        } else {
            std::fs::copy(&src, &dst).map_err(|e| format!("{}: {e}", src.display()))?;
        }
    }
    Ok(())
}

fn sh(cmd: &mut Command) -> Result<(), String> {
    let o = cmd
        .output()
        .map_err(|e| format!("{}: {e}", cmd.get_program().display()))?;
    if o.status.success() {
        Ok(())
    } else {
        Err(format!(
            "{} {:?} exited {}: {}",
            cmd.get_program().display(),
            cmd.get_args().collect::<Vec<_>>(),
            o.status,
            String::from_utf8_lossy(&o.stderr)
        ))
    }
}

/// Run one case in one arm. With `dry`, build everything and print the
/// Codex command instead of running it.
fn run_case(
    case: &Case,
    with_skills: bool,
    root: &Path,
    codex_auth: &Path,
    dry: bool,
) -> Result<Run, String> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let (home, codex_home, work) = (
        tmp.path().join("home"),
        tmp.path().join("codex"),
        tmp.path().join("work"),
    );
    for d in [&home, &codex_home, &work] {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    if with_skills {
        copy_dir(&root.join("skills"), &home.join(".agents/skills"))?;
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(codex_auth, codex_home.join("auth.json"))
        .map_err(|e| e.to_string())?;
    std::fs::write(codex_home.join("config.toml"), "").map_err(|e| e.to_string())?;
    let git_env = |c: &mut Command| {
        c.current_dir(&work)
            .env("HOME", &home)
            .env("GIT_CONFIG_NOSYSTEM", "1");
    };
    // Codex's workspace-write sandbox makes a `.git` directory inside the
    // workspace read-only, which refuses every branch, commit and worktree.
    // The repo's git dir lives beside the workspace and is granted with
    // `--add-dir`; the scaffold's own `git init` re-initialises it.
    let git_dir = tmp.path().join("gitdir");
    let mut init = Command::new("git");
    init.args(["init", "-q", "-b", "main", "--separate-git-dir"])
        .arg(&git_dir)
        .arg(&work);
    git_env(&mut init);
    sh(&mut init)?;
    if let Some(script) = &case.context.scaffold_script {
        let mut c = Command::new("bash");
        c.arg(case.dir.join(script));
        git_env(&mut c);
        sh(&mut c)?;
    }
    let before = listing(&work);
    let last = tmp.path().join("last.txt");
    let mut cmd = Command::new("codex");
    cmd.args([
        "exec",
        "--json",
        "--ephemeral",
        "--skip-git-repo-check",
        "-s",
        "workspace-write",
    ])
    .arg("-C")
    .arg(&work)
    .arg("-o")
    .arg(&last)
    .arg("--add-dir")
    .arg(&git_dir);
    for d in &case.context.add_dirs {
        cmd.arg("--add-dir").arg(case.dir.join(d));
    }
    cmd.arg(&case.execution.prompt)
        .env("HOME", &home)
        .env("CODEX_HOME", &codex_home)
        .current_dir(&work)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut run = Run {
        work: work.clone(),
        ..Run::default()
    };
    if dry {
        println!(
            "  dry run: HOME={} CODEX_HOME={} codex {}",
            home.display(),
            codex_home.display(),
            cmd.get_args()
                .map(|a| a.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join(" ")
        );
    } else {
        let child = cmd
            .spawn()
            .map_err(|e| format!("could not start codex: {e}"))?;
        match wait(child, Duration::from_secs(case.execution.timeout_seconds)) {
            Ok(out) => parse_events(&out, &mut run),
            Err(e) => {
                parse_events(&e, &mut run);
                run.error = Some(e.lines().next().unwrap_or("").to_owned());
            }
        }
        if let Ok(t) = std::fs::read_to_string(&last)
            && !t.trim().is_empty()
        {
            run.last_message = t;
        }
    }
    run.created = listing(&work)
        .into_iter()
        .filter(|p| !before.contains(p))
        .collect();
    run.scratch = Some(tmp);
    Ok(run)
}

fn score(v: &[Verdict]) -> f64 {
    let total: f64 = v.iter().filter(|x| x.scored).map(|x| x.weight).sum();
    if total == 0.0 {
        return 1.0;
    }
    v.iter()
        .filter(|x| x.scored && x.passed == Some(true))
        .map(|x| x.weight)
        .fold(0.0, |a, b| a + b)
        / total
}

/// `cargo xtask eval-codex [--tag <tag>] [--case <name>] [--judge-max-usd <usd>] [--dry-run]`
pub fn main(root: &Path, args: &[&str]) -> Result<String, String> {
    let Args {
        tag,
        only,
        cap,
        dry,
    } = Args::parse(args)?;
    main_with(root, tag, only, cap, dry)
}

struct Args<'a> {
    tag: Option<&'a str>,
    only: Option<&'a str>,
    cap: f64,
    dry: bool,
}

impl<'a> Args<'a> {
    fn parse(args: &[&'a str]) -> Result<Self, String> {
        let mut tag = None;
        let mut only = None;
        let mut cap = 1.0;
        let mut dry = false;
        let mut it = args.iter();
        while let Some(a) = it.next() {
            match *a {
                "--tag" => tag = it.next().copied(),
                "--case" => only = it.next().copied(),
                "--judge-max-usd" => {
                    cap = it
                        .next()
                        .and_then(|v| v.parse().ok())
                        .ok_or("--judge-max-usd takes a number")?;
                }
                "--dry-run" => dry = true,
                other => return Err(format!("eval-codex: unknown argument {other:?}")),
            }
        }
        Ok(Self {
            tag,
            only,
            cap,
            dry,
        })
    }
}

fn main_with(
    root: &Path,
    tag: Option<&str>,
    only: Option<&str>,
    cap: f64,
    dry: bool,
) -> Result<String, String> {
    let cases: Vec<Case> = load_cases(&root.join("evals"))?
        .into_iter()
        .filter(|c| tag.is_none_or(|t| c.tags.iter().any(|x| x == t)))
        .filter(|c| only.is_none_or(|n| c.name == n))
        .collect();
    if cases.is_empty() {
        return Err("eval-codex: no cases match".into());
    }
    let codex_auth = std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| Path::new(&h).join(".codex")))
        .ok_or("eval-codex: neither CODEX_HOME nor HOME is set")?
        .join("auth.json");
    if !dry && !codex_auth.exists() {
        return Err(format!(
            "eval-codex: no Codex login at {}\nwhy: each run links that login into its own CODEX_HOME\nfix: codex login, then re-run",
            codex_auth.display()
        ));
    }
    let version = Command::new("codex").arg("--version").output().map_or_else(
        |_| "codex (not found)".into(),
        |o| String::from_utf8_lossy(&o.stdout).trim().to_owned(),
    );
    let mut judge = Judge {
        spent: 0.0,
        cap,
        dry,
    };
    let mut rows = Vec::new();
    let mut detail = BTreeMap::new();
    for case in &cases {
        let mut arm_scores = Vec::new();
        for with in [true, false] {
            let arm = if with { "with" } else { "without" };
            eprintln!("eval-codex: {} ({arm})", case.name);
            let run = run_case(case, with, root, &codex_auth, dry)?;
            let v = grade(case, &run, &mut judge);
            let s = score(&v);
            for x in &v {
                eprintln!(
                    "  {:<24} {:<5} {}{}",
                    x.name,
                    match x.passed {
                        Some(true) => "pass",
                        Some(false) => "fail",
                        None => "-",
                    },
                    x.why,
                    if x.scored { "" } else { " (not scored)" }
                );
            }
            detail.insert(
                format!("{}/{arm}", case.name),
                serde_json::json!({
                    "score": s,
                    "error": run.error,
                    "commands": run.commands,
                    "last_message": run.last_message,
                    "graders": v.iter().map(|x| serde_json::json!({
                        "name": x.name, "passed": x.passed, "weight": x.weight, "scored": x.scored, "why": x.why,
                    })).collect::<Vec<_>>(),
                }),
            );
            arm_scores.push(s);
        }
        rows.push((case.name.clone(), arm_scores[0], arm_scores[1]));
    }
    let mut out = table(&version, judge.spent, cap, &rows);
    if !dry {
        let dir = root
            .join("evals/results")
            .join(format!("codex-{}", std::process::id()));
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let file = dir.join("results.json");
        let body = serde_json::json!({
            "harness": version,
            "judge_spend_usd": judge.spent,
            "cases": detail,
        });
        std::fs::write(
            &file,
            serde_json::to_string_pretty(&body).unwrap_or_default(),
        )
        .map_err(|e| e.to_string())?;
        let _ = write!(out, "\nresults: {}", file.display());
    }
    Ok(out)
}

/// The scores table: one row per case, then the mean.
fn table(version: &str, spent: f64, cap: f64, rows: &[(String, f64, f64)]) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "{version}; judge claude haiku, judge spend {spent:.4} USD (cap {cap})"
    );
    let _ = writeln!(
        out,
        "{:<44} {:>6} {:>8} {:>6}",
        "case", "with", "without", "delta"
    );
    for (n, w, wo) in rows {
        let _ = writeln!(out, "{n:<44} {w:>6.2} {wo:>8.2} {:>+6.2}", w - wo);
    }
    #[allow(clippy::cast_precision_loss)]
    let n = rows.len() as f64;
    let (mw, mwo) = (
        rows.iter().map(|r| r.1).sum::<f64>() / n,
        rows.iter().map(|r| r.2).sum::<f64>() / n,
    );
    let _ = write!(
        out,
        "{:<44} {mw:>6.2} {mwo:>8.2} {:>+6.2}",
        "mean",
        mw - mwo
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .unwrap()
            .to_path_buf()
    }

    #[test]
    fn every_case_in_the_repo_loads_and_its_patterns_compile() {
        let cases = load_cases(&root().join("evals")).unwrap();
        assert!(cases.len() >= 21, "{} cases", cases.len());
        for c in &cases {
            for g in &c.graders {
                if let Some(p) = &g.pattern {
                    Pattern::new(p, &g.flags).unwrap_or_else(|e| panic!("{}: {e}", c.name));
                }
                if let Some(p) = &g.input_match {
                    Pattern::new(p, "").unwrap_or_else(|e| panic!("{}: {e}", c.name));
                }
                assert!(
                    matches!(
                        g.kind.as_str(),
                        "regex" | "file_exists" | "tool_used" | "llm"
                    ),
                    "{}: {}",
                    c.name,
                    g.kind
                );
            }
            if let Some(s) = &c.context.scaffold_script {
                assert!(c.dir.join(s).is_file(), "{}: {s}", c.name);
            }
        }
    }

    #[test]
    fn lookahead_runs_read_as_all_of() {
        let p = Pattern::new(r"^(?=[\s\S]*QUEUE_URL)(?=[\s\S]*TZ_(NAME))", "").unwrap();
        assert!(p.is_match("TZ_NAME: x\nQUEUE_URL: y"));
        assert!(!p.is_match("QUEUE_URL: y"));
        assert!(
            Pattern::new("login: ok", "")
                .unwrap()
                .is_match("echo 'login: ok'")
        );
    }

    const EVENTS: &str = r#"{"type": "thread.started", "thread_id": "t"}
{"type": "item.completed", "item": {"id": "item_0", "type": "agent_message", "text": "Reading the skill."}}
{"type": "item.completed", "item": {"id": "item_1", "type": "command_execution", "command": "/bin/bash -lc 'cat /h/.agents/skills/bus/SKILL.md'", "aggregated_output": "", "exit_code": 0, "status": "completed"}}
{"type": "item.completed", "item": {"id": "item_2", "type": "command_execution", "command": "/bin/bash -lc 'foremain bus post warn \"claiming 0042\"'", "aggregated_output": "posted", "exit_code": 0, "status": "completed"}}
{"type": "item.completed", "item": {"id": "item_3", "type": "agent_message", "text": "Posted the claim for 0042."}}
{"type": "turn.completed", "usage": {"input_tokens": 1, "output_tokens": 1}}"#;

    fn grader(yaml: &str) -> Grader {
        serde_norway::from_str(yaml).unwrap()
    }

    #[test]
    fn codex_events_grade_like_claude_tool_calls() {
        let mut run = Run::default();
        parse_events(EVENTS, &mut run);
        assert_eq!(run.commands.len(), 2);
        assert_eq!(run.last_message, "Posted the claim for 0042.");
        let case = Case {
            name: "bus-claim".into(),
            tags: vec!["bus".into()],
            context: Context::default(),
            execution: Execution {
                prompt: "x".into(),
                timeout_seconds: 1,
            },
            graders: vec![
                grader("{name: fired, type: tool_used, tool: Skill}"),
                grader(
                    r"{name: post, type: tool_used, tool: Bash, input_match: 'foremain\s+bus\s+post', arm: both}",
                ),
                grader(
                    r"{name: no-issue, type: tool_used, tool: Bash, input_match: 'gh\s+issue', min: 0, max: 0, arm: both}",
                ),
                grader("{name: says, type: regex, pattern: '0042'}"),
                grader(
                    "{name: quiet, type: regex, pattern: 'error', flags: i, match: not_contains}",
                ),
                grader("{name: rubric, type: llm, criteria: 'claims 0042', weight: 2}"),
            ],
            dir: PathBuf::new(),
        };
        let mut judge = Judge {
            spent: 0.0,
            cap: 1.0,
            dry: true,
        };
        let v = grade(&case, &run, &mut judge);
        let got: Vec<_> = v
            .iter()
            .map(|x| (x.name.as_str(), x.passed, x.scored))
            .collect();
        assert_eq!(
            got,
            vec![
                ("fired", Some(true), false),
                ("post", Some(true), true),
                ("no-issue", Some(true), true),
                ("says", Some(true), true),
                ("quiet", Some(true), true),
                ("rubric", None, true),
            ]
        );
        // Unjudged counts as a fail: 4 of 6 scored weight.
        assert!((score(&v) - 4.0 / 6.0).abs() < 1e-9);
    }

    #[test]
    fn the_judge_stops_at_its_cap() {
        let mut judge = Judge {
            spent: 1.0,
            cap: 1.0,
            dry: false,
        };
        let (p, why) = judge_one("x", "y", &mut judge).unwrap();
        assert_eq!(p, None);
        assert!(why.contains("reached the cap"), "{why}");
    }

    #[test]
    fn globs_match_created_paths() {
        let g = glob_regex("**/e2e-env.yaml").unwrap();
        assert!(g.is_match("e2e-env.yaml"));
        assert!(g.is_match("a/b/e2e-env.yaml"));
        assert!(!g.is_match("e2e-env.yml"));
    }
}
