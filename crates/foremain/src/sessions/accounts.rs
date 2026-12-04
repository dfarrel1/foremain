//! Harness accounts on this computer: which sessions use each, its usage
//! against each limit with the reset time, and whether it is maxed out
//! (shown by `foremain top`, `foremain lens` and `foremain sessions
//! accounts`).
//!
//! A collector writes `${XDG_STATE_HOME}/foremain/accounts.json`
//! (`accounts.v1`) at most every 10 minutes, under a lock; the views only
//! read that cache. It reads what the harnesses write in their own records
//! and never a credential file:
//!
//! | Harness | Account | Limits |
//! |---|---|---|
//! | Claude Code | each config directory (`~/.claude`, `CLAUDE_CONFIG_DIR`, `sessions.claude_config_dirs`); its name is `oauthAccount.emailAddress` in that directory's `.claude.json` | the notice Claude Code writes into a transcript when a limit is hit ("You've hit your 5-hour limit · resets 5:30pm (Europe/Berlin)"); maxed until a later model call in that account succeeds |
//! | Codex CLI | `CODEX_HOME` (default `~/.codex`), named by the directory | the newest rollout's `rate_limits`: used percent, window and reset per limit |
//! | others | unknown | unknown |

use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::ctx::Ctx;

/// The cache's schema.
pub const SCHEMA: &str = "accounts.v1";

/// The collector runs at most this often.
pub const EVERY_SECS: i64 = 600;

/// A record counts when it changed this recently (seconds).
const RECENT_SECS: i64 = 8 * 86_400;

/// A session counts as using an account when its record changed this
/// recently (seconds).
const LIVE_SECS: i64 = 30 * 60;

/// Bytes read from the end of each record.
const TAIL: u64 = 512 * 1024;

/// One limit of one account.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Limit {
    /// The harness's name for it: `5-hour`, `weekly`, `primary`, ...
    pub name: String,
    /// Percent used, where the harness reports it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_percent: Option<f64>,
    /// The limit was hit and no call has succeeded since.
    pub maxed: bool,
    /// When it resets, as the harness says it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub resets: String,
    /// When this was last seen (Unix seconds).
    pub seen_at: i64,
}

/// One account of one harness on this computer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Account {
    /// `claude-code`, `codex`, ...
    pub harness: String,
    /// Its name: an account email where the harness's config names one,
    /// otherwise the config directory; `unknown` when neither is known.
    pub account: String,
    /// The config directory it lives in.
    pub home: String,
    /// Sessions whose records changed in the last 30 minutes.
    pub sessions: Vec<String>,
    /// Limits, newest first; empty when the harness reports none.
    pub limits: Vec<Limit>,
    /// The short name sessions refer to it by: `default` for `~/.claude`,
    /// `<name>` for `~/.claude-acct-<name>`.
    #[serde(default)]
    pub name: String,
    /// When its current usage was last read (Unix seconds); 0 when the
    /// limits come only from transcript notices.
    #[serde(default)]
    pub usage_at: i64,
    /// Why reading the current usage failed, when it did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_error: Option<String>,
}

impl Account {
    /// Any limit is maxed.
    pub fn maxed(&self) -> bool {
        self.limits.iter().any(|l| l.maxed)
    }
}

/// `accounts.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Cache {
    /// Always `accounts.v1`.
    pub schema: String,
    /// This computer.
    pub machine: String,
    /// When it was collected (Unix seconds).
    pub collected_at: i64,
    /// Every account found.
    pub accounts: Vec<Account>,
}

fn mtime(p: &Path) -> Option<i64> {
    let t = fs::metadata(p).ok()?.modified().ok()?;
    i64::try_from(t.duration_since(SystemTime::UNIX_EPOCH).ok()?.as_secs()).ok()
}

/// The last [`TAIL`] bytes of a file, from the first whole line.
fn tail(p: &Path) -> String {
    let Ok(mut f) = fs::File::open(p) else {
        return String::new();
    };
    let len = f.metadata().map_or(0, |m| m.len());
    let from = len.saturating_sub(TAIL);
    if f.seek(SeekFrom::Start(from)).is_err() {
        return String::new();
    }
    let mut buf = Vec::new();
    let _ = f.read_to_end(&mut buf);
    let start = if from == 0 {
        0
    } else {
        buf.iter()
            .position(|&b| b == b'\n')
            .map_or(buf.len(), |i| i + 1)
    };
    String::from_utf8_lossy(&buf[start..]).into_owned()
}

/// A Claude Code limit notice: (`5-hour`, `5:30pm (Europe/Berlin)`).
pub fn claude_limit_notice(text: &str) -> Option<(String, String)> {
    let rest = text.strip_prefix("You've hit your ")?;
    let (name, rest) = rest.split_once(" limit")?;
    let resets = rest
        .split_once("resets ")
        .map_or("", |(_, r)| r)
        .trim()
        .to_owned();
    Some((name.trim().to_owned(), resets))
}

fn ts_of(v: &Value) -> Option<i64> {
    let s = v.get("timestamp")?.as_str()?;
    let s = match s.find('.') {
        Some(i) if i == 19 && s.ends_with('Z') => format!("{}Z", &s[..19]),
        _ => s.to_owned(),
    };
    foremain_core::session::parse_rfc3339(&s)
}

/// What one Claude Code transcript says about limits: the newest notice per
/// limit, and the time of the newest real model call.
fn claude_transcript(text: &str) -> (Vec<Limit>, i64) {
    let mut limits: Vec<Limit> = Vec::new();
    let mut last_call = 0;
    for l in text.lines() {
        if !l.contains("\"assistant\"") {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(l) else {
            continue;
        };
        let Some(m) = v.get("message") else { continue };
        let ts = ts_of(&v).unwrap_or(0);
        if m.get("model").and_then(Value::as_str) == Some("<synthetic>") {
            let text = m
                .get("content")
                .and_then(Value::as_array)
                .and_then(|a| a.first())
                .and_then(|c| c.get("text"))
                .and_then(Value::as_str)
                .unwrap_or("");
            if let Some((name, resets)) = claude_limit_notice(text) {
                limits.retain(|x| x.name != name);
                limits.push(Limit {
                    name,
                    used_percent: Some(100.0),
                    maxed: true,
                    resets,
                    seen_at: ts,
                });
            }
        } else if m.get("usage").is_some() {
            last_call = last_call.max(ts);
        }
    }
    (limits, last_call)
}

fn claude_account_name(dir: &Path) -> Option<String> {
    // The account's metadata, next to the config directory's settings; never
    // the credentials, which Claude Code keeps elsewhere.
    let candidates = [dir.join(".claude.json"), dir.with_file_name(".claude.json")];
    for c in candidates {
        let Ok(text) = fs::read_to_string(&c) else {
            continue;
        };
        if let Some(e) = serde_json::from_str::<Value>(&text).ok().and_then(|v| {
            v.get("oauthAccount")?
                .get("emailAddress")?
                .as_str()
                .map(str::to_owned)
        }) {
            return Some(e);
        }
    }
    None
}

fn claude_account(dir: &Path, name: &str, now: i64) -> Option<Account> {
    let projects = fs::read_dir(dir.join("projects")).ok()?;
    let mut limits: Vec<Limit> = Vec::new();
    let mut last_call = 0;
    let mut sessions = Vec::new();
    for p in projects.flatten() {
        let Ok(files) = fs::read_dir(p.path()) else {
            continue;
        };
        for f in files.flatten() {
            let path = f.path();
            if path.extension().is_none_or(|x| x != "jsonl") {
                continue;
            }
            let Some(t) = mtime(&path) else { continue };
            if now - t > RECENT_SECS {
                continue;
            }
            if now - t <= LIVE_SECS
                && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
            {
                sessions.push(stem.to_owned());
            }
            let (ls, call) = claude_transcript(&tail(&path));
            last_call = last_call.max(call);
            for l in ls {
                match limits.iter_mut().find(|x| x.name == l.name) {
                    Some(x) if x.seen_at >= l.seen_at => {}
                    Some(x) => *x = l,
                    None => limits.push(l),
                }
            }
        }
    }
    // A call that succeeded after the notice ends it.
    for l in &mut limits {
        if last_call > l.seen_at {
            l.maxed = false;
            l.used_percent = None;
        }
    }
    limits.sort_by_key(|l| std::cmp::Reverse(l.seen_at));
    sessions.sort();
    let home = dir.display().to_string();
    Some(Account {
        harness: "claude-code".into(),
        account: claude_account_name(dir).unwrap_or_else(|| home.clone()),
        home,
        sessions,
        limits,
        name: name.to_owned(),
        usage_at: 0,
        usage_error: None,
    })
}

/// A limit window as people say it: 300 min → `5h`, 10080 → `week`,
/// 43200 → `month`, other whole days → `<n>d`.
pub fn window_name(minutes: u64) -> String {
    match minutes {
        10_080 => "week".into(),
        43_200 => "month".into(),
        m if m > 0 && m % 1440 == 0 => format!("{}d", m / 1440),
        m if m > 0 && m % 60 == 0 => format!("{}h", m / 60),
        m => format!("{m} min"),
    }
}

fn codex_limits(v: &Value, ts: i64) -> Vec<Limit> {
    let Some(rl) = v.get("rate_limits").filter(|r| r.is_object()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for name in ["primary", "secondary"] {
        let Some(l) = rl.get(name).filter(|l| l.is_object()) else {
            continue;
        };
        let used = l.get("used_percent").and_then(Value::as_f64);
        let window = l.get("window_minutes").and_then(Value::as_u64);
        let resets = l
            .get("resets_at")
            .and_then(Value::as_i64)
            .map(foremain_core::session::rfc3339)
            .or_else(|| {
                l.get("resets_in_seconds")
                    .and_then(Value::as_i64)
                    .map(|s| foremain_core::session::rfc3339(ts + s))
            })
            .unwrap_or_default();
        out.push(Limit {
            name: window.map_or_else(|| name.to_owned(), window_name),
            used_percent: used,
            maxed: used.is_some_and(|u| u >= 100.0),
            resets,
            seen_at: ts,
        });
    }
    out
}

fn codex_account(home: &Path, now: i64) -> Option<Account> {
    let root = home.join("sessions");
    if !root.is_dir() {
        return None;
    }
    let mut files: Vec<(i64, PathBuf)> = Vec::new();
    let mut stack = vec![root];
    while let Some(d) = stack.pop() {
        let Ok(rd) = fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x == "jsonl")
                && let Some(t) = mtime(&p)
                && now - t <= RECENT_SECS
            {
                files.push((t, p));
            }
        }
    }
    files.sort();
    let sessions = files
        .iter()
        .filter(|(t, _)| now - t <= LIVE_SECS)
        .filter_map(|(_, p)| p.file_stem().and_then(|s| s.to_str()).map(str::to_owned))
        .collect();
    let mut limits = Vec::new();
    for (t, p) in files.iter().rev() {
        let text = tail(p);
        if let Some(l) = text
            .lines()
            .rev()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .find_map(|v| {
                let pl = v.get("payload")?;
                (pl.get("type")?.as_str()? == "token_count").then(|| codex_limits(pl, *t))
            })
            .filter(|l| !l.is_empty())
        {
            limits = l;
            break;
        }
    }
    let h = home.display().to_string();
    Some(Account {
        harness: "codex".into(),
        account: h.clone(),
        home: h,
        sessions,
        limits,
        name: "codex".into(),
        usage_at: 0,
        usage_error: None,
    })
}

/// How long one `claude -p /usage` may take.
const USAGE_TIMEOUT: Duration = Duration::from_secs(90);

/// The short name of a Claude Code usage line: `Current session` → `5h`,
/// `Current week (all models)` → `week`, `Current week (X)` → `week X`.
pub fn short_limit(label: &str) -> String {
    let l = label.trim();
    let lower = l.to_ascii_lowercase();
    if lower.starts_with("current session") {
        return "5h".into();
    }
    if lower.starts_with("current week")
        && let (Some(i), Some(j)) = (l.find('('), l.rfind(')'))
        && i < j
    {
        let inner = l[i + 1..j].trim();
        return if inner.eq_ignore_ascii_case("all models") {
            "week".into()
        } else {
            format!("week {inner}")
        };
    }
    l.strip_prefix("Current ").unwrap_or(l).to_owned()
}

/// The limits in `claude -p /usage` output: lines like
/// `Current week (all models): 64% used · resets Dec 8 at 6:59am (Europe/Berlin)`.
pub fn parse_usage(text: &str, now: i64) -> Vec<Limit> {
    let mut out = Vec::new();
    for line in text.lines() {
        let t = line.trim();
        if !t.to_ascii_lowercase().starts_with("current ") {
            continue;
        }
        let Some((label, rest)) = t.split_once(':') else {
            continue;
        };
        let Some(pct_end) = rest.find('%') else {
            continue;
        };
        let Ok(pct) = rest[..pct_end].trim().parse::<f64>() else {
            continue;
        };
        let after = &rest[pct_end + 1..];
        if !after.trim_start().to_ascii_lowercase().starts_with("used") {
            continue;
        }
        let resets = after.find("resets").map_or_else(String::new, |i| {
            after[i + "resets".len()..].trim().to_owned()
        });
        out.push(Limit {
            name: short_limit(label),
            used_percent: Some(pct),
            maxed: pct >= 100.0,
            resets,
            seen_at: now,
        });
    }
    out
}

fn claude_bin(ctx: &Ctx) -> String {
    if let Some(b) = ctx.env.get("CLAUDE_BIN").filter(|b| !b.is_empty()) {
        return b.to_owned();
    }
    // A command run over SSH gets a bare PATH; look where installs put it.
    for c in [
        ctx.home.join(".local/bin/claude"),
        ctx.home.join(".claude/local/claude"),
        PathBuf::from("/opt/homebrew/bin/claude"),
        PathBuf::from("/usr/local/bin/claude"),
    ] {
        if c.is_file() {
            return c.display().to_string();
        }
    }
    "claude".into()
}

/// The account's current usage, from `claude -p /usage` run with that
/// account's config directory, in an empty folder, with no API key (which
/// would report API usage instead of the subscription's).
fn claude_usage(ctx: &Ctx, name: &str, dir: &Path) -> Result<Vec<Limit>, String> {
    let work = ctx.state.join("accounts-probe");
    foremain_sys::fsx::ensure_private_dir(&work).map_err(|e| e.to_string())?;
    let mut cmd = foremain_sys::proc::Cmd::new(claude_bin(ctx))
        .args([
            "-p",
            "/usage",
            "--no-session-persistence",
            "--strict-mcp-config",
            "--setting-sources",
            "project",
        ])
        .dir(Some(&work))
        .env_remove("ANTHROPIC_API_KEY")
        .env_remove("CLAUDECODE")
        .timeout(USAGE_TIMEOUT);
    cmd = if name == "default" {
        cmd.env_remove("CLAUDE_CONFIG_DIR")
    } else {
        cmd.env("CLAUDE_CONFIG_DIR", dir)
    };
    let o = cmd.run();
    let text = match &o {
        foremain_git::Outcome::Success(out) | foremain_git::Outcome::Failed(out) => {
            format!("{}\n{}", out.stdout, out.stderr)
        }
        other => return Err(crate::tools::common::describe("claude -p /usage", other)),
    };
    let limits = parse_usage(&text, ctx.now);
    if limits.is_empty() {
        let last = text
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("no usage lines");
        return Err(short(last.trim(), 100));
    }
    Ok(limits)
}

/// Collect every account now; with `usage`, also read each Claude Code
/// account's current usage (seconds per account).
pub fn collect(ctx: &Ctx) -> Cache {
    let usage = ctx.accounts_on();
    let mut accounts: Vec<Account> = Vec::new();
    for (name, dir) in ctx.claude_dirs() {
        let Some(mut a) = claude_account(&dir, &name, ctx.now) else {
            continue;
        };
        if usage {
            match claude_usage(ctx, &name, &dir) {
                Ok(l) => {
                    a.limits = l;
                    a.usage_at = ctx.now;
                }
                Err(e) => a.usage_error = Some(e),
            }
        }
        accounts.push(a);
    }
    let codex_home = ctx
        .env
        .get("CODEX_HOME")
        .map_or_else(|| ctx.home.join(".codex"), PathBuf::from);
    accounts.extend(codex_account(&codex_home, ctx.now));
    Cache {
        schema: SCHEMA.into(),
        machine: ctx.machine.clone(),
        collected_at: ctx.now,
        accounts,
    }
}

/// Forget the usage of every Claude Code account whose config directory
/// is now signed in to another account (a `/login` since the read): its
/// limits were the old account's. The new account's name is taken and its
/// usage is unknown until the next read. True when any changed.
pub fn forget_changed_sign_ins(c: &mut Cache) -> bool {
    let mut changed = false;
    for a in &mut c.accounts {
        if a.harness != "claude-code" {
            continue;
        }
        let Some(now_in) = claude_account_name(Path::new(&a.home)) else {
            continue;
        };
        if now_in != a.account {
            a.account = now_in;
            a.limits.clear();
            a.usage_at = 0;
            a.usage_error = None;
            changed = true;
        }
    }
    changed
}

fn cache_path(ctx: &Ctx) -> PathBuf {
    ctx.state.join("accounts.json")
}

/// The cache as stored.
/// The cache as stored, without the usage of any account whose directory
/// has been signed in to another account since ([`forget_changed_sign_ins`]).
pub fn read(ctx: &Ctx) -> Option<Cache> {
    let b = fs::read(cache_path(ctx)).ok()?;
    let mut c = serde_json::from_slice::<Cache>(&b)
        .ok()
        .filter(|c| c.schema == SCHEMA)?;
    forget_changed_sign_ins(&mut c);
    Some(c)
}

/// Collect and write the cache when it is older than [`EVERY_SECS`] (or
/// `force`), under a lock so only one collector runs; returns the cache.
pub fn refresh(ctx: &Ctx, force: bool) -> Result<Cache, String> {
    if !force
        && let Some(c) = read(ctx).filter(|c| {
            ctx.now - c.collected_at < EVERY_SECS
                && c.accounts.iter().all(|a| {
                    a.harness != "claude-code"
                        || a.usage_at > 0
                        || a.usage_error.is_some()
                        || !ctx.accounts_on()
                })
        })
    {
        return Ok(c);
    }
    foremain_sys::fsx::ensure_private_dir(&ctx.state).map_err(|e| e.to_string())?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(ctx.state.join("accounts.lock"))
        .map_err(|e| e.to_string())?;
    if lock.try_lock().is_err() {
        // Another collector is running; keep what is there.
        return read(ctx).ok_or_else(|| "another collector is running".to_owned());
    }
    let c = collect(ctx);
    let text = serde_json::to_vec_pretty(&c).map_err(|e| e.to_string())?;
    foremain_sys::fsx::write_atomic(
        &cache_path(ctx),
        &text,
        foremain_sys::fsx::Mode::Private,
        foremain_sys::fsx::Durability::Atomic,
    )
    .map_err(|e| e.to_string())?;
    Ok(c)
}

/// Start a collector as its own process when the cache is stale; never
/// blocks. For a command that prints and exits, such as `top --json` run
/// over SSH by another computer: a thread would end with the process and
/// the cache would never be written. The child runs `sessions accounts` in
/// its own process group with no terminal, and the collector lock keeps a
/// second one from collecting at the same time.
pub fn refresh_detached(ctx: &Ctx) {
    if read(ctx).is_some_and(|c| ctx.now - c.collected_at < EVERY_SECS) {
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let mut cmd = std::process::Command::new(exe);
    cmd.args(["sessions", "accounts"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Its own process group: the SSH session ending does not end it.
        cmd.process_group(0);
    }
    let _ = cmd.spawn();
}

/// Start a collector on a thread when the cache is stale; never blocks.
/// Only for a long-running process (the `top` screen).
pub fn refresh_in_background(ctx: &Ctx) {
    if read(ctx).is_some_and(|c| ctx.now - c.collected_at < EVERY_SECS) {
        return;
    }
    std::thread::spawn(|| {
        if let Ok(c) = Ctx::from_process() {
            let _ = refresh(&c, false);
        }
    });
}

fn short(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_owned()
    } else {
        format!(
            "…{}",
            s.chars()
                .rev()
                .take(n - 1)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect::<String>()
        )
    }
}

/// One line per account, for a terminal.
pub fn lines(c: &Cache, now: i64) -> Vec<String> {
    c.accounts
        .iter()
        .map(|a| {
            let mut s = format!(
                "{} {} {}  {}  {} session(s)",
                if a.maxed() { "MAXED" } else { "  ok " },
                a.harness,
                if a.name.is_empty() { "?" } else { &a.name },
                short(&a.account, 32),
                a.sessions.len()
            );
            if let Some(e) = &a.usage_error {
                s.push_str(&format!("  usage unreadable: {e}"));
            }
            if a.limits.is_empty() {
                s.push_str("  limits: unknown");
            }
            for l in &a.limits {
                let used = l
                    .used_percent
                    .map_or_else(String::new, |u| format!(" {u:.0}%"));
                let state = if l.maxed { " MAXED" } else { "" };
                let resets = if l.resets.is_empty() {
                    String::new()
                } else {
                    format!(", resets {}", l.resets)
                };
                s.push_str(&format!(
                    "  · {}{used}{state}{resets} (seen {} ago)",
                    l.name,
                    foremain_core::session_view::ago(now, l.seen_at)
                ));
            }
            format!("{s}  [{}]", c.machine)
        })
        .collect()
}

/// One line per bus from the health files the bus daemon writes
/// (`${XDG_STATE_HOME}/agent-bus/health/<bus>.json`): the freshest peer and
/// its age, prefixed `WARN ` past the file's `stale_after` (default 15
/// minutes), on config drift, for a peer never heard, or when the daemon has
/// stopped updating the file. Read directly; nothing is spawned.
pub fn bus_lines(ctx: &Ctx) -> Vec<String> {
    let Ok(dir) = foremain_sys::paths::Paths::from_lookup(|k| ctx.env.get(k).map(str::to_owned))
        .app(foremain_sys::paths::Base::State, "agent-bus")
        .map(|d| d.join("health"))
    else {
        return Vec::new();
    };
    let Ok(rd) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    files.sort();
    files
        .iter()
        .filter_map(|p| fs::read(p).ok())
        .filter_map(|b| serde_json::from_slice::<Value>(&b).ok())
        .map(|v| bus_line(&v, ctx.now))
        .collect()
}

/// The line for one health file. A `health.v2` file (foremain's abusd)
/// names each late direction and the repair under way
/// (`crate::bus_status::short`); a version 1 file (the agent-bus daemon)
/// gives the freshest peer.
pub fn bus_line(v: &Value, now: i64) -> String {
    if v.get("schema").and_then(Value::as_u64).unwrap_or(1) >= 2
        && let Ok(h) = serde_json::from_value::<foremain_core::bus::health::Health>(v.clone())
    {
        let (text, degraded) = crate::bus_status::short(&h, now);
        return if degraded {
            format!("WARN bus {text}")
        } else {
            format!("bus {text}")
        };
    }
    let name = v.get("bus").and_then(Value::as_str).unwrap_or("?");
    // A shared space's file (`<bus>@<space>.json`) names its namespace.
    let bus = match v.get("ns").and_then(Value::as_str) {
        Some(ns) if ns != "internal" && !ns.is_empty() => {
            format!("{name}@{}", ns.strip_prefix("shared/").unwrap_or(ns))
        }
        _ => name.to_owned(),
    };
    let stale = v.get("stale_after").and_then(Value::as_i64).unwrap_or(900);
    let updated = v.get("updated").and_then(Value::as_i64).unwrap_or(0);
    let mut warn: Vec<String> = Vec::new();
    if now - updated > stale {
        warn.push("abusd stopped updating".into());
    }
    let mut best: Option<(&str, i64)> = None;
    if let Some(peers) = v.get("peers").and_then(Value::as_object) {
        for (name, p) in peers {
            let last = ["last_event", "last_canary"]
                .iter()
                .filter_map(|k| p.get(*k).and_then(Value::as_i64))
                .max();
            match last {
                None => warn.push(format!("{name} never heard")),
                Some(t) if best.is_none_or(|(_, b)| t > b) => best = Some((name.as_str(), t)),
                Some(_) => {}
            }
            if p.get("drift")
                .is_some_and(|d| !d.is_null() && d != &Value::Bool(false))
            {
                warn.push(format!("config drift with {name}"));
            }
        }
    }
    let body = match best {
        Some((peer, t)) => {
            if now - t > stale {
                warn.push("no peer within 15 minutes".into());
            }
            format!(
                "bus {bus}: last from {peer} {}",
                foremain_core::session_view::ago(now, t)
            )
        }
        None => format!("bus {bus}: no peer heard"),
    };
    if warn.is_empty() {
        body
    } else {
        format!("WARN {body} ({})", warn.join("; "))
    }
}

/// Current usage older than this is no longer trusted (seconds).
pub const USAGE_STALE_SECS: i64 = 30 * 60;

/// A reset time as short as it reads: `Dec 8 at 6:59am (Europe/Berlin)` →
/// `Dec 8 6:59am Berlin`.
pub fn short_reset(s: &str) -> String {
    let mut t = s.replace(" at ", " ").replace(", ", " ");
    if let (Some(i), Some(j)) = (t.find('('), t.rfind(')'))
        && i < j
    {
        let zone = t[i + 1..j]
            .rsplit('/')
            .next()
            .unwrap_or("")
            .replace('_', " ");
        t = format!("{}{zone}", &t[..i]);
    }
    t.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// One limit as `top` shows it: `week 64%`, `week 100% · resets Dec 4 3:59am UTC`.
pub fn limit_text(l: &Limit, with_reset: bool) -> String {
    let mut s = l.name.clone();
    if let Some(u) = l.used_percent {
        s.push_str(&format!(" {u:.0}%"));
    } else if l.maxed {
        s.push_str(" used up");
    }
    if with_reset && !l.resets.is_empty() {
        s.push_str(&format!(" · resets {}", short_reset(&l.resets)));
    }
    s
}

/// The used-up limit that stops an account, with its reset.
pub fn maxed_reason(a: &Account) -> Option<String> {
    a.limits
        .iter()
        .find(|l| l.maxed)
        .map(|l| limit_text(l, true))
}

/// Each account's limit state, keyed by (`machine`, account name), for
/// [`foremain_core::session_view::reconcile_limits`]: known when its usage
/// was read in the last [`USAGE_STALE_SECS`].
pub fn states(
    caches: &[Cache],
    now: i64,
) -> std::collections::BTreeMap<(String, String), foremain_core::session_view::AccountState> {
    let mut out = std::collections::BTreeMap::new();
    for c in caches {
        for a in &c.accounts {
            if a.name.is_empty() {
                continue;
            }
            out.insert(
                (c.machine.clone(), a.name.clone()),
                foremain_core::session_view::AccountState {
                    known: a.usage_at > 0 && now - a.usage_at < USAGE_STALE_SECS,
                    maxed: maxed_reason(a),
                },
            );
        }
    }
    out
}

/// How old a cache is, for a view's header.
pub fn age(c: &Cache, now: i64) -> Duration {
    Duration::from_secs(u64::try_from(now - c.collected_at).unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(ts: &str, model: &str, text: &str, usage: bool) -> String {
        let usage = if usage {
            ",\"usage\":{\"output_tokens\":1}"
        } else {
            ""
        };
        format!(
            "{{\"type\":\"assistant\",\"timestamp\":\"{ts}\",\"message\":{{\"model\":\"{model}\",\"content\":[{{\"type\":\"text\",\"text\":\"{text}\"}}]{usage}}}}}\n"
        )
    }

    #[test]
    fn a_v2_health_file_names_the_late_direction() {
        let v = serde_json::json!({
            "schema": 2, "bus": "team", "ns": "internal", "me": "host-a", "started": 0,
            "updated": 2000, "stale_after": 900, "degraded_after": 300, "dials": true,
            "peers": {"host-b": {"last_canary": 2000, "last_event": null, "drift": null,
                "reports_heard": true, "report_at": 2000, "heard_me": 900}},
            "repair": {"step": "redial", "peer": "host-b", "at": 1990, "detail": ""}
        });
        assert_eq!(
            bus_line(&v, 2000),
            "WARN bus team: to host-b NOT ARRIVING 18m; repair redial 10s ago"
        );
    }

    #[test]
    fn bus_health_lines_warn_when_quiet_drifting_or_stale() {
        let v = serde_json::json!({"bus": "team", "updated": 1000, "stale_after": 900,
            "peers": {"host-a": {"last_canary": 990, "last_event": null, "drift": null}}});
        assert_eq!(bus_line(&v, 1100), "bus team: last from host-a 1m");
        let mut shared = v.clone();
        shared["ns"] = serde_json::json!("shared/ops");
        assert_eq!(bus_line(&shared, 1100), "bus team@ops: last from host-a 1m");
        assert!(
            bus_line(&v, 2000).starts_with("WARN bus team"),
            "{}",
            bus_line(&v, 2000)
        );
        let v = serde_json::json!({"bus": "b", "updated": 1000, "stale_after": 900,
            "peers": {"x": {"last_canary": null, "last_event": null, "drift": null},
                      "y": {"last_canary": 995, "last_event": 999, "drift": "abusd.json differs"}}});
        let l = bus_line(&v, 1000);
        assert!(l.starts_with("WARN bus b: last from y"), "{l}");
        assert!(
            l.contains("x never heard") && l.contains("config drift with y"),
            "{l}"
        );
    }

    #[test]
    fn limit_notices_parse() {
        assert_eq!(
            claude_limit_notice("You've hit your 5-hour limit · resets 5:30pm (Europe/Berlin)"),
            Some(("5-hour".into(), "5:30pm (Europe/Berlin)".into()))
        );
        assert_eq!(
            claude_limit_notice(
                "You've hit your weekly limit · resets Nov 21 at 12pm (Europe/Madrid)"
            ),
            Some(("weekly".into(), "Nov 21 at 12pm (Europe/Madrid)".into()))
        );
        assert_eq!(claude_limit_notice("API Error: offline"), None);
    }

    #[test]
    fn a_claude_account_is_maxed_until_a_later_call_succeeds() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("claude-a");
        let proj = dir.join("projects/p");
        fs::create_dir_all(&proj).unwrap();
        fs::write(
            dir.join(".claude.json"),
            "{\"oauthAccount\":{\"emailAddress\":\"alice@example.com\"}}",
        )
        .unwrap();
        let notice = "You've hit your 5-hour limit · resets 5:30pm (Europe/Berlin)";
        let text = line("2026-12-01T10:00:00.000Z", "m", "hi", true)
            + &line("2026-12-01T10:05:00.000Z", "<synthetic>", notice, false);
        fs::write(proj.join("s1.jsonl"), &text).unwrap();
        let now = mtime(&proj.join("s1.jsonl")).unwrap();
        let a = claude_account(&dir, "default", now).unwrap();
        assert_eq!(a.account, "alice@example.com");
        assert_eq!(a.sessions, ["s1"]);
        assert!(a.maxed());
        assert_eq!(a.limits[0].resets, "5:30pm (Europe/Berlin)");
        let l = lines(
            &Cache {
                schema: SCHEMA.into(),
                machine: "host-a".into(),
                collected_at: now,
                accounts: vec![a],
            },
            now,
        );
        assert!(
            l[0].starts_with("MAXED claude-code default  alice@example.com  1 session(s)"),
            "{}",
            l[0]
        );

        // A call after the notice: no longer maxed.
        fs::write(
            proj.join("s1.jsonl"),
            text + &line("2026-12-01T15:31:00.000Z", "m", "back", true),
        )
        .unwrap();
        let a = claude_account(&dir, "default", now).unwrap();
        assert!(!a.maxed());
    }

    #[test]
    fn a_new_sign_in_drops_the_old_accounts_usage_and_makes_the_cache_stale() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join(".claude");
        fs::create_dir_all(&dir).unwrap();
        let signed_in = |who: &str| {
            fs::write(
                dir.join(".claude.json"),
                format!("{{\"oauthAccount\":{{\"emailAddress\":\"{who}\"}}}}"),
            )
            .unwrap();
        };
        signed_in("alice@example.com");
        let full = Limit {
            name: "week".into(),
            used_percent: Some(100.0),
            maxed: true,
            resets: "Dec 8".into(),
            seen_at: 100,
        };
        let mut c = Cache {
            schema: SCHEMA.into(),
            machine: "host-a".into(),
            collected_at: 100,
            accounts: vec![Account {
                harness: "claude-code".into(),
                account: "alice@example.com".into(),
                home: dir.display().to_string(),
                sessions: vec!["s1".into()],
                limits: vec![full],
                name: "default".into(),
                usage_at: 100,
                usage_error: None,
            }],
        };
        assert!(!forget_changed_sign_ins(&mut c));
        assert!(c.accounts[0].maxed());

        // The person runs /login with another account: the 100% belongs to
        // the old one, so it is dropped until the new account is read.
        signed_in("bob@example.com");
        assert!(forget_changed_sign_ins(&mut c));
        let a = &c.accounts[0];
        assert_eq!(a.account, "bob@example.com");
        assert!(!a.maxed());
        assert_eq!(a.usage_at, 0);
        let st = states(std::slice::from_ref(&c), 150);
        let s = &st[&("host-a".to_owned(), "default".to_owned())];
        assert!(!s.known);
        assert_eq!(s.maxed, None);
    }

    #[test]
    fn codex_limits_come_from_the_newest_rollout() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path().join("sessions/2026/12/01");
        fs::create_dir_all(&d).unwrap();
        let tc = "{\"type\":\"event_msg\",\"payload\":{\"type\":\"token_count\",\"rate_limits\":{\"primary\":{\"used_percent\":100.0,\"window_minutes\":300,\"resets_in_seconds\":600},\"secondary\":{\"used_percent\":40.0,\"window_minutes\":10080}}}}\n";
        fs::write(d.join("rollout-x.jsonl"), tc).unwrap();
        let now = mtime(&d.join("rollout-x.jsonl")).unwrap();
        let a = codex_account(t.path(), now).unwrap();
        assert_eq!(a.limits.len(), 2);
        assert!(a.limits[0].maxed && !a.limits[1].maxed);
        assert_eq!(a.limits[0].name, "5h");
        assert_eq!(a.limits[1].name, "week");
        assert_ne!(a.limits[0].resets, "");
        assert_eq!(a.limits[1].used_percent, Some(40.0));
    }

    #[test]
    fn usage_output_parses_into_limits() {
        let text = "\n Current session: 2% used · resets Dec 2 at 5:59pm (Europe/Berlin)\nCurrent week (all models): 100% used · resets Dec 4, 3:59am (UTC)\n  Current week (Fable): 15% used\nPermission allow rule ignored\n";
        let l = parse_usage(text, 7);
        let got: Vec<(String, Option<f64>, bool, String)> = l
            .iter()
            .map(|x| (x.name.clone(), x.used_percent, x.maxed, x.resets.clone()))
            .collect();
        assert_eq!(
            got,
            [
                (
                    "5h".into(),
                    Some(2.0),
                    false,
                    "Dec 2 at 5:59pm (Europe/Berlin)".into()
                ),
                (
                    "week".into(),
                    Some(100.0),
                    true,
                    "Dec 4, 3:59am (UTC)".into()
                ),
                ("week Fable".into(), Some(15.0), false, String::new()),
            ]
        );
        assert_eq!(
            short_reset("Dec 2 at 5:59pm (Europe/Berlin)"),
            "Dec 2 5:59pm Berlin"
        );
        assert_eq!(
            limit_text(&l[1], true),
            "week 100% · resets Dec 4 3:59am UTC"
        );
        assert_eq!(parse_usage("Error: not logged in", 7), Vec::<Limit>::new());
    }
}
