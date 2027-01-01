//! Token economy (design 24, step U0): a local ledger of model calls, read
//! from each harness's own record, and `foremain usage`.
//!
//! - Ledger: `${XDG_STATE_HOME}/foremain/usage/ledger-YYYY-MM.jsonl`, 0600,
//!   append-only, one `usage-call.v1` line per call, numbers only (never
//!   prompt or reply text). Lines are keyed by (`harness`, `session`,
//!   `call_id`); a reader keeps the last line per key, so a re-read or a
//!   backfill never double-counts.
//! - Claude Code reader: assistant lines of a transcript carry
//!   `requestId`, `message.id`, `message.model` and `message.usage`. One
//!   response spans several lines with the same ids; the last one counts.
//! - Cursors: `usage/cursors/<key>.json` keep the bytes of each record
//!   already read, so a scan reads only what was appended.
//!
//! Nothing is estimated: a harness whose record is not read here shows no
//! lines, and the summary says which harnesses it has read.

use foremain_adapters::HarnessExt as _;
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::{BufRead, Read, Seek, SeekFrom, Write as _};
use std::path::{Path, PathBuf};

use clap::{Arg, ArgMatches, Command};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The ledger line's schema.
pub const SCHEMA: &str = "usage-call.v1";

/// Most bytes one read of one record takes; the rest waits for the next.
pub const MAX_READ: u64 = 2 * 1024 * 1024;

/// Tokens of one call. A count the harness does not record is absent, never
/// 0, so "none" and "not recorded" stay apart (design 24.1).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tokens {
    /// Uncached input.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<u64>,
    /// Input written to the prompt cache.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write: Option<u64>,
    /// Input read from the prompt cache.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read: Option<u64>,
    /// Output, reasoning included.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<u64>,
    /// The reasoning part of the output, where the harness reports it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<u64>,
}

/// Summed token counts (absent counts add nothing).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Sum {
    /// Uncached input.
    pub input: u64,
    /// Cache writes.
    pub cache_write: u64,
    /// Cache reads.
    pub cache_read: u64,
    /// Output.
    pub output: u64,
    /// Reasoning.
    pub reasoning: u64,
}

impl Sum {
    fn add(&mut self, t: &Tokens) {
        self.input += t.input.unwrap_or(0);
        self.cache_write += t.cache_write.unwrap_or(0);
        self.cache_read += t.cache_read.unwrap_or(0);
        self.output += t.output.unwrap_or(0);
        self.reasoning += t.reasoning.unwrap_or(0);
    }

    /// Input of every kind.
    pub fn all_input(&self) -> u64 {
        self.input + self.cache_write + self.cache_read
    }

    /// Tokens weighted by their relative price, in input-token equivalents:
    /// cache write 1.25, cache read 0.1, output 5 (the ratios Anthropic's
    /// published prices share across models). Comparable across calls and
    /// sessions without storing a price.
    pub fn weighted(&self) -> f64 {
        #[allow(clippy::cast_precision_loss)]
        let w = self.input as f64
            + self.cache_write as f64 * 1.25
            + self.cache_read as f64 * 0.1
            + self.output as f64 * 5.0;
        w
    }
}

/// One `usage-call.v1` ledger line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Call {
    /// Always 1.
    pub schema_version: u32,
    /// When the call answered (RFC 3339, UTC, whole seconds).
    pub ts: String,
    /// `claude-code`, `codex`, ...
    pub harness: String,
    /// The harness's session id.
    pub session: String,
    /// This computer's name.
    #[serde(default)]
    pub machine: String,
    /// The repository's main checkout (a worktree under `.foremain/worktrees`
    /// or `.claude/worktrees` counts for its repository).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub repo: String,
    /// The working directory of the call.
    #[serde(default)]
    pub worktree: String,
    /// The git branch, where the record names it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub branch: String,
    /// The track, from a `track/<name>` branch.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub track: String,
    /// The party from the bus location config (design 20.1).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub party: String,
    /// `main` or `subagent:<name>`.
    pub agent: String,
    /// Unique per call within the session.
    pub call_id: String,
    /// `anthropic`, `openai`, ... where known.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub provider: String,
    /// The model the harness reports.
    pub model: String,
    /// `frontier`, `cheap`, `local` or `unknown`.
    #[serde(default = "unknown")]
    pub tier: String,
    /// `subscription`, `metered`, `local` or `unknown`.
    pub billing: String,
    /// What the call did, from the tool it asked for (see [`Activity`]).
    #[serde(default = "unknown")]
    pub activity: String,
    /// Token counts.
    pub tokens: Tokens,
    /// Where the numbers come from: `transcript`, or `self` for foremAIn's own
    /// calls.
    pub source: String,
    /// `call` or `session` (a harness that records totals only).
    pub granularity: String,
}

fn unknown() -> String {
    "unknown".into()
}

impl Call {
    fn key(&self) -> (String, String, String) {
        (
            self.harness.clone(),
            self.session.clone(),
            self.call_id.clone(),
        )
    }
}

/// What a call did, read from the tool it asked for (design 24.5). Work:
/// edit (also `sed -i`), read (also read-only shell: cat, grep, rg, sed,
/// awk, jq, head, tail, ls, find without -exec or -delete, wc and the like),
/// build-test. Overhead: wait, ci-poll, git-pr, messaging,
/// status, tooling. Neither, shown on their own: remote (ssh, scp, rsync,
/// curl, wget) and shell-unclassified (any other shell command). A shell
/// command is never work by default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Activity {
    /// Edit or write a file.
    Edit,
    /// Read, search or fetch.
    Read,
    /// Build, test, lint or run a checker.
    BuildTest,
    /// A command on another host: ssh, scp, rsync, curl, wget.
    Remote,
    /// Any other shell command: never counted as work.
    ShellUnclassified,
    /// Wait: sleep, poll a background task.
    Wait,
    /// Poll CI or a PR's checks.
    CiPoll,
    /// Git and PR housekeeping: commit, push, rebase, PR create or edit.
    GitPr,
    /// Bus and agent messaging, spawning agents.
    Messaging,
    /// A reply with no tool: a report, a summary, status text; also task
    /// lists.
    Status,
    /// Tool loading and other harness bookkeeping.
    Tooling,
}

impl Activity {
    /// Its ledger name.
    pub fn name(self) -> &'static str {
        match self {
            Activity::Edit => "edit",
            Activity::Read => "read",
            Activity::BuildTest => "build-test",
            Activity::Remote => "remote",
            Activity::ShellUnclassified => "shell-unclassified",
            Activity::Wait => "wait",
            Activity::CiPoll => "ci-poll",
            Activity::GitPr => "git-pr",
            Activity::Messaging => "messaging",
            Activity::Status => "status",
            Activity::Tooling => "tooling",
        }
    }

    /// True for doing the work.
    pub fn is_work(name: &str) -> bool {
        matches!(name, "edit" | "read" | "build-test")
    }

    /// True for overhead around the work.
    pub fn is_overhead(name: &str) -> bool {
        matches!(
            name,
            "wait" | "ci-poll" | "git-pr" | "messaging" | "status" | "tooling"
        )
    }

    /// `work`, `overhead` or `other` (remote, shell-unclassified, unknown).
    pub fn class(name: &str) -> &'static str {
        if Self::is_work(name) {
            "work"
        } else if Self::is_overhead(name) {
            "overhead"
        } else {
            "other"
        }
    }

    /// Classify one shell command by its first real program
    /// ([`first_command`]). Reading code from the shell counts as reading, as
    /// the Read tool does; `sed -i` and `awk -i inplace` change files and
    /// count as editing.
    pub fn of_shell(cmd: &str) -> Activity {
        let (first, word) = first_command(cmd);
        let has = |s: &str| first.contains(s);
        match word {
            "sleep" | "until" | "wait" | "while" => Activity::Wait,
            "ssh" | "scp" | "rsync" | "curl" | "wget" => Activity::Remote,
            "abus" => Activity::Messaging,
            "foremain" if has(" bus ") => Activity::Messaging,
            "gh" if has("pr checks") || has("run ") || has("pr view") || has("--watch") => {
                Activity::CiPoll
            }
            "git" | "gh" => Activity::GitPr,
            "sed" if has(" -i") => Activity::Edit,
            "awk" if has("-i inplace") => Activity::Edit,
            "cat" | "grep" | "rg" | "head" | "tail" | "ls" | "wc" | "sed" | "awk" | "jq"
            | "cut" | "sort" | "uniq" | "diff" | "cmp" | "stat" | "file" | "tree" | "less"
            | "nl" | "column" | "comm" | "xxd" | "od" | "readlink" | "realpath" | "du" => {
                Activity::Read
            }
            "find" if !has("-exec") && !has("-delete") => Activity::Read,
            "python3" | "python" if has("-m pytest") || has("-m unittest") => Activity::BuildTest,
            "cargo" | "npm" | "pnpm" | "yarn" | "make" | "pytest" | "go" | "tsc" | "rustc"
            | "node" | "deno" | "bun" | "mvn" | "gradle" | "just" | "bats" | "shellcheck"
            | "ruff" | "mypy" | "actionlint" | "golangci-lint" | "gofmt" | "rustfmt" => {
                Activity::BuildTest
            }
            _ => Activity::ShellUnclassified,
        }
    }

    /// Classify a call from the tools it asked for (the first decides); a
    /// call with no tool is a reply.
    pub fn of_message(m: &Value) -> Activity {
        let Some(tool) = m.get("content").and_then(Value::as_array).and_then(|a| {
            a.iter()
                .find(|c| c.get("type").and_then(Value::as_str) == Some("tool_use"))
        }) else {
            return Activity::Status;
        };
        let name = tool.get("name").and_then(Value::as_str).unwrap_or("");
        let input = tool.get("input").cloned().unwrap_or(Value::Null);
        match name {
            "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => Activity::Edit,
            "Read" | "Grep" | "Glob" | "LS" | "WebFetch" | "WebSearch" => Activity::Read,
            "Bash" => {
                Activity::of_shell(input.get("command").and_then(Value::as_str).unwrap_or(""))
            }
            "Monitor" | "TaskOutput" | "BashOutput" | "TaskStop" | "KillShell" => Activity::Wait,
            "SendMessage" | "Agent" | "Task" => Activity::Messaging,
            "TodoWrite" => Activity::Status,
            _ => Activity::Tooling,
        }
    }
}

/// Words that start no program of their own: shell syntax around a command,
/// and commands that only set up the shell. A segment beginning with one of
/// them is skipped, and the next segment is classed.
const SETUP: &[&str] = &[
    "cd", "export", "set", "unset", "local", "trap", "shopt", "source", ".", "for", "case", "done",
    "fi", "esac", "}", ")", "[", "[[", "test", ":", "true", "false", "exit", "return",
];

/// Keywords that open a body or a condition: `do cat f` and `if grep -q x f`
/// are classed by the command after the keyword.
const OPENERS: &[&str] = &["do", "then", "else", "elif", "if", "{", "(", "!"];

/// The segment's command with opening keywords removed, or `None` when the
/// segment runs no program worth classing: empty, a comment, set-up (`cd`,
/// `export`, assignments, a loop header), a test, or an `echo` or `printf`
/// label that neither pipes nor writes a file. `NAME=$(command)` is the
/// command it substitutes.
fn segment_command(seg: &str) -> Option<&str> {
    let mut p = seg.trim();
    while let Some(w) = p.split_whitespace().next()
        && OPENERS.contains(&w)
    {
        p = p[w.len()..].trim_start();
    }
    if let Some(eq) = p.find("=$(")
        && is_assignment(&p[..=eq])
    {
        p = p[eq + 3..].trim();
    }
    let first = p.split_whitespace().next()?;
    if first.starts_with('#')
        || SETUP.contains(&first)
        || p.split_whitespace().all(is_assignment)
        || (matches!(first, "echo" | "printf") && !p.contains('|') && !p.contains('>'))
    {
        return None;
    }
    Some(p)
}

/// The first real command of a shell command line and its program. The line
/// is split at newlines, `;`, `&&` and `||`; set-up segments, comments and
/// labels are skipped ([`segment_command`]); the wrappers `timeout <n>`,
/// `nohup`, `time`, `env`, `nice`, `sudo` and `exec` and leading `NAME=value`
/// words are looked through (`timeout 900 cargo test` runs `cargo`); the
/// program is its file name (`/usr/bin/grep` is `grep`).
pub fn first_command(cmd: &str) -> (&str, &str) {
    let first = cmd
        .split('\n')
        .flat_map(|l| l.split(';'))
        .flat_map(|p| p.split("&&"))
        .flat_map(|p| p.split("||"))
        .find_map(segment_command)
        .unwrap_or("");
    // Wrappers run the command after them: `timeout 900 cargo test` is a test.
    let mut words = first.split_whitespace().peekable();
    while let Some(w) = words.peek().copied() {
        match w {
            "timeout" => {
                words.next();
                words.next_if(|d| d.chars().next().is_some_and(|c| c.is_ascii_digit()));
            }
            "nohup" | "time" | "env" | "nice" | "sudo" | "exec" => {
                words.next();
            }
            w if is_assignment(w) => {
                words.next();
            }
            _ => break,
        }
    }
    let word = words.next().unwrap_or("").trim_end_matches(')');
    let word = word.rsplit('/').next().unwrap_or(word);
    (first, word)
}

/// `NAME=value`, as a shell word before a command.
fn is_assignment(w: &str) -> bool {
    w.split_once('=').is_some_and(|(k, _)| {
        !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

/// An RFC 3339 time to whole seconds in UTC (`2026-11-28T21:10:39.231Z` to
/// `2026-11-28T21:10:39Z`), so every ledger line sorts and parses alike.
fn whole_seconds(ts: &str) -> String {
    match ts.find('.') {
        Some(i) if ts.ends_with('Z') && i == 19 => format!("{}Z", &ts[..19]),
        _ => ts.to_owned(),
    }
}

fn num(v: &Value, k: &str) -> Option<u64> {
    v.get(k).and_then(Value::as_u64)
}

/// The repository a working directory belongs to: the part before a
/// `.foremain/worktrees/` or `.claude/worktrees/` component, else itself.
pub fn repo_of(worktree: &str) -> String {
    for marker in ["/.foremain/worktrees/", "/.claude/worktrees/"] {
        if let Some(i) = worktree.find(marker) {
            return worktree[..i].to_owned();
        }
    }
    worktree.to_owned()
}

/// A model's tier by its family name.
fn tier_of(model: &str) -> &'static str {
    let m = model.to_ascii_lowercase();
    if m.contains("haiku") {
        "cheap"
    } else if m.contains("opus") || m.contains("sonnet") || m.contains("fable") {
        "frontier"
    } else {
        "unknown"
    }
}

/// What a reader knows about the record it reads, beyond its lines.
#[derive(Debug, Clone, Default)]
pub struct Meta {
    /// This computer.
    pub machine: String,
    /// The party, from the bus location config.
    pub party: String,
    /// For a subagent's transcript: its name.
    pub subagent: Option<String>,
}

/// The calls in a piece of Claude Code transcript (complete lines), one per
/// (`requestId`, `message.id`), the last line of each.
pub fn claude_calls(text: &str, meta: &Meta) -> Vec<Call> {
    let mut order: Vec<String> = Vec::new();
    let mut by: HashMap<String, Call> = HashMap::new();
    for line in text.lines() {
        let Ok(rec) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if rec.get("type").and_then(Value::as_str) != Some("assistant") {
            continue;
        }
        let Some(msg) = rec.get("message") else {
            continue;
        };
        let Some(usage) = msg.get("usage").filter(|x| x.is_object()) else {
            continue;
        };
        // Claude Code writes its own notices as assistant lines with this
        // model and zero tokens; they are not model calls.
        if msg.get("model").and_then(Value::as_str) == Some("<synthetic>") {
            continue;
        }
        let s = |o: &Value, k: &str| o.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
        let (req, mid) = (s(&rec, "requestId"), s(msg, "id"));
        if mid.is_empty() {
            continue;
        }
        let call_id = if req.is_empty() {
            mid
        } else {
            format!("{req}/{mid}")
        };
        let sidechain = rec.get("isSidechain").and_then(Value::as_bool) == Some(true);
        let agent = match (&meta.subagent, sidechain) {
            (Some(n), _) => format!("subagent:{n}"),
            (None, true) => format!("subagent:{}", s(&rec, "agentId")),
            (None, false) => "main".into(),
        };
        let worktree = s(&rec, "cwd");
        let branch = s(&rec, "gitBranch");
        let model = s(msg, "model");
        let call = Call {
            schema_version: 1,
            ts: whole_seconds(&s(&rec, "timestamp")),
            harness: "claude-code".into(),
            session: s(&rec, "sessionId"),
            machine: meta.machine.clone(),
            repo: repo_of(&worktree),
            worktree,
            track: branch.strip_prefix("track/").unwrap_or("").to_owned(),
            branch,
            party: meta.party.clone(),
            agent,
            call_id: call_id.clone(),
            provider: "anthropic".into(),
            tier: tier_of(&model).into(),
            model,
            billing: "unknown".into(),
            activity: Activity::of_message(msg).name().into(),
            tokens: Tokens {
                input: num(usage, "input_tokens"),
                cache_write: num(usage, "cache_creation_input_tokens"),
                cache_read: num(usage, "cache_read_input_tokens"),
                output: num(usage, "output_tokens"),
                reasoning: usage
                    .get("output_tokens_details")
                    .and_then(|d| num(d, "thinking_tokens")),
            },
            source: "transcript".into(),
            granularity: "call".into(),
        };
        if !by.contains_key(&call_id) {
            order.push(call_id.clone());
        }
        by.insert(call_id, call);
    }
    order.into_iter().filter_map(|k| by.remove(&k)).collect()
}

/// The usage directory, `${XDG_STATE_HOME}/foremain/usage`.
pub fn dir() -> Result<PathBuf, String> {
    foremain_sys::paths::Paths::from_process()
        .state()
        .map(|s| s.join("usage"))
        .map_err(|e| e.to_string())
}

/// Append calls to their months' ledgers.
pub fn append(usage_dir: &Path, calls: &[Call]) -> std::io::Result<()> {
    let mut by_month: BTreeMap<String, String> = BTreeMap::new();
    for c in calls {
        let month = c.ts.get(..7).filter(|m| m.len() == 7).unwrap_or("unknown");
        let line = serde_json::to_string(c).map_err(std::io::Error::other)?;
        let e = by_month.entry(month.to_owned()).or_default();
        e.push_str(&line);
        e.push('\n');
    }
    foremain_sys::fsx::ensure_private_dir(usage_dir)?;
    for (month, text) in by_month {
        let mut o = fs::OpenOptions::new();
        o.create(true).append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.mode(0o600);
        }
        o.open(usage_dir.join(format!("ledger-{month}.jsonl")))?
            .write_all(text.as_bytes())?;
    }
    Ok(())
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Cursor {
    path: String,
    offset: u64,
}

/// What one read of a record did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadResult {
    /// Calls appended to the ledger.
    pub calls: usize,
    /// Complete lines remain past this read's [`MAX_READ`] bytes.
    pub more: bool,
}

/// Up to `cap` bytes of `f`; when they hold no line end, the rest of that line
/// too, so one line longer than `cap` cannot stop a reader at its offset.
pub fn read_lines(f: &mut fs::File, cap: u64) -> std::io::Result<Vec<u8>> {
    let mut buf = Vec::new();
    Read::take(&mut *f, cap).read_to_end(&mut buf)?;
    if buf.len() as u64 == cap && !buf.contains(&b'\n') {
        std::io::BufReader::new(f).read_until(b'\n', &mut buf)?;
    }
    Ok(buf)
}

/// Read the bytes appended to `record` since its cursor (at most
/// [`MAX_READ`], ending at a line), parse them with `parse`, append the
/// calls, and move the cursor.
pub fn read_record(
    usage_dir: &Path,
    record: &Path,
    parse: impl Fn(&str) -> Vec<Call>,
) -> Result<ReadResult, String> {
    let none = ReadResult {
        calls: 0,
        more: false,
    };
    let key = foremain_core::coldstart::marker_key(&record.display().to_string());
    let cpath = usage_dir.join("cursors").join(format!("{key}.json"));
    let mut cur: Cursor = fs::read(&cpath)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let len = fs::metadata(record)
        .map_err(|e| format!("{}: {e}", record.display()))?
        .len();
    if len < cur.offset {
        // The record was replaced or truncated: read it again.
        cur.offset = 0;
    }
    if len == cur.offset {
        return Ok(none);
    }
    let mut f = fs::File::open(record).map_err(|e| format!("{}: {e}", record.display()))?;
    f.seek(SeekFrom::Start(cur.offset))
        .map_err(|e| e.to_string())?;
    let buf = read_lines(&mut f, MAX_READ).map_err(|e| e.to_string())?;
    let Some(end) = buf.iter().rposition(|&b| b == b'\n') else {
        return Ok(none);
    };
    let calls = parse(&String::from_utf8_lossy(&buf[..=end]));
    append(usage_dir, &calls).map_err(|e| format!("ledger: {e}"))?;
    cur.path = record.display().to_string();
    cur.offset += end as u64 + 1;
    let text = serde_json::to_vec(&cur).map_err(|e| e.to_string())?;
    foremain_sys::fsx::write_atomic(
        &cpath,
        &text,
        foremain_sys::fsx::Mode::Private,
        foremain_sys::fsx::Durability::Atomic,
    )
    .map_err(|e| e.to_string())?;
    Ok(ReadResult {
        calls: calls.len(),
        more: cur.offset < len && buf.len() as u64 >= MAX_READ,
    })
}

/// Every ledger line from `since` (Unix seconds) on, the last per key.
pub fn load(usage_dir: &Path, since: i64) -> Vec<Call> {
    let Ok(rd) = fs::read_dir(usage_dir) else {
        return Vec::new();
    };
    let from_month = foremain_core::session::rfc3339(since);
    let from_month = from_month.get(..7).unwrap_or("");
    let mut files: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.strip_prefix("ledger-"))
                .and_then(|n| n.strip_suffix(".jsonl"))
                .is_some_and(|m| m >= from_month)
        })
        .collect();
    files.sort();
    let mut by: HashMap<(String, String, String), Call> = HashMap::new();
    for p in files {
        let Ok(text) = fs::read_to_string(&p) else {
            continue;
        };
        for l in text.lines() {
            if let Ok(c) = serde_json::from_str::<Call>(l)
                && foremain_core::session::parse_rfc3339(&c.ts).is_some_and(|t| t >= since)
            {
                by.insert(c.key(), c);
            }
        }
    }
    let mut v: Vec<Call> = by.into_values().collect();
    v.sort_by(|a, b| a.ts.cmp(&b.ts));
    v
}

/// Totals of a set of calls.
#[derive(Debug, Default, Clone, Serialize)]
pub struct Totals {
    /// Number of calls.
    pub calls: u64,
    /// Summed tokens.
    pub tokens: Sum,
}

impl Totals {
    fn add(&mut self, c: &Call) {
        self.calls += 1;
        self.tokens.add(&c.tokens);
    }

    /// Cache reads as a share of all input, 0 to 1.
    pub fn cache_read_share(&self) -> f64 {
        let all = self.tokens.all_input();
        if all == 0 {
            0.0
        } else {
            #[allow(clippy::cast_precision_loss)]
            let s = self.tokens.cache_read as f64 / all as f64;
            s
        }
    }

    fn json(&self, extra: (&str, Value)) -> Value {
        let mut v = serde_json::json!({
            "calls": self.calls,
            "tokens": self.tokens,
            "weighted": self.tokens.weighted(),
            "cache_read_share": self.cache_read_share(),
        });
        if let Some(o) = v.as_object_mut() {
            o.insert(extra.0.into(), extra.1);
        }
        v
    }
}

fn group_key(c: &Call, by: &str) -> String {
    match by {
        "model" => c.model.clone(),
        "repo" => {
            if c.repo.is_empty() {
                repo_of(&c.worktree)
            } else {
                c.repo.clone()
            }
        }
        "track" => c.track.clone(),
        "day" => c.ts.get(..10).unwrap_or("").to_owned(),
        "billing" => c.billing.clone(),
        "agent" => c.agent.clone(),
        "tier" => c.tier.clone(),
        "activity" => c.activity.clone(),
        _ => c.harness.clone(),
    }
}

/// Totals for windows ending at `now` (today, 7 days, 30 days) and grouped
/// by `by` over 30 days. `--by activity` adds the work and overhead split.
pub fn summary(calls: &[Call], now: i64, by: &str) -> Value {
    let day = now - now.rem_euclid(86_400);
    let windows = [
        ("today", day),
        ("7 days", now - 7 * 86_400),
        ("30 days", now - 30 * 86_400),
    ];
    let mut w: Vec<Totals> = vec![Totals::default(); windows.len()];
    let mut groups: BTreeMap<String, Totals> = BTreeMap::new();
    let mut harnesses: BTreeMap<String, u64> = BTreeMap::new();
    let (mut work, mut overhead, mut other) =
        (Totals::default(), Totals::default(), Totals::default());
    let mut billed = false;
    for c in calls {
        let Some(t) = foremain_core::session::parse_rfc3339(&c.ts) else {
            continue;
        };
        for (i, (_, from)) in windows.iter().enumerate() {
            if t >= *from {
                w[i].add(c);
            }
        }
        if t >= now - 30 * 86_400 {
            groups.entry(group_key(c, by)).or_default().add(c);
            *harnesses.entry(c.harness.clone()).or_default() += 1;
            match Activity::class(&c.activity) {
                "work" => work.add(c),
                "overhead" => overhead.add(c),
                _ => other.add(c),
            }
            billed |= c.billing != "unknown";
        }
    }
    let total = work.tokens.weighted() + overhead.tokens.weighted() + other.tokens.weighted();
    let share = |x: f64| if total > 0.0 { x / total } else { 0.0 };
    let mut v = serde_json::json!({
        "windows": windows.iter().zip(&w).map(|((n, _), t)| t.json(("window", Value::from(*n)))).collect::<Vec<_>>(),
        "by": by,
        "groups": groups.iter().map(|(k, t)| t.json(("key", Value::from(k.as_str())))).collect::<Vec<_>>(),
        "harnesses_recorded": harnesses.keys().collect::<Vec<_>>(),
        "billing_map_set": billed,
    });
    if by == "activity"
        && let Some(o) = v.as_object_mut()
    {
        o.insert(
            "split".into(),
            serde_json::json!({
                "work": work.json(("share_weighted", Value::from(share(work.tokens.weighted())))),
                "overhead": overhead.json(("share_weighted", Value::from(share(overhead.tokens.weighted())))),
                "other": other.json(("share_weighted", Value::from(share(other.tokens.weighted())))),
                "goal_work_share": 0.9,
            }),
        );
    }
    v
}

fn human(n: f64) -> String {
    if n >= 1e9 {
        format!("{:.1}G", n / 1e9)
    } else if n >= 1e6 {
        format!("{:.1}M", n / 1e6)
    } else if n >= 1e4 {
        format!("{:.0}k", n / 1e3)
    } else {
        format!("{n:.0}")
    }
}

fn row(label: &str, v: &Value) -> String {
    let t = &v["tokens"];
    #[allow(clippy::cast_precision_loss)]
    let g = |k: &str| human(t[k].as_u64().unwrap_or(0) as f64);
    format!(
        "{label:<28} {:>7} {:>8} {:>9} {:>9} {:>8} {:>8} {:>5.0}% {:>9}",
        v["calls"].as_u64().unwrap_or(0),
        g("input"),
        g("cache_write"),
        g("cache_read"),
        g("output"),
        g("reasoning"),
        v["cache_read_share"].as_f64().unwrap_or(0.0) * 100.0,
        human(v["weighted"].as_f64().unwrap_or(0.0)),
    )
}

fn clip_left(k: &str, n: usize) -> String {
    if k.chars().count() > n {
        let tail: String = k
            .chars()
            .rev()
            .take(n - 1)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        format!("…{tail}")
    } else {
        k.to_owned()
    }
}

/// The text form of [`summary`].
pub fn render(s: &Value) -> String {
    let mut out = format!(
        "{:<28} {:>7} {:>8} {:>9} {:>9} {:>8} {:>8} {:>6} {:>9}\n",
        "", "calls", "input", "cache wr", "cache rd", "output", "reason", "cached", "weighted"
    );
    for w in s["windows"].as_array().into_iter().flatten() {
        out.push_str(&row(w["window"].as_str().unwrap_or(""), w));
        out.push('\n');
    }
    let by = s["by"].as_str().unwrap_or("");
    out.push_str(&format!("\nlast 30 days by {by}:\n"));
    for g in s["groups"].as_array().into_iter().flatten() {
        let k = g["key"].as_str().unwrap_or("");
        let label = if by == "activity" {
            format!("{} ({})", k, Activity::class(k))
        } else {
            clip_left(if k.is_empty() { "(none)" } else { k }, 28)
        };
        out.push_str(&row(&label, g));
        out.push('\n');
    }
    if let Some(split) = s.get("split") {
        let pct = |k: &str| split[k]["share_weighted"].as_f64().unwrap_or(0.0) * 100.0;
        out.push_str(&format!(
            "\nwork {:.0}% · overhead {:.0}% · other {:.0}% of weighted tokens (goal: 90% work)\n",
            pct("work"),
            pct("overhead"),
            pct("other")
        ));
        out.push_str("work = edit, read, build-test; overhead = wait, ci-poll, git-pr, messaging, status, tooling; other = remote, shell-unclassified (a shell command is never work by default)\n");
    }
    out.push_str("weighted = input + cache write × 1.25 + cache read × 0.1 + output × 5 (input-token equivalents)\n");
    if s["billing_map_set"].as_bool() != Some(true) {
        out.push_str("billing: unknown for every call; the provider/model billing map (design 24.4) is not set, so nothing here says metered or subscription\n");
    }
    let recorded: Vec<&str> = s["harnesses_recorded"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    out.push_str(&format!(
        "recorded: {}; other harnesses are not recorded yet (design 24.7), never counted as zero\n",
        if recorded.is_empty() {
            "none".to_owned()
        } else {
            recorded.join(", ")
        }
    ));
    out
}

/// Claude Code transcripts under `<claude>/projects`, subagents included.
/// Every Claude Code transcript under a configuration directory, subagents'
/// included.
pub fn claude_transcripts(claude: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(projects) = fs::read_dir(claude.join("projects")) else {
        return out;
    };
    for p in projects.flatten() {
        let Ok(files) = fs::read_dir(p.path()) else {
            continue;
        };
        for f in files.flatten() {
            let path = f.path();
            if path.extension().is_some_and(|x| x == "jsonl") {
                out.push(path);
            } else if path.is_dir()
                && let Ok(sub) = fs::read_dir(path.join("subagents"))
            {
                out.extend(
                    sub.flatten()
                        .map(|e| e.path())
                        .filter(|p| p.extension().is_some_and(|x| x == "jsonl")),
                );
            }
        }
    }
    out.sort();
    out
}

/// For a subagent's transcript (`<session>/subagents/agent-<id>.jsonl`): its
/// type from the `agent-<id>.meta.json` beside it, else its id.
/// A subagent transcript's subagent name.
pub fn subagent_name(t: &Path) -> Option<String> {
    if t.parent()?.file_name()? != "subagents" {
        return None;
    }
    let stem = t.file_stem()?.to_str()?;
    let meta = t.with_file_name(format!("{stem}.meta.json"));
    let kind = fs::read(&meta)
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|v| v.get("agentType")?.as_str().map(str::to_owned));
    Some(kind.unwrap_or_else(|| stem.trim_start_matches("agent-").to_owned()))
}

/// The `usage` command.
pub fn command() -> Command {
    Command::new("usage")
        .about("Token use by every session, from the harnesses' own records (design 24)")
        .args_conflicts_with_subcommands(true)
        .arg(
            Arg::new("by")
                .long("by")
                .value_name("GROUP")
                .value_parser(["harness", "model", "repo", "track", "day", "billing", "agent", "tier", "activity"])
                .default_value("harness")
                .help("Group the last 30 days by this; `activity` splits doing the work from overhead"),
        )
        .arg(crate::output::json_flag())
        .subcommand(
            Command::new("scan")
                .about("Read what the harnesses recorded since the last scan into the ledger")
                .arg(crate::output::json_flag()),
        )
}

/// The Claude Code configuration directory.
pub fn claude_dir() -> Option<PathBuf> {
    foremain_adapters::Harness::ClaudeCode.config_dir(&|k| std::env::var(k).ok())
}

/// Every Claude Code transcript on this computer: those of [`claude_dir`], then
/// those of each other account directory under `HOME`.
pub fn all_claude_transcripts() -> Vec<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let accounts = home.map_or_default(|h| crate::sessions::account_setup::account_dirs(&h));
    transcripts_once(claude_dir().into_iter().chain(accounts))
}

/// The transcripts under `dirs`, each file once. Accounts can share one
/// `projects` directory through symbolic links; the path of the first
/// directory is kept, because the cursors are keyed by path.
fn transcripts_once(dirs: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
    let mut seen = std::collections::HashSet::new();
    dirs.into_iter()
        .flat_map(|d| claude_transcripts(&d))
        .filter(|t| seen.insert(fs::canonicalize(t).unwrap_or_else(|_| t.clone())))
        .collect()
}

/// This computer's name.
pub fn machine() -> String {
    gethostname::gethostname().to_string_lossy().into_owned()
}

/// What one scan of the harnesses' records added.
#[derive(Debug, Default)]
pub struct Scanned {
    /// Records read.
    pub records: usize,
    /// Calls added to the ledger.
    pub calls: usize,
    /// One line per record that could not be read.
    pub errors: Vec<String>,
}

/// Read what the harnesses recorded since the last scan into the ledger.
pub fn scan(udir: &Path) -> Scanned {
    let base = Meta {
        machine: machine(),
        party: foremain_bus::location::load_config(&foremain_bus::Env::from_process())
            .map_or_else(|_| String::new(), |c| c.party),
        subagent: None,
    };
    let mut out = Scanned::default();
    for t in all_claude_transcripts() {
        out.records += 1;
        let meta = Meta {
            subagent: subagent_name(&t),
            ..base.clone()
        };
        loop {
            match read_record(udir, &t, |s| claude_calls(s, &meta)) {
                Ok(r) => {
                    out.calls += r.calls;
                    if !r.more {
                        break;
                    }
                }
                Err(e) => {
                    out.errors.push(e);
                    break;
                }
            }
        }
    }
    out
}

/// Run `foremain usage ...`.
pub fn run(m: &ArgMatches, io: &mut crate::repo::Io<'_>) -> u8 {
    let udir = match dir() {
        Ok(d) => d,
        Err(e) => {
            crate::say!(io.err, "foremain usage: {e}");
            return 1;
        }
    };
    if let Some(("scan", sm)) = m.subcommand() {
        let Scanned {
            records: files,
            calls,
            errors,
        } = scan(&udir);
        if sm.get_flag("json") {
            crate::say!(
                io.out,
                "{}",
                crate::output::stamped(
                    foremain_core::schema::Output::UsageScan,
                    &serde_json::json!({"records": files, "calls_added": calls, "errors": errors})
                )
            );
        } else {
            crate::say!(
                io.out,
                "read {files} Claude Code record(s); {calls} call(s) added"
            );
            for e in &errors {
                crate::say!(io.err, "  {e}");
            }
        }
        return 0;
    }
    let now = crate::sessions::ctx::unix_now();
    let calls = load(&udir, now - 31 * 86_400);
    let by = m.get_one::<String>("by").map_or("harness", String::as_str);
    let s = summary(&calls, now, by);
    if m.get_flag("json") {
        crate::say!(
            io.out,
            "{}",
            crate::output::stamped(foremain_core::schema::Output::Usage, &s)
        );
    } else {
        let _ = write!(io.out, "{}", render(&s));
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta() -> Meta {
        Meta {
            machine: "host-a".into(),
            ..Meta::default()
        }
    }

    #[test]
    fn a_line_longer_than_one_read_does_not_stop_the_record() {
        let t = tempfile::tempdir().unwrap();
        let record = t.path().join("s.jsonl");
        let long = "x".repeat(usize::try_from(MAX_READ).unwrap() + 10);
        fs::write(&record, format!("{long}\nlast\n")).unwrap();
        let seen = std::cell::RefCell::new(Vec::new());
        let read = || {
            read_record(t.path(), &record, |s| {
                seen.borrow_mut().extend(s.lines().map(str::len));
                Vec::new()
            })
            .unwrap()
        };
        assert!(read().more);
        assert!(!read().more);
        assert_eq!(*seen.borrow(), [long.len(), 4]);
    }

    #[cfg(unix)]
    #[test]
    fn every_account_directory_is_read_and_a_shared_transcript_once() {
        let t = tempfile::tempdir().unwrap();
        let dir = |n: &str| t.path().join(n);
        for (d, f) in [(".claude", "a.jsonl"), (".claude-acct-own", "b.jsonl")] {
            fs::create_dir_all(dir(d).join("projects/p")).unwrap();
            fs::write(dir(d).join("projects/p").join(f), "").unwrap();
        }
        fs::create_dir_all(dir(".claude-acct-linked")).unwrap();
        std::os::unix::fs::symlink(dir(".claude/projects"), dir(".claude-acct-linked/projects"))
            .unwrap();
        let got = transcripts_once([".claude", ".claude-acct-linked", ".claude-acct-own"].map(dir));
        assert_eq!(
            got,
            [
                dir(".claude/projects/p/a.jsonl"),
                dir(".claude-acct-own/projects/p/b.jsonl")
            ]
        );
    }

    fn assistant(req: &str, id: &str, out: u64, ts: &str) -> String {
        format!(
            "{{\"type\":\"assistant\",\"requestId\":\"{req}\",\"sessionId\":\"s1\",\"cwd\":\"/w\",\"timestamp\":\"{ts}\",\"message\":{{\"id\":\"{id}\",\"model\":\"m1\",\"content\":\"secret text\",\"usage\":{{\"input_tokens\":2,\"cache_creation_input_tokens\":100,\"cache_read_input_tokens\":300,\"output_tokens\":{out},\"output_tokens_details\":{{\"thinking_tokens\":5}}}}}}}}\n"
        )
    }

    #[test]
    fn split_responses_count_once_with_their_last_line() {
        let text = assistant("r1", "m1", 10, "2026-12-01T10:00:00Z")
            + &assistant("r1", "m1", 40, "2026-12-01T10:00:01.250Z")
            + "{\"type\":\"user\",\"message\":{\"content\":\"hi\"}}\n"
            + &assistant("r2", "m2", 7, "2026-12-01T10:01:00Z");
        let calls = claude_calls(&text, &meta());
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].call_id, "r1/m1");
        assert_eq!(
            calls[0].tokens.output,
            Some(40),
            "the last line of a response counts"
        );
        assert_eq!(calls[0].tokens.cache_read, Some(300));
        assert_eq!(calls[0].tokens.reasoning, Some(5));
        assert_eq!(calls[0].ts, "2026-12-01T10:00:01Z", "whole seconds");
        let line = serde_json::to_string(&calls[0]).unwrap();
        assert!(!line.contains("secret"), "numbers only: {line}");
    }

    #[test]
    fn a_rescan_adds_nothing_and_appends_are_read_once() {
        let t = tempfile::tempdir().unwrap();
        let rec = t.path().join("s1.jsonl");
        let udir = t.path().join("usage");
        fs::write(&rec, assistant("r1", "m1", 10, "2026-12-01T10:00:00Z")).unwrap();
        let parse = |s: &str| claude_calls(s, &meta());
        assert_eq!(read_record(&udir, &rec, parse).unwrap().calls, 1);
        assert_eq!(
            read_record(&udir, &rec, parse).unwrap().calls,
            0,
            "nothing new"
        );
        // A half-written line waits.
        let more = assistant("r2", "m2", 3, "2026-12-01T11:00:00Z");
        let (a, b) = more.split_at(30);
        fs::OpenOptions::new()
            .append(true)
            .open(&rec)
            .unwrap()
            .write_all(a.as_bytes())
            .unwrap();
        assert_eq!(read_record(&udir, &rec, parse).unwrap().calls, 0);
        fs::OpenOptions::new()
            .append(true)
            .open(&rec)
            .unwrap()
            .write_all(b.as_bytes())
            .unwrap();
        assert_eq!(read_record(&udir, &rec, parse).unwrap().calls, 1);
        // Even a duplicate line in the ledger is counted once.
        append(&udir, &claude_calls(&more, &meta())).unwrap();
        let since = foremain_core::session::parse_rfc3339("2026-11-15T00:00:00Z").unwrap();
        let calls = load(&udir, since);
        assert_eq!(calls.len(), 2);
        let now = foremain_core::session::parse_rfc3339("2026-12-01T12:00:00Z").unwrap();
        let s = summary(&calls, now, "model");
        assert_eq!(s["windows"][0]["calls"], 2);
        assert_eq!(s["windows"][0]["tokens"]["output"], 13);
        assert_eq!(s["groups"][0]["key"], "m1");
        assert!(render(&s).contains("recorded: claude-code"));
    }

    fn tool_call(id: &str, tool: &str, input: &str, out: u64) -> String {
        format!(
            "{{\"type\":\"assistant\",\"requestId\":\"r{id}\",\"sessionId\":\"s1\",\"cwd\":\"/src/repo/.foremain/worktrees/t\",\"gitBranch\":\"track/billing\",\"timestamp\":\"2026-12-01T10:00:00Z\",\"message\":{{\"id\":\"m{id}\",\"model\":\"claude-opus-5-5\",\"content\":[{{\"type\":\"tool_use\",\"name\":\"{tool}\",\"input\":{input}}}],\"usage\":{{\"input_tokens\":10,\"output_tokens\":{out}}}}}}}\n"
        )
    }

    #[test]
    fn counts_not_recorded_are_absent_and_fields_are_derived() {
        let calls = claude_calls(&tool_call("1", "Edit", "{}", 4), &meta());
        let c = &calls[0];
        assert_eq!(c.tokens.reasoning, None, "not recorded, not zero");
        assert_eq!(c.tokens.cache_read, None);
        let line = serde_json::to_string(c).unwrap();
        assert!(
            !line.contains("reasoning") && !line.contains("cache_read"),
            "{line}"
        );
        assert_eq!(c.repo, "/src/repo");
        assert_eq!(c.track, "billing");
        assert_eq!(c.provider, "anthropic");
        assert_eq!(c.tier, "frontier");
        assert_eq!(c.agent, "main");
        assert_eq!(c.activity, "edit");
    }

    #[test]
    fn activities_split_work_from_overhead() {
        let cases = [
            ("Edit", "{}", "edit"),
            ("Read", "{}", "read"),
            ("Bash", r#"{"command":"cargo test -p x"}"#, "build-test"),
            (
                "Bash",
                r#"{"command":"ssh h 'cd x && cargo clippy'"}"#,
                "remote",
            ),
            ("Bash", r#"{"command":"cd /w && cargo test"}"#, "build-test"),
            ("Bash", r#"{"command":"FOO=1 make check"}"#, "build-test"),
            (
                "Bash",
                r#"{"command":"timeout 900 cargo test -q"}"#,
                "build-test",
            ),
            (
                "Bash",
                r#"{"command":"curl -s https://example.com"}"#,
                "remote",
            ),
            ("Bash", r#"{"command":"cat file.rs"}"#, "read"),
            ("Bash", r#"{"command":"sed -n 1,20p a.rs"}"#, "read"),
            ("Bash", r#"{"command":"sed -i s/a/b/ a.rs"}"#, "edit"),
            ("Bash", r#"{"command":"find . -name x"}"#, "read"),
            (
                "Bash",
                r#"{"command":"find . -name x -delete"}"#,
                "shell-unclassified",
            ),
            ("Bash", r#"{"command":"gh pr checks 5"}"#, "ci-poll"),
            ("Bash", r#"{"command":"sleep 30"}"#, "wait"),
            ("Bash", r#"{"command":"git -C /w commit -m x"}"#, "git-pr"),
            ("Bash", r#"{"command":"git diff --stat"}"#, "git-pr"),
            ("Bash", r#"{"command":"abus info hi"}"#, "messaging"),
            (
                "Bash",
                r#"{"command":"python3 x.py"}"#,
                "shell-unclassified",
            ),
            ("SendMessage", "{}", "messaging"),
            ("Monitor", "{}", "wait"),
            ("ToolSearch", "{}", "tooling"),
        ];
        for (i, (tool, input, want)) in cases.iter().enumerate() {
            let c = claude_calls(&tool_call(&i.to_string(), tool, input, 1), &meta());
            assert_eq!(c[0].activity, *want, "{tool} {input}");
        }
        let reply = assistant("r", "m", 1, "2026-12-01T10:00:00Z");
        assert_eq!(claude_calls(&reply, &meta())[0].activity, "status");

        // Work 1 edit call (10 + 5x8 = 50) against overhead 1 ci-poll call (10 + 5x2 = 20).
        let text = tool_call("a", "Edit", "{}", 8)
            + &tool_call("b", "Bash", r#"{"command":"gh run watch"}"#, 2);
        let calls = claude_calls(&text, &meta());
        let now = foremain_core::session::parse_rfc3339("2026-12-01T12:00:00Z").unwrap();
        let s = summary(&calls, now, "activity");
        let work = s["split"]["work"]["share_weighted"].as_f64().unwrap();
        assert!((work - 50.0 / 70.0).abs() < 1e-9, "{work}");
        let r = render(&s);
        assert!(r.contains("work 71% · overhead 29% · other 0%"), "{r}");
        assert!(
            r.contains("billing map (design 24.4) is not set") || r.contains("billing map"),
            "{r}"
        );
    }

    #[test]
    fn shell_commands_are_classed_by_the_program_they_run() {
        let cases = [
            ("cd /w\ngit status", Activity::GitPr),
            ("# what is open\ngh pr list", Activity::GitPr),
            ("for f in a b; do cat $f; done", Activity::Read),
            (
                "for n in 1 2\ndo\n  grep -n x f$n\ndone | sort",
                Activity::Read,
            ),
            ("if [ -f x ]; then cargo test; fi", Activity::BuildTest),
            ("if grep -q x f; then echo y; fi", Activity::Read),
            ("echo '== logs'; tail -n 50 log", Activity::Read),
            ("F=/tmp/x; jq -r .a $F | head", Activity::Read),
            ("awk '{print $1}' f | sort | uniq -c", Activity::Read),
            ("sed 's/a/b/' f", Activity::Read),
            ("sed -i '' 's/a/b/' f", Activity::Edit),
            ("/usr/bin/grep -r x .", Activity::Read),
            ("python3 -m pytest -q tests", Activity::BuildTest),
            ("python3 x.py", Activity::ShellUnclassified),
            ("echo hi > f.txt", Activity::ShellUnclassified),
            ("set -e\nbats tests/a.bats", Activity::BuildTest),
            ("cd x || exit 1\nmake", Activity::BuildTest),
            ("while true; do sleep 5; done", Activity::Wait),
            ("S=$(gh pr list --json number)", Activity::GitPr),
            ("N=$(wc -l < f)", Activity::Read),
        ];
        for (cmd, want) in cases {
            assert_eq!(Activity::of_shell(cmd), want, "{cmd:?}");
        }
    }

    #[test]
    fn an_unclassified_shell_command_is_never_work() {
        let text = tool_call("a", "Edit", "{}", 8)
            + &tool_call("b", "Bash", r#"{"command":"python3 x.py"}"#, 8);
        let calls = claude_calls(&text, &meta());
        let now = foremain_core::session::parse_rfc3339("2026-12-01T12:00:00Z").unwrap();
        let s = summary(&calls, now, "activity");
        let pct = |k: &str| s["split"][k]["share_weighted"].as_f64().unwrap();
        assert!((pct("work") - 0.5).abs() < 1e-9);
        assert!((pct("other") - 0.5).abs() < 1e-9);
        assert!(pct("overhead").abs() < 1e-9);
        assert!(render(&s).contains("shell-unclassified (other)"));
    }

    #[test]
    fn subagents_are_named_from_their_meta_file() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("sess/subagents");
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("agent-abc.jsonl");
        fs::write(&file, "").unwrap();
        assert_eq!(subagent_name(&file).as_deref(), Some("abc"));
        fs::write(
            dir.join("agent-abc.meta.json"),
            r#"{"agentType":"reviewer"}"#,
        )
        .unwrap();
        assert_eq!(subagent_name(&file).as_deref(), Some("reviewer"));
        assert_eq!(subagent_name(&tmp.path().join("main.jsonl")), None);
        let m = Meta {
            subagent: Some("reviewer".into()),
            ..meta()
        };
        let c = claude_calls(&tool_call("1", "Read", "{}", 1), &m);
        assert_eq!(c[0].agent, "subagent:reviewer");
    }

    #[test]
    fn a_record_past_the_read_cap_is_read_in_parts() {
        let t = tempfile::tempdir().unwrap();
        let rec = t.path().join("big.jsonl");
        let udir = t.path().join("usage");
        let mut text = String::new();
        let mut n = 0;
        while text.len() as u64 <= MAX_READ + 4096 {
            text.push_str(&assistant(
                &format!("r{n}"),
                &format!("m{n}"),
                1,
                "2026-12-01T10:00:00Z",
            ));
            n += 1;
        }
        fs::write(&rec, &text).unwrap();
        let parse = |s: &str| claude_calls(s, &meta());
        let first = read_record(&udir, &rec, parse).unwrap();
        assert!(first.more);
        let second = read_record(&udir, &rec, parse).unwrap();
        assert!(!second.more);
        assert_eq!(first.calls + second.calls, n);
    }

    #[cfg(unix)]
    #[test]
    fn the_ledger_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir().unwrap();
        let udir = t.path().join("usage");
        append(
            &udir,
            &claude_calls(&assistant("r", "m", 1, "2026-12-01T00:00:00Z"), &meta()),
        )
        .unwrap();
        let m = fs::metadata(udir.join("ledger-2026-12.jsonl")).unwrap();
        assert_eq!(m.permissions().mode() & 0o777, 0o600);
    }
}
