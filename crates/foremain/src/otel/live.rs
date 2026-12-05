//! The live path of design 26.3: the hook appends one line per event to a
//! spool file and, at most once a minute at `turn.end` or `session.end`,
//! starts `foremain otel flush` as a detached process. The flush sends what
//! is new since its cursors and moves a cursor only when the collector has
//! accepted the batch.
//!
//! Nothing here may slow a hook or change its decision: every step fails
//! open, and the hook does nothing extra when no endpoint is set.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::sources::{self, HookEvent, Notice, Transcript};
use super::span::{self, Gauge, Span, ns};
use crate::usage::{Activity, Call};

/// The spool is kept near this size; past it the older half is dropped.
pub const SPOOL_CAP: u64 = 16 * 1024 * 1024;

/// The hook starts a flush at most this often (seconds).
pub const FLUSH_EVERY: i64 = 60;

/// A flush lock older than this (seconds) belongs to a flush that died.
const LOCK_STALE: i64 = 600;

/// Bytes one flush reads from one record at most; the rest waits.
const READ_CAP: u64 = 8 * 1024 * 1024;

/// A session's span is sent once it has been idle this long (seconds).
const SESSION_IDLE: u64 = 1800;

/// Sessions, cursors and notices older than this are forgotten (seconds).
const FORGET: u64 = 8 * 86_400;

/// `${XDG_STATE_HOME}/foremain/otel`.
pub fn dir(state: &Path) -> PathBuf {
    state.join("otel")
}

/// One spool line: one hook event, metadata only (26.2).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpoolLine {
    /// When the hook started, Unix nanoseconds.
    pub ts_ns: u64,
    /// Machine.
    pub machine: String,
    /// Harness.
    pub harness: String,
    /// Session.
    pub session: String,
    /// Core event kind.
    pub kind: String,
    /// `allow`, `deny`, `send-back`, `info`.
    pub decision: String,
    /// The refusing guard's id.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub guard: String,
    /// Activity class of the tool call.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub class: String,
    /// Program of a shell command, from the fixed list.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub program: String,
    /// Hash of the command or path.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hash: String,
    /// The hook's run time up to its decision, microseconds.
    pub latency_us: u64,
}

impl SpoolLine {
    /// The class, program and hash of a tool call.
    pub fn tool(&mut self, tool: &foremain_core::event::Tool) {
        use foremain_core::event::Tool;
        match tool {
            Tool::Shell { command } => {
                self.class = Activity::of_shell(command).name().into();
                self.program = sources::program(command).into();
                self.hash = span::text_hash(command);
            }
            Tool::Write { path, .. } => {
                self.class = "edit".into();
                self.hash = span::text_hash(path);
            }
            Tool::Writes { paths, .. } => {
                self.class = "edit".into();
                self.hash = span::text_hash(&paths.join("\n"));
            }
            Tool::Other { name } => {
                let m = serde_json::json!({"content": [{"type": "tool_use", "name": name}]});
                self.class = Activity::of_message(&m).name().into();
            }
        }
    }

    fn span(&self, seq: u64) -> Span {
        sources::hook_span(&HookEvent {
            machine: &self.machine,
            harness: &self.harness,
            session: &self.session,
            kind: &self.kind,
            decision: &self.decision,
            guard: &self.guard,
            class: &self.class,
            program: Some(self.program.as_str()).filter(|p| !p.is_empty()),
            hash: Some(self.hash.as_str()).filter(|h| !h.is_empty()),
            start_ns: self.ts_ns,
            latency_us: Some(self.latency_us),
            seq,
        })
    }
}

/// Append one line to the spool (the hook's only work on most events).
pub fn spool(otel_dir: &Path, line: &SpoolLine) -> std::io::Result<()> {
    let text = serde_json::to_string(line).map_err(std::io::Error::other)?;
    foremain_sys::fsx::append_line(&otel_dir.join("spool.jsonl"), &text, SPOOL_CAP)
}

/// At `turn.end` and `session.end`: start a detached flush when the last one
/// started over [`FLUSH_EVERY`] seconds ago. Returns whether it started one.
pub fn maybe_flush(otel_dir: &Path, now: i64) -> std::io::Result<bool> {
    let stamp = otel_dir.join("last-flush");
    let age = fs::metadata(&stamp)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .map(|d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX));
    if age.is_some_and(|a| a < FLUSH_EVERY) {
        return Ok(false);
    }
    foremain_sys::fsx::write_atomic(
        &stamp,
        now.to_string().as_bytes(),
        foremain_sys::fsx::Mode::Private,
        foremain_sys::fsx::Durability::Atomic,
    )?;
    let exe = std::env::current_exe()?;
    let mut cmd = std::process::Command::new(exe);
    cmd.args(["otel", "flush"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Its own process group: the harness ending the hook's group does
        // not end the flush.
        cmd.process_group(0);
    }
    cmd.spawn()?;
    Ok(true)
}

/// What the flush remembers between runs.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Cursors {
    /// Ledger file name to bytes sent.
    #[serde(default)]
    pub ledger: BTreeMap<String, u64>,
    /// Transcript path to bytes sent.
    #[serde(default)]
    pub transcripts: BTreeMap<String, u64>,
    /// Sessions seen: `harness\tsession` to their state.
    #[serde(default)]
    pub sessions: BTreeMap<String, SessionState>,
    /// Limit notices whose session has not resumed yet.
    #[serde(default)]
    pub notices: Vec<PendingNotice>,
    /// When the last flush finished, Unix seconds.
    #[serde(default)]
    pub last: i64,
}

/// A session as the flush knows it.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SessionState {
    /// Machine.
    pub machine: String,
    /// First call, Unix nanoseconds.
    pub start_ns: u64,
    /// Last call, Unix nanoseconds.
    pub end_ns: u64,
    /// The end its last sent span carried.
    pub sent_end_ns: u64,
    /// Calls seen.
    pub calls: u64,
    /// Repository path.
    #[serde(default)]
    pub repo: String,
    /// Track.
    #[serde(default)]
    pub track: String,
}

/// A limit notice waiting for its session to resume.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingNotice {
    /// Machine.
    pub machine: String,
    /// Session.
    pub session: String,
    /// Limit name.
    pub limit: String,
    /// When, Unix nanoseconds.
    pub ts_ns: u64,
}

fn read_cursors(otel_dir: &Path) -> Option<Cursors> {
    fs::read(otel_dir.join("cursors.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
}

fn write_cursors(otel_dir: &Path, c: &Cursors) -> std::io::Result<()> {
    let text = serde_json::to_vec(c).map_err(std::io::Error::other)?;
    foremain_sys::fsx::write_atomic(
        &otel_dir.join("cursors.json"),
        &text,
        foremain_sys::fsx::Mode::Private,
        foremain_sys::fsx::Durability::Atomic,
    )
}

/// The complete lines of `path` from `offset`, at most [`READ_CAP`] bytes.
fn read_from(path: &Path, offset: u64) -> Option<(String, u64)> {
    let len = fs::metadata(path).ok()?.len();
    let offset = if len < offset { 0 } else { offset };
    if len == offset {
        return Some((String::new(), offset));
    }
    let mut f = fs::File::open(path).ok()?;
    f.seek(SeekFrom::Start(offset)).ok()?;
    let mut buf = Vec::new();
    f.take(READ_CAP).read_to_end(&mut buf).ok()?;
    let end = buf.iter().rposition(|&b| b == b'\n')? + 1;
    buf.truncate(end);
    Some((String::from_utf8_lossy(&buf).into_owned(), offset))
}

fn ledger_files(udir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = fs::read_dir(udir) else {
        return Vec::new();
    };
    let mut v: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
                n.starts_with("ledger-") && Path::new(n).extension().is_some_and(|x| x == "jsonl")
            })
        })
        .collect();
    v.sort();
    v
}

fn size(p: &Path) -> u64 {
    fs::metadata(p).map_or(0, |m| m.len())
}

fn mtime(p: &Path) -> i64 {
    fs::metadata(p)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0))
}

/// Cursors that start at the end of every record: history is the backfill's.
fn fresh(udir: &Path, transcripts: &[PathBuf], now: i64) -> Cursors {
    let mut c = Cursors {
        last: now,
        ..Cursors::default()
    };
    for p in ledger_files(udir) {
        if let Some(n) = p.file_name().and_then(|n| n.to_str()) {
            c.ledger.insert(n.to_owned(), size(&p));
        }
    }
    for t in transcripts {
        c.transcripts.insert(t.display().to_string(), size(t));
    }
    c
}

/// Everything one flush sends, and the cursors to keep once it is accepted.
#[derive(Debug, Default)]
pub struct Batch {
    /// Spans.
    pub spans: Vec<Span>,
    /// Gauges.
    pub gauges: Vec<Gauge>,
    /// Spool files to delete once sent.
    pub spooled: Vec<PathBuf>,
}

/// Apply new ledger calls to the session table and resolve pending notices.
pub fn apply_calls(c: &mut Cursors, calls: &[Call], out: &mut Vec<Span>) {
    let mut by_session: HashMap<&str, Vec<u64>> = HashMap::new();
    for call in calls {
        let at = span::parse_ns(&call.ts).unwrap_or(0);
        by_session
            .entry(call.session.as_str())
            .or_default()
            .push(at);
        let s = c
            .sessions
            .entry(format!("{}\t{}", call.harness, call.session))
            .or_insert_with(|| SessionState {
                machine: call.machine.clone(),
                start_ns: at,
                end_ns: at,
                repo: call.repo.clone(),
                track: call.track.clone(),
                ..SessionState::default()
            });
        s.start_ns = s.start_ns.min(at);
        s.end_ns = s.end_ns.max(at);
        s.calls += 1;
        out.push(sources::call_span(call));
    }
    let mut keep = Vec::new();
    let notices = std::mem::take(&mut c.notices);
    let resolved: Vec<(String, Notice)> = notices
        .into_iter()
        .filter_map(|n| {
            let resumed = by_session
                .get(n.session.as_str())
                .is_some_and(|v| v.iter().any(|t| *t > n.ts_ns));
            if resumed {
                Some((
                    n.machine.clone(),
                    Notice {
                        ts_ns: n.ts_ns,
                        limit: n.limit,
                        session: n.session,
                    },
                ))
            } else {
                keep.push(n);
                None
            }
        })
        .collect();
    out.extend(sources::limit_spans(&resolved, calls, 0));
    c.notices = keep;
}

/// Session spans for sessions idle [`SESSION_IDLE`] seconds whose end moved
/// since their last span; forget what is older than [`FORGET`].
pub fn idle_sessions(c: &mut Cursors, now_ns: u64) -> Vec<Span> {
    let mut out = Vec::new();
    for (k, s) in &mut c.sessions {
        if s.end_ns > s.sent_end_ns
            && now_ns.saturating_sub(s.end_ns) >= SESSION_IDLE * 1_000_000_000
        {
            let (harness, session) = k.split_once('\t').unwrap_or(("", k));
            let mut a = span::Attrs::default();
            a.s("gen_ai.conversation.id", session)
                .s("foremain.harness", harness)
                .s("vcs.repository.name", sources::base_name(&s.repo))
                .s("foremain.track", s.track.as_str())
                .i("foremain.calls", Some(s.calls));
            out.push(Span {
                machine: s.machine.clone(),
                trace_id: span::trace_id(harness, session),
                span_id: span::session_span_id(harness, session),
                parent: None,
                name: "session".into(),
                kind: span::Kind::Internal,
                start_ns: s.start_ns,
                end_ns: s.end_ns,
                attrs: a,
                error: false,
            });
            s.sent_end_ns = s.end_ns;
        }
    }
    let horizon = now_ns.saturating_sub(FORGET * 1_000_000_000);
    c.sessions.retain(|_, s| s.end_ns >= horizon);
    c.notices.retain(|n| n.ts_ns >= horizon);
    out
}

fn log(otel_dir: &Path, now: i64, msg: &str) {
    let line = format!("{} {msg}", foremain_core::session::rfc3339(now));
    let _ = foremain_sys::fsx::append_line(&otel_dir.join("flush.log"), &line, 256 * 1024);
}

/// Take the flush lock; `None` when another flush holds a fresh one.
fn lock(otel_dir: &Path, now: i64) -> Option<PathBuf> {
    let p = otel_dir.join("flush.lock");
    for _ in 0..2 {
        match fs::OpenOptions::new().write(true).create_new(true).open(&p) {
            Ok(_) => return Some(p),
            Err(_) if now - mtime(&p) > LOCK_STALE => {
                let _ = fs::remove_file(&p);
            }
            Err(_) => return None,
        }
    }
    None
}

/// One flush: scan usage, collect what is new, send it, and move the cursors
/// only when every request was accepted.
pub fn flush(state: &Path, base: &str, party: &str, now: i64) -> Result<String, String> {
    let odir = dir(state);
    foremain_sys::fsx::ensure_private_dir(&odir).map_err(|e| e.to_string())?;
    let Some(lock_path) = lock(&odir, now) else {
        return Ok("another flush is running".into());
    };
    let r = flush_locked(&odir, base, party, now);
    let _ = fs::remove_file(lock_path);
    match &r {
        Ok(m) => log(&odir, now, m),
        Err(e) => log(&odir, now, &format!("error: {e}")),
    }
    r
}

/// Tool calls with their results, and limit notices, from the transcripts
/// changed since the last flush.
fn read_transcripts(
    cur: &mut Cursors,
    transcripts: &[PathBuf],
    machine: &str,
    out: &mut Vec<Span>,
) {
    for t in transcripts {
        if mtime(t) < cur.last - 120 {
            continue;
        }
        let key = t.display().to_string();
        let from = cur.transcripts.get(&key).copied().unwrap_or(0);
        let Some((text, start)) = read_from(t, from) else {
            continue;
        };
        let mut r = Transcript::new(machine, crate::usage::subagent_name(t));
        for line in text.split_inclusive('\n') {
            r.line(line.trim_end_matches('\n'), line.len());
        }
        let done = r.resolved_to();
        out.extend(r.tools);
        for n in r.notices {
            let p = PendingNotice {
                machine: machine.to_owned(),
                session: n.session,
                limit: n.limit,
                ts_ns: n.ts_ns,
            };
            if !cur.notices.contains(&p) {
                cur.notices.push(p);
            }
        }
        cur.transcripts.insert(key, start + done as u64);
    }
}

/// Hook spans from the spool; the files read are deleted once sent.
fn read_spool(odir: &Path, b: &mut Batch) -> Result<(), String> {
    let fresh_spool = odir.join("spool.jsonl");
    if fresh_spool.exists() {
        let to = odir.join(format!("spool.{}.sending", std::process::id()));
        if fs::rename(&fresh_spool, &to).is_ok() {
            // A hook that opened the file before the rename finishes its write.
            std::thread::sleep(Duration::from_millis(200));
        }
    }
    let mut seq = 0u64;
    for p in fs::read_dir(odir)
        .map_err(|e| e.to_string())?
        .flatten()
        .map(|e| e.path())
    {
        if p.extension().is_none_or(|x| x != "sending") {
            continue;
        }
        if let Ok(text) = fs::read_to_string(&p) {
            for l in text.lines() {
                if let Ok(s) = serde_json::from_str::<SpoolLine>(l) {
                    b.spans.push(s.span(seq));
                    seq += 1;
                }
            }
        }
        b.spooled.push(p);
    }
    Ok(())
}

/// Bus hop spans from `bus-hops.jsonl`, which `foremain bus`, the delivery
/// hook and `abusd` append to; the files read are deleted once sent.
fn read_hops(odir: &Path, b: &mut Batch) -> Result<(), String> {
    let fresh = odir.join("bus-hops.jsonl");
    if fresh.exists() {
        let to = odir.join(format!("bus-hops.{}.hops-sending", std::process::id()));
        if fs::rename(&fresh, &to).is_ok() {
            // A writer that opened the file before the rename finishes.
            std::thread::sleep(Duration::from_millis(200));
        }
    }
    for p in fs::read_dir(odir)
        .map_err(|e| e.to_string())?
        .flatten()
        .map(|e| e.path())
    {
        if p.extension().is_none_or(|x| x != "hops-sending") {
            continue;
        }
        if let Ok(text) = fs::read_to_string(&p) {
            b.spans.extend(
                text.lines()
                    .filter_map(|l| serde_json::from_str::<foremain_bus::hops::HopLine>(l).ok())
                    .filter_map(|h| sources::hop_span(&h)),
            );
        }
        b.spooled.push(p);
    }
    Ok(())
}

/// Bus health gauges from this machine's health files.
fn bus_gauges(machine: &str, now: i64) -> Vec<Gauge> {
    let Ok(bus) = foremain_sys::paths::Paths::from_process()
        .app(foremain_sys::paths::Base::State, "agent-bus")
    else {
        return Vec::new();
    };
    let Ok(rd) = fs::read_dir(bus.join("health")) else {
        return Vec::new();
    };
    rd.flatten()
        .filter_map(|e| fs::read(e.path()).ok())
        .filter_map(|x| serde_json::from_slice::<serde_json::Value>(&x).ok())
        .flat_map(|v| sources::bus_gauges(&v, machine, now))
        .collect()
}

fn flush_locked(odir: &Path, base: &str, party: &str, now: i64) -> Result<String, String> {
    let udir = crate::usage::dir()?;
    let _ = crate::usage::scan(&udir);
    let machine = crate::usage::machine();
    let transcripts =
        crate::usage::claude_dir().map_or_default(|c| crate::usage::claude_transcripts(&c));
    let Some(mut cur) = read_cursors(odir) else {
        let c = fresh(&udir, &transcripts, now);
        write_cursors(odir, &c).map_err(|e| e.to_string())?;
        return Ok("cursors set at the end of every record; history is sent by --backfill".into());
    };
    let mut b = Batch::default();
    // Ledger lines appended since the last flush.
    let mut calls = Vec::new();
    for p in ledger_files(&udir) {
        let Some(name) = p.file_name().and_then(|n| n.to_str()).map(str::to_owned) else {
            continue;
        };
        let from = cur.ledger.get(&name).copied().unwrap_or(0);
        if let Some((text, start)) = read_from(&p, from) {
            calls.extend(
                text.lines()
                    .filter_map(|l| serde_json::from_str::<Call>(l).ok()),
            );
            cur.ledger.insert(name, start + text.len() as u64);
        }
    }
    apply_calls(&mut cur, &calls, &mut b.spans);
    read_transcripts(&mut cur, &transcripts, &machine, &mut b.spans);
    cur.transcripts.retain(|k, _| {
        Path::new(k).exists() && mtime(Path::new(k)) >= now - i64::try_from(FORGET).unwrap_or(0)
    });
    read_spool(odir, &mut b)?;
    read_hops(odir, &mut b)?;
    b.spans.extend(idle_sessions(&mut cur, ns(now)));
    b.gauges = bus_gauges(&machine, now);
    let c = super::Collected {
        spans: b.spans,
        gauges: b.gauges,
    };
    let sender = super::send::Sender::new(base, Duration::from_secs(20));
    for (path, body) in super::requests(&c, party) {
        sender.post(path, &body)?;
    }
    cur.last = now;
    write_cursors(odir, &cur).map_err(|e| e.to_string())?;
    for p in &b.spooled {
        let _ = fs::remove_file(p);
    }
    Ok(format!(
        "sent {} span(s), {} gauge(s): {}",
        c.spans.len(),
        c.gauges.len(),
        c.counts()["spans"]
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spool_lines_carry_no_text() {
        let mut l = SpoolLine {
            kind: "tool.before".into(),
            ..SpoolLine::default()
        };
        l.tool(&foremain_core::event::Tool::Shell {
            command: "cargo test SECRET_TEXT".into(),
        });
        let text = serde_json::to_string(&l).unwrap();
        assert!(!text.contains("SECRET_TEXT"));
        assert_eq!(l.class, "build-test");
        assert_eq!(l.program, "cargo");
    }

    #[test]
    fn the_hook_starts_a_flush_at_most_once_a_minute() {
        let t = tempfile::tempdir().unwrap();
        let stamp = t.path().join("last-flush");
        fs::write(&stamp, "0").unwrap();
        // A fresh stamp: no flush.
        assert!(!maybe_flush(t.path(), 0).unwrap());
    }

    #[test]
    fn a_notice_resolves_when_its_session_calls_again() {
        let mut c = Cursors::default();
        c.notices.push(PendingNotice {
            machine: "m".into(),
            session: "s".into(),
            limit: "5-hour".into(),
            ts_ns: ns(1_000),
        });
        let call: Call = serde_json::from_str(
            r#"{"schema_version":1,"ts":"1970-01-01T01:00:00Z","harness":"claude-code","session":"s","machine":"m","agent":"main","call_id":"c","model":"x","billing":"unknown","tokens":{"output":1},"source":"transcript","granularity":"call"}"#,
        )
        .unwrap();
        let mut out = Vec::new();
        apply_calls(&mut c, &[call], &mut out);
        assert_eq!(c.notices.len(), 0);
        let wait = out.iter().find(|s| s.name == "usage_limit.wait").unwrap();
        assert_eq!(wait.end_ns - wait.start_ns, ns(3_600 - 1_000));
    }

    #[test]
    fn an_idle_session_is_sent_once_per_end() {
        let mut c = Cursors::default();
        c.sessions.insert(
            "claude-code\ts".into(),
            SessionState {
                machine: "m".into(),
                start_ns: ns(10),
                end_ns: ns(20),
                ..SessionState::default()
            },
        );
        assert_eq!(idle_sessions(&mut c, ns(20 + 60)).len(), 0);
        assert_eq!(idle_sessions(&mut c, ns(20 + 1_800)).len(), 1);
        assert_eq!(idle_sessions(&mut c, ns(20 + 3_600)).len(), 0);
    }
}
