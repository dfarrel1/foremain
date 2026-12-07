//! Context per live session and the context policy (design 25.1).
//!
//! A session's context is the input side of its latest model call: input,
//! cache read and cache write tokens. Every call re-reads it, so a session
//! that answers routine turns ("keep going", status, waiting) with a large
//! context pays for the whole transcript each time. This module measures it
//! per session, names each session's role, and says which sessions are past
//! their role's ceiling.

#![allow(clippy::cast_precision_loss)]

use std::collections::BTreeMap;
use std::fs;
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};

use foremain_core::continuity::Role;
use serde::Serialize;

use super::collect;
use super::ctx::Ctx;
use crate::audit::model::{Session, ToolKind};
use crate::audit::readers;
use crate::usage::Activity;

/// The ceiling for a routine-role session when the config sets none.
pub const DEFAULT_CEILING: u64 = 150_000;
/// A call with more output than this is not routine.
pub const ROUTINE_OUTPUT: u64 = 1_000;
/// How far back "recent turns" reach, in seconds.
pub const RECENT: i64 = 3_600;
/// Of a session with this many recent turns or more, a routine share at or
/// over [`ROUTINE_SHARE`] infers a routine role.
pub const INFER_MIN_TURNS: u32 = 6;
/// See [`INFER_MIN_TURNS`].
pub const ROUTINE_SHARE: f64 = 0.7;
/// How much of a Claude Code transcript's end is read.
const TAIL_BYTES: u64 = 16 << 20;

/// True when call `i` of `s` was routine: short output, no file edit, and
/// no tool that reads, edits, builds or tests.
pub fn routine_call(s: &Session, i: usize) -> bool {
    let Some(c) = s.calls.get(i) else {
        return false;
    };
    c.output <= ROUTINE_OUTPUT
        && !s
            .tools
            .iter()
            .filter(|t| t.call == Some(i))
            .any(|t| matches!(t.kind, ToolKind::Edit { .. }) || Activity::is_work(t.activity))
}

/// What one transcript says about its session's context.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Stats {
    /// Context of the latest call with token counts.
    pub context: Option<u64>,
    /// Unix seconds of the latest call.
    pub last_call: Option<i64>,
    /// Calls since the cut-off.
    pub turns: u32,
    /// Of those, routine ones.
    pub routine: u32,
    /// Of those, ones that edited a file.
    pub edits: u32,
    /// A tool call was started after the latest call and has no result yet.
    pub in_tool: bool,
}

impl Stats {
    /// Routine turns as a share of recent turns.
    pub fn routine_share(&self) -> Option<f64> {
        (self.turns > 0).then(|| f64::from(self.routine) / f64::from(self.turns))
    }
}

/// Measure a read session: its latest context and the calls at or after
/// `since`.
pub fn stats(s: &Session, since: i64) -> Stats {
    let mut st = Stats::default();
    for (i, c) in s.calls.iter().enumerate() {
        if c.has_tokens {
            st.context = Some(c.context());
        }
        st.last_call = Some(c.ts);
        if c.ts >= since {
            st.turns += 1;
            if routine_call(s, i) {
                st.routine += 1;
            }
            if s.tools
                .iter()
                .any(|t| t.call == Some(i) && matches!(t.kind, ToolKind::Edit { .. }))
            {
                st.edits += 1;
            }
        }
    }
    if let Some(l) = s.calls.len().checked_sub(1) {
        let at = s.calls[l].ts;
        st.in_tool = s
            .tools
            .iter()
            .any(|t| t.end.is_none() && (t.call == Some(l) || t.start >= at));
    }
    st
}

/// Read the part of a transcript that holds its latest calls. A Claude Code
/// transcript is read from its last 16 MiB; the others whole.
pub fn read(harness: &str, path: &Path) -> Option<Session> {
    match harness {
        "claude-code" => {
            let mut f = fs::File::open(path).ok()?;
            let len = f.metadata().ok()?.len();
            let start = len.saturating_sub(TAIL_BYTES);
            f.seek(SeekFrom::Start(start)).ok()?;
            let mut bytes = Vec::new();
            f.read_to_end(&mut bytes).ok()?;
            let text = String::from_utf8_lossy(&bytes);
            let text = if start > 0 {
                text.split_once('\n').map_or("", |x| x.1)
            } else {
                &text
            };
            let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
            Some(readers::claude(text, stem, false))
        }
        "codex" => readers::read(path, readers::Format::Codex, 0).ok(),
        "pi" => readers::read(path, readers::Format::Pi, 0).ok(),
        _ => None,
    }
}

/// Where a role came from.
pub type RoleFrom = &'static str;

/// A role named by a session's label: coordinator, lead, reviewer, watcher
/// or relay; `None` when the label names none.
pub fn role_from_label(label: &str) -> Option<&'static str> {
    let n = label.to_ascii_lowercase();
    [
        ("coord", "coordinator"),
        ("lead", "lead"),
        ("review", "reviewer"),
        ("watch", "watcher"),
        ("monitor", "watcher"),
        ("relay", "relay"),
    ]
    .iter()
    .find(|(k, _)| n.contains(k))
    .map(|(_, r)| *r)
}

/// A session's role and where it came from: a role recorded in the ledger
/// (`sessions ledger record --role`), else one its name names (a tab name
/// or a name the person gave; a title is not a name), else one inferred
/// from its recent turns: `routine` when most of at least
/// [`INFER_MIN_TURNS`] turns were routine and none edited a file, else
/// `worker`. The keeper acts only on a recorded or named role.
pub fn role(recorded: Option<Role>, name: Option<&str>, st: &Stats) -> (String, RoleFrom) {
    if let Some(r) = recorded.filter(|r| *r != Role::Worker) {
        return (r.name().to_owned(), "ledger");
    }
    if let Some(r) = name.and_then(role_from_label) {
        return (r.to_owned(), "name");
    }
    if recorded == Some(Role::Worker) {
        return ("worker".to_owned(), "ledger");
    }
    let routine = st.turns >= INFER_MIN_TURNS
        && st.edits == 0
        && st.routine_share().is_some_and(|s| s >= ROUTINE_SHARE);
    (
        if routine { "routine" } else { "worker" }.to_owned(),
        "inferred",
    )
}

/// True for a role whose turns are routine: everything but `worker`.
pub fn is_routine_role(role: &str) -> bool {
    role != "worker"
}

/// The `context:` section of the user config.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ceilings {
    /// `context.ceiling`: the ceiling of a routine role.
    pub default: u64,
    /// `context.roles.<role>`: a ceiling per role.
    pub by_role: BTreeMap<String, u64>,
    /// `context.keeper: handoff`: the keeper hands off a session past its
    /// ceiling (docs/context-policy.md). Off unless set.
    pub keeper_hands_off: bool,
}

impl Default for Ceilings {
    fn default() -> Self {
        Self {
            default: DEFAULT_CEILING,
            by_role: BTreeMap::new(),
            keeper_hands_off: false,
        }
    }
}

impl Ceilings {
    /// Parse the user config's text.
    pub fn parse(text: &str) -> Self {
        let v: serde_norway::Value =
            serde_norway::from_str(text).unwrap_or(serde_norway::Value::Null);
        let c = v.get("context");
        let mut out = Self::default();
        if let Some(n) = c
            .and_then(|c| c.get("ceiling"))
            .and_then(serde_norway::Value::as_u64)
        {
            out.default = n;
        }
        if let Some(m) = c
            .and_then(|c| c.get("roles"))
            .and_then(serde_norway::Value::as_mapping)
        {
            for (k, v) in m {
                if let (Some(k), Some(v)) = (k.as_str(), v.as_u64()) {
                    out.by_role.insert(k.to_ascii_lowercase(), v);
                }
            }
        }
        out.keeper_hands_off = c
            .and_then(|c| c.get("keeper"))
            .and_then(serde_norway::Value::as_str)
            == Some("handoff");
        out
    }

    /// Read `<config dir>/foremain/config.yaml`.
    pub fn read(config_dir: &Path) -> Self {
        Self::parse(
            &fs::read_to_string(config_dir.join("foremain/config.yaml")).unwrap_or_default(),
        )
    }

    /// The ceiling of a role.
    pub fn of(&self, role: &str) -> u64 {
        self.by_role.get(role).copied().unwrap_or(self.default)
    }
}

/// The user config folder of a context.
pub fn config_dir(ctx: &Ctx) -> PathBuf {
    ctx.env
        .get("XDG_CONFIG_HOME")
        .filter(|s| s.starts_with('/'))
        .map_or_else(|| ctx.home.join(".config"), PathBuf::from)
}

/// One live session's context.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Row {
    /// Computer.
    pub machine: String,
    /// Harness.
    pub harness: String,
    /// Session id.
    pub session_id: String,
    /// Its label (tab name, name, title or folder).
    pub label: String,
    /// `busy`, `idle`, `ask`, `limit`.
    pub state: String,
    /// Its role.
    pub role: String,
    /// `ledger`, `name` or `inferred`.
    pub role_from: RoleFrom,
    /// Context of its latest call, in tokens; `None` when unknown.
    pub context: Option<u64>,
    /// Its role's ceiling.
    pub ceiling: u64,
    /// A routine-role session past its ceiling.
    pub over: bool,
    /// Calls in the last hour.
    pub turns_last_hour: u32,
    /// Of those, routine ones.
    pub routine_last_hour: u32,
    /// A tool call is running.
    pub in_tool: bool,
}

/// Recorded roles from this computer's ledger, by session id.
pub fn recorded_roles(ctx: &Ctx) -> BTreeMap<String, Role> {
    super::ledger::load_all(ctx)
        .into_iter()
        .map(|e| (e.session_id, e.role))
        .collect()
}

/// Every live session on this computer, largest context first.
pub fn list(ctx: &Ctx) -> Vec<Row> {
    let claude = collect::claude_transcripts(ctx);
    let codex = collect::codex_transcripts(ctx);
    let pi = collect::pi_transcripts(ctx);
    let roles = recorded_roles(ctx);
    let ceilings = Ceilings::read(&config_dir(ctx));
    let mut rows: Vec<Row> = collect::snapshot(ctx)
        .into_iter()
        .map(|r| {
            let path = match r.harness.as_str() {
                "claude-code" => claude.get(&r.session_id),
                "codex" => codex.get(&r.session_id),
                "pi" => pi.get(&r.session_id),
                _ => None,
            };
            let st = path
                .and_then(|p| read(&r.harness, p))
                .map_or_default(|s| stats(&s, ctx.now - RECENT));
            let (role, role_from) = role(
                roles.get(&r.session_id).copied(),
                r.named.then_some(r.label.as_str()),
                &st,
            );
            let ceiling = ceilings.of(&role);
            let state = serde_json::to_value(r.state)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_default();
            Row {
                machine: r.machine,
                harness: r.harness,
                session_id: r.session_id,
                label: r.label,
                state,
                over: is_routine_role(&role) && st.context.is_some_and(|c| c > ceiling),
                role,
                role_from,
                context: st.context,
                ceiling,
                turns_last_hour: st.turns,
                routine_last_hour: st.routine,
                in_tool: st.in_tool,
            }
        })
        .collect();
    rows.sort_by(|a, b| {
        b.context
            .cmp(&a.context)
            .then_with(|| a.session_id.cmp(&b.session_id))
    });
    rows
}

/// Tokens as `312k` or `1.2M`.
pub fn k(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1e6)
    } else {
        format!("{}k", (n + 500) / 1000)
    }
}

/// The table `sessions context` prints.
pub fn table(rows: &[Row]) -> String {
    if rows.is_empty() {
        return "No live sessions on this computer.\n".to_owned();
    }
    let mut o = format!(
        "{:<8} {:<8} {:<6} {:<8} {:<20} {:<6} {}\n",
        "CONTEXT", "CEILING", "TURNS", "ROUTINE", "ROLE", "STATE", "SESSION"
    );
    for r in rows {
        let ctx = r.context.map_or_else(|| "-".to_owned(), k);
        let mark = if r.over { "!" } else { "" };
        let routine = if r.turns_last_hour > 0 {
            format!(
                "{}%",
                (f64::from(r.routine_last_hour) * 100.0 / f64::from(r.turns_last_hour)).round()
            )
        } else {
            "-".to_owned()
        };
        let ceiling = if is_routine_role(&r.role) {
            k(r.ceiling)
        } else {
            "-".to_owned()
        };
        o.push_str(&format!(
            "{:<8} {:<8} {:<6} {:<8} {:<20} {:<6} {} {}\n",
            format!("{ctx}{mark}"),
            ceiling,
            r.turns_last_hour,
            routine,
            format!("{} ({})", r.role, r.role_from),
            r.state,
            r.label,
            r.session_id.chars().take(8).collect::<String>(),
        ));
    }
    let over = rows.iter().filter(|r| r.over).count();
    let total: u64 = rows.iter().filter_map(|r| r.context).sum();
    o.push_str(&format!(
        "\n{} live, {} past their ceiling (!), {} tokens of context in all. TURNS and ROUTINE cover the last hour.\n",
        rows.len(),
        over,
        k(total)
    ));
    o
}

/// By role: tokens on calls over the audit's context budget.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RoleLoad {
    /// The role.
    pub role: String,
    /// Sessions with this role.
    pub sessions: u64,
    /// Their calls over the budget.
    pub calls_over: u64,
    /// Context tokens of those calls.
    pub tokens_over: u64,
    /// Of those calls, routine ones.
    pub routine_over: u64,
}

/// Tokens on calls over `budget`, by role. A session's role is the one the
/// ledger records, else one inferred from all its calls in the window.
pub fn by_role(
    sessions: &[Session],
    recorded: &BTreeMap<String, Role>,
    budget: u64,
) -> Vec<RoleLoad> {
    let mut by: BTreeMap<String, RoleLoad> = BTreeMap::new();
    for s in sessions {
        let st = stats(s, i64::MIN);
        let (role, _) = role(recorded.get(&s.id).copied(), None, &st);
        let e = by.entry(role.clone()).or_insert_with(|| RoleLoad {
            role,
            sessions: 0,
            calls_over: 0,
            tokens_over: 0,
            routine_over: 0,
        });
        let mut any = false;
        for (i, c) in s.calls.iter().enumerate() {
            if c.context() > budget {
                any = true;
                e.calls_over += 1;
                e.tokens_over += c.context();
                if routine_call(s, i) {
                    e.routine_over += 1;
                }
            }
        }
        if any || !s.calls.is_empty() {
            e.sessions += 1;
        }
    }
    let mut out: Vec<RoleLoad> = by.into_values().filter(|r| r.sessions > 0).collect();
    out.sort_by(|a, b| {
        b.tokens_over
            .cmp(&a.tokens_over)
            .then_with(|| a.role.cmp(&b.role))
    });
    out
}

/// Recorded roles read straight from a state folder's ledger (audit has no
/// [`Ctx`]).
pub fn recorded_roles_in(state: &Path) -> BTreeMap<String, Role> {
    let mut out = BTreeMap::new();
    if let Ok(rd) = fs::read_dir(state.join("foremain/continuity/ledger")) {
        for e in rd.flatten() {
            if let Ok(t) = fs::read_to_string(e.path())
                && let Ok(e) = serde_json::from_str::<foremain_core::continuity::Entry>(&t)
            {
                out.insert(e.session_id, e.role);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit::model::{ModelCall, ToolCall};

    fn call(ts: i64, ctx: u64, output: u64) -> ModelCall {
        ModelCall {
            ts,
            model: "m".into(),
            has_tokens: true,
            input: 10,
            cache_write: 0,
            cache_read: ctx - 10,
            output,
            activity: None,
        }
    }

    fn tool(call: usize, kind: ToolKind, activity: &'static str, end: Option<i64>) -> ToolCall {
        ToolCall {
            start: 0,
            end,
            kind,
            activity,
            failed: false,
            refused: false,
            call: Some(call),
        }
    }

    #[test]
    fn routine_is_short_and_writes_nothing() {
        let mut s = Session::new("claude-code", "a");
        s.calls = vec![
            call(10, 100, 50),
            call(20, 200, 5_000),
            call(30, 300, 40),
            call(40, 400, 40),
        ];
        s.tools = vec![
            tool(
                2,
                ToolKind::Edit {
                    lines: 3,
                    tests: 0,
                    weakened: 0,
                },
                "edit",
                Some(31),
            ),
            tool(
                3,
                ToolKind::Shell {
                    cmd: "sleep 60".into(),
                },
                "wait",
                Some(41),
            ),
        ];
        assert!(routine_call(&s, 0));
        assert!(!routine_call(&s, 1), "long output");
        assert!(!routine_call(&s, 2), "an edit");
        assert!(routine_call(&s, 3), "a wait");
        let st = stats(&s, 20);
        assert_eq!(st.context, Some(400));
        assert_eq!((st.turns, st.routine), (3, 1));
        assert!(!st.in_tool);
        s.tools[1].end = None;
        assert!(stats(&s, 0).in_tool);
    }

    #[test]
    fn role_from_ledger_then_name_then_turns() {
        let busy = Stats {
            turns: 10,
            routine: 8,
            ..Stats::default()
        };
        let quiet = Stats {
            turns: 3,
            routine: 3,
            ..Stats::default()
        };
        let edited = Stats { edits: 1, ..busy };
        let r = |rec, name, st: &Stats| {
            let (a, b) = role(rec, name, st);
            format!("{a}/{b}")
        };
        assert_eq!(r(Some(Role::Lead), Some("x"), &busy), "lead/ledger");
        assert_eq!(
            r(Some(Role::Worker), Some("ci-watch"), &busy),
            "watcher/name"
        );
        assert_eq!(r(None, Some("night-coord"), &quiet), "coordinator/name");
        assert_eq!(
            r(Some(Role::Worker), Some("lane-7"), &busy),
            "worker/ledger"
        );
        assert_eq!(r(None, None, &busy), "routine/inferred");
        assert_eq!(r(None, None, &edited), "worker/inferred");
        assert_eq!(r(None, None, &quiet), "worker/inferred");
    }

    #[test]
    fn ceilings_per_role() {
        let c = Ceilings::parse("context:\n  ceiling: 120000\n  roles:\n    Lead: 250000\n");
        assert_eq!(c.of("lead"), 250_000);
        assert_eq!(c.of("watcher"), 120_000);
        assert_eq!(Ceilings::parse("").of("lead"), DEFAULT_CEILING);
    }

    #[test]
    fn audit_load_by_role() {
        let mut lead = Session::new("claude-code", "L");
        lead.calls = vec![
            call(1, 250_000, 30),
            call(2, 260_000, 30),
            call(3, 100_000, 30),
        ];
        let mut w = Session::new("claude-code", "W");
        w.calls = vec![call(1, 300_000, 9_000)];
        let rec = BTreeMap::from([("L".to_owned(), Role::Lead)]);
        let out = by_role(&[lead, w], &rec, 200_000);
        assert_eq!(out[0].role, "lead");
        assert_eq!(
            (out[0].calls_over, out[0].tokens_over, out[0].routine_over),
            (2, 510_000, 2)
        );
        assert_eq!(out[1].role, "worker");
        assert_eq!((out[1].calls_over, out[1].routine_over), (1, 0));
    }

    #[test]
    fn table_marks_over_and_shows_no_ceiling_for_workers() {
        let row = |role: &str, ctx: u64, over: bool| Row {
            machine: "m".into(),
            harness: "claude-code".into(),
            session_id: "abcdef0123".into(),
            label: "lane".into(),
            state: "idle".into(),
            role: role.into(),
            role_from: "name",
            context: Some(ctx),
            ceiling: 150_000,
            over,
            turns_last_hour: 4,
            routine_last_hour: 3,
            in_tool: false,
        };
        let t = table(&[row("lead", 312_000, true), row("worker", 500_000, false)]);
        assert!(t.contains("312k!"), "{t}");
        assert!(t.contains("75%"), "{t}");
        assert!(t.contains("1 past their ceiling"), "{t}");
        assert!(t.lines().nth(2).unwrap().starts_with("500k     -"), "{t}");
    }
}
