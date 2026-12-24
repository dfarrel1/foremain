//! The deterministic half of the daily inchworm review (design 15.10): read
//! the window's records into one Markdown bundle. It reads; it never judges.
//! The judgment is the model run over its output.
//!
//! A source that fails is written as `SOURCE FAILED` and the bundle is still
//! written: a category the review could not see is itself a finding.

use std::collections::{BTreeMap, HashMap};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

use foremain_sys::fsx::mtime;
use foremain_sys::proc::Outcome;
use serde::Deserialize;
use serde_json::Value;

/// One source of the bundle, as the config declares it. `kind` picks which
/// fields are read.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Source {
    /// The heading in the bundle.
    pub name: String,
    /// `otel`, `command`, `file`, `jobs`, `transcripts` or `bus`.
    pub kind: String,
    /// `command`: a shell command (`sh -c`).
    pub run: Option<String>,
    /// `file`: a path; `{date}` is today's UTC date.
    pub path: Option<String>,
    /// `jobs`: a directory with one folder per job.
    pub dir: Option<String>,
    /// `transcripts`: a glob of session transcripts (`*` and `?` within a
    /// path component).
    pub glob: Option<String>,
    /// `bus`: the bus name [default: the review's bus].
    pub bus: Option<String>,
    /// `otel`: the saved queries to run [default: all].
    pub queries: Vec<String>,
    /// `otel`: the window in days [default: the review window, rounded up].
    pub days: Option<u32>,
    /// `command`: seconds before it is killed [default 300].
    pub timeout: Option<u64>,
    /// Bytes kept of the source's text.
    pub max_bytes: Option<usize>,
    /// `transcripts`: a shell call this long or longer is listed [default 60].
    pub long_seconds: Option<u64>,
    /// `transcripts`: no record for this long is an idle gap [default 1800].
    pub idle_gap_seconds: Option<u64>,
    /// `bus`: characters kept of an `info` message [default 220].
    pub info_chars: Option<usize>,
}

/// What every source reads against.
#[derive(Debug, Clone)]
pub struct Window {
    /// Start, Unix seconds.
    pub since: i64,
    /// End (now), Unix seconds.
    pub now: i64,
    /// Home directory, for `~`.
    pub home: PathBuf,
    /// This computer's name.
    pub host: String,
    /// The review's bus, the default for a `bus` source.
    pub bus: Option<String>,
    /// The `ClickHouse` base URL an `otel` source queries.
    pub otel_url: String,
}

impl Window {
    /// Today's UTC date, `YYYY-MM-DD`.
    pub fn date(&self) -> String {
        utc(self.now)[..10].to_owned()
    }

    /// `p` with a leading `~` and `{date}` expanded.
    pub fn expand(&self, p: &str) -> PathBuf {
        expand(p, &self.home, &self.date())
    }
}

/// `p` with a leading `~/` (or a bare `~`) under `home` and `{date}` replaced.
pub fn expand(p: &str, home: &Path, date: &str) -> PathBuf {
    let p = p.replace("{date}", date);
    if p == "~" {
        return home.to_path_buf();
    }
    match p.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None => PathBuf::from(p),
    }
}

/// `YYYY-MM-DD HH:MMZ`.
pub fn iso(ts: i64) -> String {
    let s = utc(ts);
    format!("{} {}Z", &s[..10], &s[11..16])
}

fn utc(ts: i64) -> String {
    foremain_core::time::utc_seconds(ts)
}

/// `text` cut to at most `n` bytes on a character boundary, with a note.
pub fn clip(text: &str, n: usize) -> String {
    if text.len() <= n {
        return text.to_owned();
    }
    let mut end = n;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!(
        "{}\n[... clipped at {n} bytes of {}]",
        &text[..end],
        text.len()
    )
}

/// The default sources when the config lists none: the token report, the
/// session transcripts of Claude Code, and the bus when one is known.
pub fn default_sources(bus: Option<&str>) -> Vec<Source> {
    let mut v = vec![
        Source {
            name: "Token report (saved queries)".into(),
            kind: "otel".into(),
            max_bytes: Some(40_000),
            ..Source::default()
        },
        Source {
            name: "Session transcripts".into(),
            kind: "transcripts".into(),
            glob: Some("~/.claude/projects/*/*.jsonl".into()),
            max_bytes: Some(90_000),
            ..Source::default()
        },
    ];
    if bus.is_some() {
        v.push(Source {
            name: "Bus history".into(),
            kind: "bus".into(),
            max_bytes: Some(60_000),
            ..Source::default()
        });
    }
    v
}

/// The bundle: a header and one section per source.
pub fn bundle(sources: &[Source], w: &Window) -> String {
    let mut parts = vec![
        "# Inchworm review bundle".to_owned(),
        String::new(),
        format!(
            "Window {} to {} on {}. Collected, not judged.",
            iso(w.since),
            iso(w.now),
            w.host
        ),
        String::new(),
    ];
    for s in sources {
        let t = Instant::now();
        let (body, status) = match one(s, w) {
            Ok(b) => (b, "ok"),
            Err(e) => (format!("SOURCE FAILED: {e}"), "failed"),
        };
        parts.push(format!(
            "## {} ({}, {status}, {} s)",
            s.name,
            s.kind,
            t.elapsed().as_secs()
        ));
        parts.push(String::new());
        parts.push(body);
        parts.push(String::new());
    }
    parts.join("\n")
}

fn one(s: &Source, w: &Window) -> Result<String, String> {
    match s.kind.as_str() {
        "otel" => otel(s, w),
        "command" => command(s, w),
        "file" => file(s, w),
        "jobs" => jobs(s, w),
        "transcripts" => transcripts(s, w),
        "bus" => bus(s, w),
        k => Err(format!(
            "unknown kind `{k}` (otel, command, file, jobs, transcripts, bus)"
        )),
    }
}

fn need<'a>(v: Option<&'a String>, key: &str, kind: &str) -> Result<&'a str, String> {
    v.map(String::as_str)
        .filter(|x| !x.trim().is_empty())
        .ok_or_else(|| format!("a `{kind}` source needs `{key}`"))
}

// ── otel: the saved queries, run in-process ──

fn otel(s: &Source, w: &Window) -> Result<String, String> {
    let secs = (w.now - w.since).max(1);
    let days = s
        .days
        .unwrap_or_else(|| u32::try_from((secs + 86_399) / 86_400).unwrap_or(1).max(1));
    let base = &w.otel_url;
    let mut out = Vec::new();
    let (mut ran, mut failed) = (0, Vec::new());
    for (name, about, sql) in crate::otel::report::QUERIES {
        if !s.queries.is_empty() && !s.queries.iter().any(|q| q == name) {
            continue;
        }
        ran += 1;
        out.push(format!("### {name}: {about} (last {days} days)"));
        out.push(String::new());
        match crate::otel::report::run_query(base, sql, days, "PrettyCompactMonoBlock") {
            Ok(t) if t.trim().is_empty() => out.push("no rows".into()),
            Ok(t) => out.push(format!("```\n{}\n```", t.trim_end())),
            Err(e) => {
                out.push(format!("query failed: {e}"));
                failed.push(e);
            }
        }
        out.push(String::new());
    }
    if ran == 0 {
        return Err(format!("no saved query matches {:?}", s.queries));
    }
    if failed.len() == ran {
        return Err(format!(
            "every query failed; first: {} (the store at {base}; set FOREMAIN_CLICKHOUSE_URL)",
            failed[0]
        ));
    }
    Ok(clip(&out.join("\n"), s.max_bytes.unwrap_or(40_000)))
}

// ── command and file ──

fn command(src: &Source, win: &Window) -> Result<String, String> {
    let run = need(src.run.as_ref(), "run", "command")?;
    let outcome = foremain_sys::proc::Cmd::new("sh")
        .args(["-c", run])
        .dir(Some(&win.home))
        .env("FOREMAIN_REVIEW_SINCE", utc(win.since))
        .timeout(Duration::from_secs(src.timeout.unwrap_or(300)))
        .run();
    let (code, text) = match outcome {
        Outcome::Success(o) => (0, o.stdout),
        Outcome::Failed(o) => {
            let tail: String = {
                let err = o.stderr.trim_end();
                let start = err.len().saturating_sub(2000);
                let mut at = start;
                while !err.is_char_boundary(at) {
                    at += 1;
                }
                err[at..].to_owned()
            };
            (
                o.code.unwrap_or(-1),
                format!("{}\n[stderr]\n{tail}", o.stdout),
            )
        }
        Outcome::NotFound => return Err("sh not found".into()),
        Outcome::TimedOut(d) => return Err(format!("timed out after {} s", d.as_secs())),
        Outcome::Error(e) => return Err(e.to_string()),
    };
    Ok(format!(
        "exit {code}\n\n```\n{}\n```",
        clip(&text, src.max_bytes.unwrap_or(30_000))
    ))
}

fn file(s: &Source, w: &Window) -> Result<String, String> {
    let p = w.expand(need(s.path.as_ref(), "path", "file")?);
    let t = std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    Ok(format!(
        "`{}`\n\n{}",
        p.display(),
        clip(&String::from_utf8_lossy(&t), s.max_bytes.unwrap_or(30_000))
    ))
}

// ── jobs: a runner's per-job folders ──

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        let is_dir = e.file_type().is_ok_and(|t| t.is_dir());
        out.push(p.clone());
        if is_dir {
            walk(&p, out);
        }
    }
}

fn short(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// One job folder: (result, failing step, why). Reads the last `result.json`
/// under it; without one, the job's `exit` file (at its root or under
/// `record/`) and the last line of `run.log`. With neither, "no result".
pub fn job_summary(d: &Path) -> (String, String, String) {
    let mut all = Vec::new();
    walk(d, &mut all);
    let mut res: Vec<&PathBuf> = all
        .iter()
        .filter(|p| p.file_name().is_some_and(|n| n == "result.json"))
        .collect();
    res.sort();
    let Some(last) = res.last() else {
        let tail = std::fs::read(d.join("run.log")).ok().map_or_default(|b| {
            let from = b.len().saturating_sub(300);
            String::from_utf8_lossy(&b[from..])
                .trim()
                .lines()
                .last()
                .unwrap_or("")
                .to_owned()
        });
        let code = [d.join("exit"), d.join("record/exit")]
            .iter()
            .find_map(|p| std::fs::read_to_string(p).ok())
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        return match code.as_deref() {
            Some("0") => ("pass".into(), String::new(), short(&tail, 160)),
            Some(c) => (
                "fail".into(),
                String::new(),
                short(&format!("exit {c}; {tail}"), 160),
            ),
            None => ("no result".into(), String::new(), short(&tail, 160)),
        };
    };
    let r: Value = match std::fs::read(last)
        .map_err(|e| e.to_string())
        .and_then(|b| serde_json::from_slice(&b).map_err(|e| e.to_string()))
    {
        Ok(v) => v,
        Err(e) => return ("unreadable result".into(), String::new(), short(&e, 120)),
    };
    let text = |v: Option<&Value>| match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(o) => o.to_string(),
    };
    if let Some(b) = r.get("steps").and_then(Value::as_array).and_then(|s| {
        s.iter()
            .find(|x| x.get("ok").and_then(Value::as_bool) == Some(false))
    }) {
        return (
            "fail".into(),
            text(b.get("step")),
            short(&text(b.get("why")), 200),
        );
    }
    let ok = r
        .get("ok")
        .or_else(|| r.get("passed"))
        .and_then(Value::as_bool)
        .unwrap_or(true);
    (
        if ok { "pass" } else { "fail" }.into(),
        String::new(),
        short(&text(r.get("why")), 200),
    )
}

/// Runs of seven or more hex digits, and runs of digits, as `#`, so the
/// same failure with another id or count compares equal.
pub fn mask_numbers(s: &str) -> String {
    let b: Vec<char> = s.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < b.len() {
        let hex = b[i..]
            .iter()
            .take_while(|c| c.is_ascii_digit() || ('a'..='f').contains(*c))
            .count();
        if hex >= 7 {
            out.push('#');
            i += hex;
        } else if b[i].is_ascii_digit() {
            out.push('#');
            i += b[i..].iter().take_while(|c| c.is_ascii_digit()).count();
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    out
}

/// A job name without a trailing `-<number>`.
pub fn stem(name: &str) -> &str {
    match name.rsplit_once('-') {
        Some((head, n)) if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) => head,
        _ => name,
    }
}

fn jobs(s: &Source, w: &Window) -> Result<String, String> {
    let root = w.expand(need(s.dir.as_ref(), "dir", "jobs")?);
    let rd = std::fs::read_dir(&root).map_err(|e| format!("{}: {e}", root.display()))?;
    let mut dirs: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    let mut rows = Vec::new();
    for d in dirs {
        let mut all = vec![d.clone()];
        walk(&d, &mut all);
        let mt = all.iter().filter_map(|p| mtime(p)).max().unwrap_or(0);
        if mt < w.since {
            continue;
        }
        let name = d
            .file_name()
            .map_or_default(|n| n.to_string_lossy().into_owned());
        let (state, step, why) = job_summary(&d);
        rows.push((mt, name, state, step, why));
    }
    rows.sort();
    Ok(jobs_text(&root, &rows))
}

/// The jobs section from its rows: (last write, job, result, step, why).
pub fn jobs_text(root: &Path, rows: &[(i64, String, String, String, String)]) -> String {
    let mut out = vec![
        format!(
            "{} jobs touched in the window under `{}`.",
            rows.len(),
            root.display()
        ),
        String::new(),
        "| Last write | Job | Result | Failing step | Why |".into(),
        "|---|---|---|---|---|".into(),
    ];
    for (mt, name, state, step, why) in rows {
        out.push(format!(
            "| {} | {name} | {state} | {step} | {} |",
            iso(*mt),
            why.replace('|', "/")
        ));
    }
    let mut groups: BTreeMap<(String, String, String), Vec<&str>> = BTreeMap::new();
    let mut order = Vec::new();
    for (_, name, state, step, why) in rows {
        if state != "pass" {
            let k = (state.clone(), step.clone(), mask_numbers(why));
            if !groups.contains_key(&k) {
                order.push(k.clone());
            }
            groups.entry(k).or_default().push(name);
        }
    }
    let mut rep: Vec<_> = order
        .iter()
        .filter_map(|k| groups.get(k).filter(|v| v.len() > 1).map(|v| (k, v)))
        .collect();
    rep.sort_by_key(|(_, v)| std::cmp::Reverse(v.len()));
    out.push(String::new());
    out.push("### Same failure more than once (step and reason equal, numbers masked)".into());
    out.push(String::new());
    if rep.is_empty() {
        out.push("none".into());
    }
    for ((state, step, why), names) in rep {
        out.push(format!(
            "- {}x {state}, step `{}`: {} -- {}",
            names.len(),
            if step.is_empty() { "-" } else { step },
            if why.is_empty() {
                "(no reason recorded)"
            } else {
                why
            },
            names.join(", ")
        ));
    }
    let mut stems: Vec<(&str, usize)> = Vec::new();
    for (_, n, ..) in rows {
        let st = stem(n);
        match stems.iter_mut().find(|(s, _)| *s == st) {
            Some(e) => e.1 += 1,
            None => stems.push((st, 1)),
        }
    }
    stems.sort_by_key(|(_, c)| std::cmp::Reverse(*c));
    out.push(String::new());
    out.push("### Job names submitted more than once (trailing -N removed)".into());
    out.push(String::new());
    let many: Vec<String> = stems
        .iter()
        .filter(|(_, c)| *c > 1)
        .map(|(n, c)| format!("- {n}: {c}"))
        .collect();
    if many.is_empty() {
        out.push("none".into());
    }
    out.extend(many);
    out.join("\n")
}

// ── transcripts ──

/// `pattern` expanded: `*` and `?` match within one path component, and,
/// as in a shell, never match a leading dot.
pub fn glob(pattern: &Path) -> Vec<PathBuf> {
    let mut cur = vec![PathBuf::new()];
    for c in pattern.components() {
        let part = c.as_os_str().to_string_lossy();
        if !matches!(c, Component::Normal(_)) || !part.contains(['*', '?']) {
            for p in &mut cur {
                p.push(c.as_os_str());
            }
            continue;
        }
        let mut next = Vec::new();
        for base in &cur {
            let Ok(rd) = std::fs::read_dir(if base.as_os_str().is_empty() {
                Path::new(".")
            } else {
                base
            }) else {
                continue;
            };
            let mut names: Vec<String> = rd
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| (!n.starts_with('.') || part.starts_with('.')) && wild(&part, n))
                .collect();
            names.sort();
            next.extend(names.into_iter().map(|n| base.join(n)));
        }
        cur = next;
    }
    cur.retain(|p| p.exists());
    cur
}

fn wild(pat: &str, s: &str) -> bool {
    let (p, t): (Vec<char>, Vec<char>) = (pat.chars().collect(), s.chars().collect());
    let (mut pi, mut ti, mut star, mut mark) = (0, 0, None, 0);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(sp) = star {
            pi = sp + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|c| *c == '*')
}

/// Whitespace collapsed.
pub fn norm_cmd(c: &str) -> String {
    c.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn has_word(s: &str, w: &str) -> bool {
    s.match_indices(w).any(|(i, _)| {
        let before = s[..i].chars().next_back();
        let after = s[i + w.len()..].chars().next();
        let edge = |c: Option<char>| c.is_none_or(|c| !(c.is_alphanumeric() || c == '_'));
        edge(before) && edge(after)
    })
}

/// A shell call that waits: a loop (`until`, `while`, or `for` over
/// `$(seq ...)`) that sleeps, a `for`-over-`seq` loop that polls and breaks
/// out (a bus tail, a file test), a `watch*.sh` script, or a bare `sleep`.
/// Judged on the whole command: the sleep of a long loop is often past the
/// part a listing shows.
pub fn is_wait(cmd: &str) -> bool {
    let c = norm_cmd(cmd);
    let seq_loop = has_word(&c, "for") && c.contains("in $(seq");
    let looped = has_word(&c, "until") || has_word(&c, "while") || seq_loop;
    let sleeps = has_word(&c, "sleep");
    let polls = has_word(&c, "break")
        && (c.contains("bus tail") || c.contains("[ -f ") || c.contains("test -f "));
    let watch_script = c.split_whitespace().any(|w| {
        let name = w.rsplit('/').next().unwrap_or(w);
        name.starts_with("watch")
            && Path::new(name)
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("sh"))
    });
    let bare_sleep = c
        .strip_prefix("sleep ")
        .is_some_and(|r| r.starts_with(|ch: char| ch.is_ascii_digit()));
    (looped && sleeps) || (seq_loop && polls) || watch_script || bare_sleep
}

/// One finished shell call.
#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    /// When it was asked for, Unix seconds.
    pub at: f64,
    /// How long until its result, seconds.
    pub secs: f64,
    /// The command, whitespace collapsed, at most 400 characters.
    pub cmd: String,
    /// The result was an error.
    pub failed: bool,
    /// Judged a wait on the whole command ([`is_wait`]).
    pub wait: bool,
}

/// One session's shell calls and idle gaps in the window.
#[derive(Debug, Clone, PartialEq)]
pub struct Session {
    /// The transcript's file stem; for a helper, its parent's stem.
    pub id: String,
    /// The helper's file stem, when this is a subagent transcript.
    pub helper: Option<String>,
    /// The transcript's folder name.
    pub project: String,
    /// First record in the window.
    pub first: f64,
    /// Last record in the window.
    pub last: f64,
    /// Shell calls.
    pub calls: Vec<Call>,
    /// Gaps with no record: (from, to).
    pub gaps: Vec<(f64, f64)>,
}

fn ts_of(v: &Value) -> Option<f64> {
    let t = foremain_core::time::Timestamp::parse(v.get("timestamp")?.as_str()?)?;
    let (s, n) = t.sort_key();
    #[allow(clippy::cast_precision_loss)]
    Some(s as f64 + f64::from(n) / 1e9)
}

/// What one transcript holds within the window: its shell calls, idle
/// gaps, and first and last record.
pub type Read = (Vec<Call>, Vec<(f64, f64)>, Option<(f64, f64)>);

/// Read one Claude Code transcript's shell calls within the window.
#[allow(clippy::cast_precision_loss)]
pub fn read_transcript(text: &str, since: i64, idle_gap: f64) -> Read {
    let since = since as f64;
    let mut pending: HashMap<String, (f64, String, bool)> = HashMap::new();
    let (mut calls, mut gaps) = (Vec::new(), Vec::new());
    let (mut first, mut last): (Option<f64>, Option<f64>) = (None, None);
    for line in text.lines() {
        if !line.contains("\"timestamp\"") {
            continue;
        }
        let Ok(d) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let Some(ts) = ts_of(&d) else { continue };
        if ts < since {
            continue;
        }
        first.get_or_insert(ts);
        if let Some(l) = last
            && ts - l > idle_gap
        {
            gaps.push((l, ts));
        }
        last = Some(ts);
        let Some(content) = d
            .get("message")
            .and_then(|m| m.get("content"))
            .and_then(Value::as_array)
        else {
            continue;
        };
        for c in content {
            match c.get("type").and_then(Value::as_str) {
                Some("tool_use") if c.get("name").and_then(Value::as_str) == Some("Bash") => {
                    let inp = c.get("input");
                    let cmd = inp
                        .and_then(|i| i.get("command"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let bg = inp
                        .and_then(|i| i.get("run_in_background"))
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    let id = c.get("id").and_then(Value::as_str).unwrap_or("").to_owned();
                    pending.insert(id, (ts, norm_cmd(cmd), bg));
                }
                Some("tool_result") => {
                    let id = c.get("tool_use_id").and_then(Value::as_str).unwrap_or("");
                    if let Some((t0, cmd, _bg)) = pending.remove(id) {
                        let wait = is_wait(&cmd);
                        calls.push(Call {
                            at: t0,
                            secs: ts - t0,
                            cmd: cmd.chars().take(400).collect(),
                            failed: c.get("is_error").and_then(Value::as_bool).unwrap_or(false),
                            wait,
                        });
                    }
                }
                _ => {}
            }
        }
    }
    (calls, gaps, first.zip(last))
}

fn transcripts(s: &Source, w: &Window) -> Result<String, String> {
    let pat = w.expand(need(s.glob.as_ref(), "glob", "transcripts")?);
    let long = s.long_seconds.unwrap_or(60);
    let idle = s.idle_gap_seconds.unwrap_or(1800);
    let mut sessions = Vec::new();
    // Several Claude config directories can share one projects tree (a symlink
    // per account); the glob then lists each transcript once per directory.
    // One real file is one session.
    let mut seen = std::collections::HashSet::new();
    // A session's helpers (subagents) write beside it, in
    // `<session>/subagents/`. They are listed before the age filter: a helper
    // can be newer than its parent.
    let files = glob(&pat).into_iter().flat_map(|p| {
        let id = p
            .file_stem()
            .map_or_default(|n| n.to_string_lossy().into_owned());
        let project = p
            .parent()
            .and_then(Path::file_name)
            .map_or_default(|n| n.to_string_lossy().into_owned());
        let helpers = glob(&p.with_extension("").join("subagents/*.jsonl"));
        std::iter::once((p, None))
            .chain(helpers.into_iter().map(|h| {
                let name = h
                    .file_stem()
                    .map_or_default(|n| n.to_string_lossy().into_owned());
                (h, Some(name))
            }))
            .map(move |(f, helper)| (f, id.clone(), project.clone(), helper))
            .collect::<Vec<_>>()
    });
    #[allow(clippy::cast_precision_loss)]
    for (p, id, project, helper) in files {
        if mtime(&p).is_none_or(|m| m < w.since) {
            continue;
        }
        if !seen.insert(std::fs::canonicalize(&p).unwrap_or_else(|_| p.clone())) {
            continue;
        }
        let Ok(b) = std::fs::read(&p) else { continue };
        let (calls, gaps, span) =
            read_transcript(&String::from_utf8_lossy(&b), w.since, idle as f64);
        if calls.is_empty() && gaps.is_empty() {
            continue;
        }
        let Some((first, last)) = span else { continue };
        sessions.push(Session {
            id,
            helper,
            project,
            first,
            last,
            calls,
            gaps,
        });
    }
    Ok(clip(
        &transcripts_text(&mut sessions, long, idle),
        s.max_bytes.unwrap_or(80_000),
    ))
}

fn tail_chars(s: &str, n: usize) -> &str {
    let count = s.chars().count();
    if count <= n {
        return s;
    }
    let skip = count - n;
    let i = s.char_indices().nth(skip).map_or(0, |(i, _)| i);
    &s[i..]
}

#[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
fn iso_f(t: f64) -> String {
    iso(t as i64)
}

/// The transcripts section from the sessions read.
#[allow(clippy::cast_precision_loss)]
pub fn transcripts_text(sessions: &mut [Session], min_long_secs: u64, idle_s: u64) -> String {
    let min_secs = min_long_secs as f64;
    let mut out = vec![
        format!(
            "{} sessions active in the window. Long = a shell call of {min_long_secs} s or more; idle = no record for {} min or more.",
            sessions.len(),
            idle_s / 60
        ),
        String::new(),
    ];
    let total = |s: &Session| s.calls.iter().map(|c| c.secs).sum::<f64>();
    sessions.sort_by(|a, b| {
        total(b)
            .partial_cmp(&total(a))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let (mut tot_long, mut tot_wait) = (0.0, 0.0);
    let show = |c: &str| short(c, 240).replace('`', "'");
    for s in sessions.iter() {
        let longs: Vec<&Call> = s.calls.iter().filter(|c| c.secs >= min_secs).collect();
        let mut reps: Vec<(&str, usize)> = Vec::new();
        for c in &s.calls {
            match reps.iter_mut().find(|(k, _)| *k == c.cmd) {
                Some(e) => e.1 += 1,
                None => reps.push((&c.cmd, 1)),
            }
        }
        let rep: Vec<(&str, usize)> = reps
            .into_iter()
            .filter(|(k, n)| *n > 1 && s.calls.iter().any(|c| c.cmd == *k && c.secs >= 20.0))
            .collect();
        if longs.is_empty() && rep.is_empty() && s.gaps.is_empty() {
            continue;
        }
        tot_long += longs.iter().map(|c| c.secs).sum::<f64>();
        tot_wait += longs.iter().filter(|c| c.wait).map(|c| c.secs).sum::<f64>();
        out.push(format!(
            "### session {}{} ({})",
            short(&s.id, 8),
            s.helper
                .as_ref()
                .map_or_default(|h| format!(" helper {}", short(h, 60))),
            tail_chars(&s.project, 60)
        ));
        out.push(format!(
            "active {} to {}; {} shell calls, {:.0} min in shell, {} long",
            iso_f(s.first),
            iso_f(s.last),
            s.calls.len(),
            total(s) / 60.0,
            longs.len()
        ));
        let mut by_len = longs.clone();
        by_len.sort_by(|a, b| {
            b.secs
                .partial_cmp(&a.secs)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        for c in by_len.iter().take(12) {
            out.push(format!(
                "- {} {:.1} min{}{}: `{}`",
                iso_f(c.at),
                c.secs / 60.0,
                if c.wait { " WAIT" } else { "" },
                if c.failed { " FAILED" } else { "" },
                show(&c.cmd)
            ));
        }
        let mut rep = rep;
        rep.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
        for (k, n) in rep.iter().take(6) {
            let same: Vec<&Call> = s.calls.iter().filter(|c| c.cmd == *k).collect();
            let spent: f64 = same.iter().map(|c| c.secs).sum();
            let fails = same.iter().filter(|c| c.failed).count();
            let wait = same.iter().any(|c| c.wait);
            out.push(format!(
                "- REPEATED{} {n}x ({:.1} min, {fails} failed): `{}`",
                if wait { " WAIT" } else { "" },
                spent / 60.0,
                show(k)
            ));
        }
        for (a, b) in s.gaps.iter().take(6) {
            out.push(format!(
                "- idle {} to {} ({:.0} min)",
                iso_f(*a),
                iso_f(*b),
                (b - a) / 60.0
            ));
        }
        out.push(String::new());
    }
    out.insert(
        1,
        format!(
            "Total time in long shell calls: {:.1} h, of which waiting in a loop (tagged WAIT: until, while or for-seq loops that sleep or poll, watch scripts): {:.1} h.",
            tot_long / 3600.0,
            tot_wait / 3600.0
        ),
    );
    out.join("\n")
}

// ── bus ──

fn bus(s: &Source, w: &Window) -> Result<String, String> {
    let name = s
        .bus
        .as_deref()
        .or(w.bus.as_deref())
        .ok_or("a `bus` source needs `bus`, or the review needs one")?;
    let env = foremain_bus::env::Env::from_process();
    let o = foremain_bus::ops::open(&env, &w.home, Some(name)).map_err(|e| e.to_string())?;
    let (recs, _) = o.bus.read("internal", 0).map_err(|e| e.to_string())?;
    let events: Vec<foremain_core::bus::Event> = recs.into_iter().map(|r| r.event).collect();
    Ok(clip(
        &bus_text(&events, w.since, s.info_chars.unwrap_or(220)),
        s.max_bytes.unwrap_or(60_000),
    ))
}

/// The bus section from the events read: warn and urgent in full, info cut
/// to `info_chars`.
pub fn bus_text(events: &[foremain_core::bus::Event], since: i64, info_chars: usize) -> String {
    let cutoff = utc(since);
    let mut rows = Vec::new();
    let mut per: Vec<(String, usize)> = Vec::new();
    for e in events {
        if e.ts.as_str() < cutoff.as_str() {
            continue;
        }
        let sid = short(&e.session_id, 8);
        let key = format!("{sid} {}", e.track).trim().to_owned();
        match per.iter_mut().find(|(k, _)| *k == key) {
            Some(x) => x.1 += 1,
            None => per.push((key, 1)),
        }
        let msg = norm_cmd(&e.msg);
        let level = if e.level.is_empty() { "info" } else { &e.level };
        let msg = if level == "info" {
            short(&msg, info_chars)
        } else {
            msg
        };
        rows.push(format!(
            "- {} [{level}] {} {sid} {}: {msg}",
            e.ts, e.host, e.track
        ));
    }
    per.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    let mut out = vec![
        format!("{} events in the window.", rows.len()),
        String::new(),
        format!(
            "Posts per session (top 15): {}",
            per.iter()
                .take(15)
                .map(|(k, n)| format!("{k} {n}"))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        String::new(),
    ];
    out.extend(rows);
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wait_is_judged_on_the_whole_command() {
        assert!(is_wait("until [ -f x.done ]; do sleep 30; done"));
        assert!(is_wait(
            "timeout 590 bash -c 'while true; do sleep 5; done'"
        ));
        assert!(is_wait("bash ~/bin/watch-ci.sh 12"));
        assert!(is_wait("sleep 120"));
        // A seq loop that polls the bus and breaks: a wait with no sleep in view.
        assert!(is_wait(
            "for i in $(seq 1 55); do m=$(abus tail --bus b | grep x); [ -n \"$m\" ] && break; done"
        ));
        // The sleep past the first 400 characters still counts.
        let long = format!(
            "J=/w/j; for i in $(seq 1 58); do {} ; sleep 10; done",
            "grep -q ok $J/steps.jsonl && echo y;".repeat(20)
        );
        assert!(long.len() > 400);
        assert!(is_wait(&long));
        assert!(!is_wait("cargo test --workspace"));
        assert!(!is_wait("while read l; do echo $l; done < f"));
        assert!(!is_wait("for f in *.rs; do wc -l $f; done"));
        assert!(!is_wait("sleepy-tool run"));
    }

    /// A transcript line: an assistant `tool_use` or a user `tool_result`.
    fn line(ts: &str, item: &Value) -> String {
        serde_json::json!({"timestamp": ts, "message": {"content": [item]}}).to_string()
    }

    #[test]
    fn transcripts_list_long_waits_repeats_and_idle_gaps() {
        let wait =
            "for i in $(seq 1 50); do [ -f /w/run.done ] && break; m=$(abus tail --bus b); done";
        let mut lines = vec![line(
            "2026-01-01T23:00:00Z",
            &serde_json::json!({"type": "tool_use", "name": "Bash", "id": "old", "input": {"command": "ls"}}),
        )];
        for (n, (start, end)) in [
            ("2026-01-02T01:00:00Z", "2026-01-02T01:09:30Z"),
            ("2026-01-02T01:10:00Z", "2026-01-02T01:19:00Z"),
            ("2026-01-02T03:00:00Z", "2026-01-02T03:00:01.5Z"),
        ]
        .iter()
        .enumerate()
        {
            let cmd = if n < 2 { wait } else { "cargo test" };
            lines.push(line(start, &serde_json::json!({"type": "tool_use", "name": "Bash", "id": format!("t{n}"), "input": {"command": cmd}})));
            lines.push(line(end, &serde_json::json!({"type": "tool_result", "tool_use_id": format!("t{n}"), "is_error": n == 2})));
        }
        let since = foremain_core::time::parse_utc_seconds("2026-01-02T00:00:00Z").unwrap();
        let (calls, gaps, span) = read_transcript(&lines.join("\n"), since, 1800.0);
        assert_eq!(calls.len(), 3, "the call before the window is left out");
        assert!(calls[0].wait && calls[1].wait && !calls[2].wait);
        assert!((calls[0].secs - 570.0).abs() < 1e-6);
        assert!(calls[2].failed);
        assert_eq!(gaps.len(), 1, "{gaps:?}");
        let (first, last) = span.unwrap();
        let mut sessions = vec![Session {
            id: "0123456789abcdef".into(),
            helper: None,
            project: "-home-x-src-proj".into(),
            first,
            last,
            calls,
            gaps,
        }];
        let t = transcripts_text(&mut sessions, 60, 1800);
        assert!(
            t.contains("Total time in long shell calls: 0.3 h, of which waiting in a loop"),
            "{t}"
        );
        assert!(t.contains("): 0.3 h."), "{t}");
        assert!(t.contains("### session 01234567 (-home-x-src-proj)"), "{t}");
        assert!(
            t.contains("- 2026-01-02 01:00Z 9.5 min WAIT: `for i in"),
            "{t}"
        );
        assert!(t.contains("- REPEATED WAIT 2x (18.5 min, 0 failed)"), "{t}");
        assert!(
            t.contains("- idle 2026-01-02 01:19Z to 2026-01-02 03:00Z (101 min)"),
            "{t}"
        );
    }

    #[test]
    fn numbers_and_hashes_are_masked_and_stems_lose_the_run_number() {
        assert_eq!(
            mask_numbers("refused 57 checks at 0a81969b"),
            "refused # checks at #"
        );
        assert_eq!(mask_numbers("face 12"), "face #");
        assert_eq!(stem("build-i3-njump-4"), "build-i3-njump");
        assert_eq!(stem("probe"), "probe");
        assert_eq!(stem("x-"), "x-");
    }

    #[cfg(unix)]
    #[test]
    fn transcripts_count_a_file_reached_through_two_directories_once() {
        let t = tempfile::tempdir().unwrap();
        let real = t.path().join("real/projects/proj");
        std::fs::create_dir_all(&real).unwrap();
        let line = concat!(
            r#"{"type":"assistant","timestamp":"2026-01-02T03:04:05Z","message":{"id":"m1","content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"sleep 90"}}]}}"#,
            "\n",
            r#"{"type":"user","timestamp":"2026-01-02T03:05:40Z","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"ok"}]}}"#,
            "\n"
        );
        std::fs::write(real.join("abcd1234.jsonl"), line).unwrap();
        std::fs::create_dir_all(t.path().join("link")).unwrap();
        std::os::unix::fs::symlink(
            t.path().join("real/projects"),
            t.path().join("link/projects"),
        )
        .unwrap();
        let s = Source {
            name: "t".into(),
            kind: "transcripts".into(),
            glob: Some(format!("{}/*/projects/*/*.jsonl", t.path().display())),
            ..Default::default()
        };
        let w = Window {
            since: 0,
            now: 4_102_444_800,
            home: PathBuf::new(),
            host: String::new(),
            bus: None,
            otel_url: String::new(),
        };
        let out = transcripts(&s, &w).unwrap();
        assert_eq!(out.matches("### session abcd1234").count(), 1, "{out}");
    }

    #[test]
    fn transcripts_read_the_helpers_beside_a_session() {
        let t = tempfile::tempdir().unwrap();
        let proj = t.path().join("projects/proj");
        let sub = proj.join("abcd1234-parent/subagents");
        std::fs::create_dir_all(&sub).unwrap();
        // The parent has no record of its own; the helper still counts.
        std::fs::write(proj.join("abcd1234-parent.jsonl"), "").unwrap();
        let text = [
            line("2026-01-02T03:00:00Z", &serde_json::json!({"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": "sleep 90"}})),
            line("2026-01-02T03:01:30Z", &serde_json::json!({"type": "tool_result", "tool_use_id": "t1"})),
        ]
        .join("\n");
        std::fs::write(sub.join("agent-a1b2c3d4e5f6.jsonl"), text).unwrap();
        let s = Source {
            name: "t".into(),
            kind: "transcripts".into(),
            glob: Some(format!("{}/projects/*/*.jsonl", t.path().display())),
            ..Default::default()
        };
        let w = Window {
            since: 0,
            now: 4_102_444_800,
            home: PathBuf::new(),
            host: String::new(),
            bus: None,
            otel_url: String::new(),
        };
        let out = transcripts(&s, &w).unwrap();
        assert!(
            out.contains("### session abcd1234 helper agent-a1b2c3d4e5f6 (proj)"),
            "{out}"
        );
        assert!(out.contains("1 sessions active"), "{out}");
    }

    #[test]
    fn glob_matches_within_a_component_and_skips_dot_names() {
        let t = tempfile::tempdir().unwrap();
        for d in ["a", "b", ".hidden"] {
            std::fs::create_dir_all(t.path().join(d)).unwrap();
            std::fs::write(t.path().join(d).join("s1.jsonl"), "").unwrap();
            std::fs::write(t.path().join(d).join("s1.txt"), "").unwrap();
        }
        let got = glob(&t.path().join("*/*.jsonl"));
        assert_eq!(got.len(), 2, "{got:?}");
        assert!(got.iter().all(|p| p.extension().unwrap() == "jsonl"));
        assert!(wild("s?.json*", "s1.jsonl"));
        assert!(!wild("*.md", "a.mdx"));
    }

    #[test]
    fn clip_keeps_char_boundaries() {
        let c = clip("ééé", 3);
        assert!(c.starts_with('é'));
        assert!(c.contains("clipped at 3 bytes of 6"));
        assert_eq!(clip("abc", 3), "abc");
    }

    #[test]
    fn expand_home_and_date() {
        let h = Path::new("/h");
        assert_eq!(
            expand("~/x/{date}.md", h, "2026-01-02"),
            PathBuf::from("/h/x/2026-01-02.md")
        );
        assert_eq!(expand("/abs", h, "d"), PathBuf::from("/abs"));
    }

    #[test]
    fn jobs_group_the_same_failure_and_resubmitted_names() {
        let t = tempfile::tempdir().unwrap();
        for (name, ok, why) in [
            ("run-a-1", false, "refused 57 checks"),
            ("run-a-2", false, "refused 94 checks"),
            ("run-b-1", true, ""),
        ] {
            let d = t.path().join(name).join("out");
            std::fs::create_dir_all(&d).unwrap();
            let r = serde_json::json!({"steps": [{"step": "plan", "ok": ok, "why": why}]});
            std::fs::write(d.join("result.json"), r.to_string()).unwrap();
        }
        std::fs::create_dir_all(t.path().join("run-c-1")).unwrap();
        std::fs::write(t.path().join("run-c-1/run.log"), "start\nstill going\n").unwrap();
        std::fs::create_dir_all(t.path().join("run-d-1")).unwrap();
        std::fs::write(t.path().join("run-d-1/run.log"), "go\nok\n").unwrap();
        std::fs::write(t.path().join("run-d-1/exit"), "0\n").unwrap();
        std::fs::create_dir_all(t.path().join("run-e-1/record")).unwrap();
        std::fs::write(t.path().join("run-e-1/run.log"), "go\nboom\n").unwrap();
        std::fs::write(t.path().join("run-e-1/record/exit"), "143\n").unwrap();
        let w = Window {
            since: 0,
            now: 1_800_000_000,
            home: t.path().into(),
            host: "h".into(),
            bus: None,
            otel_url: crate::otel::report::DEFAULT_URL.into(),
        };
        let s = Source {
            name: "jobs".into(),
            kind: "jobs".into(),
            dir: Some(t.path().display().to_string()),
            ..Source::default()
        };
        let out = jobs(&s, &w).unwrap();
        assert!(out.starts_with("6 jobs touched"), "{out}");
        assert!(out.contains("| run-d-1 | pass |  | ok |"), "{out}");
        assert!(
            out.contains("| run-e-1 | fail |  | exit 143; boom |"),
            "{out}"
        );
        assert!(
            out.contains("- 2x fail, step `plan`: refused # checks -- run-a-1, run-a-2"),
            "{out}"
        );
        assert!(out.contains("- run-a: 2"), "{out}");
        assert!(
            out.contains("| run-c-1 | no result |  | still going |"),
            "{out}"
        );
    }

    #[test]
    fn a_failed_source_is_named_and_the_bundle_still_written() {
        let w = Window {
            since: 0,
            now: 1_800_000_000,
            home: "/nonexistent-home".into(),
            host: "h".into(),
            bus: None,
            otel_url: crate::otel::report::DEFAULT_URL.into(),
        };
        let s = [
            Source {
                name: "missing".into(),
                kind: "file".into(),
                path: Some("/nonexistent-home/x.md".into()),
                ..Source::default()
            },
            Source {
                name: "odd".into(),
                kind: "nope".into(),
                ..Source::default()
            },
        ];
        let b = bundle(&s, &w);
        assert!(
            b.contains("## missing (file, failed, 0 s)\n\nSOURCE FAILED: /nonexistent-home/x.md"),
            "{b}"
        );
        assert!(b.contains("SOURCE FAILED: unknown kind `nope`"), "{b}");
    }

    #[test]
    fn bus_rows_cut_info_and_count_per_session() {
        let ev = |ts: &str, level: &str, msg: &str| foremain_core::bus::Event {
            ts: ts.into(),
            level: level.into(),
            msg: msg.into(),
            session_id: "abcdef0123".into(),
            track: "t1".into(),
            host: "h1".into(),
            ..Default::default()
        };
        let events = [
            ev("2026-01-01T00:00:00Z", "info", "old"),
            ev(
                "2026-01-02T00:00:00Z",
                "info",
                "waiting for the build to finish",
            ),
            ev(
                "2026-01-02T01:00:00Z",
                "warn",
                "waiting for the build to finish",
            ),
        ];
        let since = foremain_core::time::parse_utc_seconds("2026-01-01T12:00:00Z").unwrap();
        let t = bus_text(&events, since, 7);
        assert!(t.starts_with("2 events in the window."), "{t}");
        assert!(t.contains("abcdef01 t1 2"), "{t}");
        assert!(t.contains("[info] h1 abcdef01 t1: waiting\n"), "{t}");
        assert!(
            t.contains("[warn] h1 abcdef01 t1: waiting for the build to finish"),
            "{t}"
        );
    }
}
