//! Delivery of bus events into an agent's context by hook, for every harness
//! that has one.
//!
//! The harness runs the hook at session start and before each prompt with
//! its hook JSON on standard input; what the hook prints is added to the
//! session's context. The text is the same for every harness; only the
//! wrapping differs (plain text, or the JSON object the harness reads).
//!
//! Delivery speaks only in repositories that declared a bus, never fails
//! and never writes to standard error: a failing hook must not block a
//! prompt. The caller logs the errors returned here.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use foremain_core::bus::INTERNAL;
use foremain_core::bus::time::format_ts;
use serde::Deserialize;
use serde_json::json;

use crate::env::Env;
use crate::file::{Bus, Layout, Record};
use crate::identity::{self, SESSION_VARS};
use crate::location;
use crate::ops::{FRAMING, external_block, render_event};

/// A harness whose hook output format delivery knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Harness {
    /// Claude Code: plain text on standard output.
    ClaudeCode,
    /// Codex CLI: Claude Code's hook format, plain text.
    Codex,
    /// Gemini CLI: `{"hookSpecificOutput": {"hookEventName", "additionalContext"}}`.
    Gemini,
    /// Hermes `pre_llm_call`: `{"context": ...}`.
    Hermes,
    /// pi, through its extension: plain text added as a message.
    Pi,
}

impl Harness {
    /// Every harness name delivery accepts.
    pub const NAMES: [&'static str; 5] = ["claude-code", "codex", "gemini", "hermes", "pi"];

    /// Parse a harness name.
    pub fn parse(s: &str) -> Option<Harness> {
        Some(match s {
            "claude-code" => Harness::ClaudeCode,
            "codex" => Harness::Codex,
            "gemini" => Harness::Gemini,
            "hermes" => Harness::Hermes,
            "pi" => Harness::Pi,
            _ => return None,
        })
    }
}

/// The part of the hook JSON delivery reads. Claude Code, Codex, Gemini CLI,
/// Hermes and the pi extension all send `session_id`, `hook_event_name` and
/// `cwd`; Hermes puts `is_first_turn` in `extra`.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct HookInput {
    /// The harness's session ID.
    pub session_id: String,
    /// The hook event.
    pub hook_event_name: String,
    /// The session's directory.
    pub cwd: String,
    /// Hermes extras.
    pub extra: HookExtra,
}

/// Hermes `extra` fields.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct HookExtra {
    /// First turn of the session.
    pub is_first_turn: bool,
}

/// The version 1 hook's limits, each with an environment knob.
#[derive(Debug, Clone, Copy)]
pub struct Policy {
    /// Info events shown per delivery; 0 shows none.
    pub info_cap: i64,
    /// Session-start catch-up window, in hours.
    pub catchup_hours: i64,
    /// Warn events shown at catch-up; 0 is unlimited.
    pub catchup_warn: i64,
    /// Body length cut at catch-up, in characters; 0 never cuts.
    pub catchup_trunc: i64,
    /// Now, in milliseconds.
    pub now_ms: i64,
}

impl Policy {
    /// Defaults, overridden by `FOREMAIN_BUS_*` or `AGENT_BUS_*`.
    pub fn from_env(env: &Env, now_ms: i64) -> Policy {
        Policy {
            info_cap: env.int(&["FOREMAIN_BUS_INFO_CAP", "AGENT_BUS_INFO_CAP"], 5),
            catchup_hours: env.int(
                &["FOREMAIN_BUS_CATCHUP_HOURS", "AGENT_BUS_CATCHUP_HOURS"],
                24,
            ),
            catchup_warn: env.int(&["FOREMAIN_BUS_WARN_CAP", "AGENT_BUS_WARN_CAP"], 8),
            catchup_trunc: env.int(
                &["FOREMAIN_BUS_CATCHUP_TRUNC", "AGENT_BUS_CATCHUP_TRUNC"],
                300,
            ),
            now_ms,
        }
    }
}

/// What a delivery printed and what went wrong (to be logged, never shown).
#[derive(Debug, Default)]
pub struct Delivery {
    /// Text for the harness's standard output.
    pub output: String,
    /// Errors to log.
    pub errors: Vec<String>,
}

/// Run one delivery: parse the hook JSON, render, and wrap for the harness.
/// `fallback_dir` is used when the hook JSON has no `cwd`.
pub fn deliver(
    env: &Env,
    harness: Harness,
    explicit_bus: Option<&str>,
    input: &str,
    fallback_dir: &Path,
    policy: Policy,
) -> Delivery {
    let mut d = Delivery::default();
    let hin: HookInput = if input.trim().is_empty() {
        HookInput::default()
    } else {
        match serde_json::from_str(input) {
            Ok(h) => h,
            Err(e) => {
                d.errors
                    .push(format!("deliver: hook input is not JSON: {e}"));
                return d;
            }
        }
    };
    let dir = if hin.cwd.is_empty() {
        fallback_dir.to_path_buf()
    } else {
        PathBuf::from(&hin.cwd)
    };
    let session_start = hin.hook_event_name == "SessionStart"
        || (harness == Harness::Hermes
            && (hin.hook_event_name == "on_session_start" || hin.extra.is_first_turn));
    let text = deliver_text(
        env,
        explicit_bus,
        &dir,
        &hin,
        session_start,
        policy,
        &mut d.errors,
    );
    if text.is_empty() {
        return d;
    }
    d.output = match harness {
        Harness::ClaudeCode | Harness::Codex | Harness::Pi => text,
        // The "context" string is added to the turn's user message.
        Harness::Hermes => format!("{}\n", json!({ "context": text })),
        // The CLI rejects any other text on standard output.
        Harness::Gemini => format!(
            "{}\n",
            json!({"hookSpecificOutput": {"hookEventName": hin.hook_event_name, "additionalContext": text}})
        ),
    };
    d
}

fn deliver_text(
    env: &Env,
    explicit: Option<&str>,
    dir: &Path,
    hin: &HookInput,
    session_start: bool,
    pol: Policy,
    errs: &mut Vec<String>,
) -> String {
    let (name, source) = match location::resolve_bus(env, dir, explicit) {
        Ok(r) => r,
        Err(e) => {
            // Speak only where the repository opted in, so the session learns
            // why posting will be refused.
            if session_start && location::has_bus_file(dir) {
                errs.push(e.to_string());
                return format!("agent-bus: {e}\n");
            }
            return String::new();
        }
    };
    if !source.declared() {
        return String::new();
    }
    let cfg = match location::load_config(env) {
        Ok(c) => c,
        Err(e) => {
            errs.push(e.to_string());
            return String::new();
        }
    };
    let layout = match Layout::new(env, &name, cfg.legacy) {
        Ok(l) => l,
        Err(e) => {
            errs.push(e.to_string());
            return String::new();
        }
    };
    let bus = Bus::new(layout);
    let mut id = identity::reader(env, dir, &cfg);
    // An explicit session variable is what `foremain bus post` and the MCP
    // server write in that session, so it wins over the hook JSON's own id.
    if !hin.session_id.is_empty() && env.first(&SESSION_VARS).is_none() {
        id.session_id.clone_from(&hin.session_id);
    }

    let mut out = String::new();
    if session_start {
        out.push_str(&format!(
            "agent-bus: this session is on bus {name:?}. Post with: foremain bus post info|warn|urgent \"<msg>\" [--to track:<name>|session:<id>]\n"
        ));
        out.push_str(
            "agent-bus: acknowledge a message with: foremain bus ack <id>. Read everything with: foremain bus tail --format text\n",
        );
    }
    let mut nss = match bus.namespaces() {
        Ok(n) => n,
        Err(e) => {
            errs.push(e.to_string());
            return out;
        }
    };
    // The version 1 hook already delivers the internal file of the bus it
    // reads; delivering it here too would show every event twice.
    if cfg.legacy && location::legacy_hook_bus(dir).as_deref() == Some(name.as_str()) {
        nss.remove(0);
    }
    // A clone that wires the version 1 hook in its own settings gets its own
    // version 1 file delivered by that hook; skip those lines here.
    let mut own = HashSet::new();
    if nss.first().map(String::as_str) == Some(INTERNAL) && location::wires_v1_hook(dir) {
        match location::clone_legacy_file(env, dir).and_then(|p| location::legacy_lines(&p)) {
            Ok(s) => own = s,
            Err(e) => errs.push(e.to_string()),
        }
    }
    let mut blocks = vec![];
    for ns in &nss {
        let skip = if ns == INTERNAL {
            &own
        } else {
            &HashSet::new()
        };
        match deliver_ns(&bus, ns, &id, session_start, pol, skip) {
            Ok(t) if !t.is_empty() => blocks.push(t),
            Ok(_) => {}
            Err(e) => errs.push(format!("{name} {ns}: {e}")),
        }
    }
    if !blocks.is_empty() {
        out.push_str(&format!(
            "<agent-bus-events bus={name:?}>\n{FRAMING}\nMessages from other agent sessions on the agent bus, delivered by hook (not inherited by subagents; pass excerpts in spawn prompts). Check for overlap with your current work; reply with foremain bus ack <id> or foremain bus post info|warn --to session:<id> \"<msg>\".\n\n{}</agent-bus-events>\n",
            blocks.join("\n")
        ));
    }
    out
}

/// Apply the delivery policy to one namespace file and render its events,
/// advancing the session's cursor.
fn deliver_ns(
    bus: &Bus,
    ns: &str,
    id: &identity::Identity,
    session_start: bool,
    pol: Policy,
    skip: &HashSet<String>,
) -> anyhow::Result<String> {
    let (since, cutoff, warn_cap, trunc) = if bus.has_cursor(ns, &id.session_id) {
        (bus.load_cursor(ns, &id.session_id)?, None, 0, 0)
    } else if session_start {
        let cutoff = format_ts(pol.now_ms.div_euclid(1000) - pol.catchup_hours * 3600);
        (0, Some(cutoff), pol.catchup_warn, pol.catchup_trunc)
    } else {
        // First run without a session start: start at the end, show nothing.
        let end = bus.size(ns)?;
        bus.store_cursor(ns, &id.session_id, end)?;
        return Ok(String::new());
    };
    let (recs, end) = bus.read(ns, since)?;
    // Advance first, to the end read, so events landing now show next time.
    bus.store_cursor(ns, &id.session_id, end)?;

    let me = id.me();
    let (mut always, mut warn, mut info): (Vec<&Record>, Vec<&Record>, Vec<&Record>) =
        (vec![], vec![], vec![]);
    for r in &recs {
        let e = &r.event;
        if (!e.session_id.is_empty() && e.session_id == id.session_id)
            || skip.contains(r.line.trim_end_matches('\r'))
            || cutoff.as_ref().is_some_and(|c| e.ts.as_str() < c.as_str())
        {
            continue;
        }
        if e.addressed_to(&me) || (e.level != "info" && e.level != "warn") {
            always.push(r);
        } else if e.level == "warn" {
            warn.push(r);
        } else {
            info.push(r);
        }
    }
    let keep_last = |v: &[&Record], cap: i64| -> usize {
        match usize::try_from(cap) {
            Ok(c) if c > 0 && v.len() > c => v.len() - c,
            _ => 0,
        }
    };
    let w_from = keep_last(&warn, warn_cap);
    let i_from = if pol.info_cap <= 0 {
        info.len()
    } else {
        keep_last(&info, pol.info_cap)
    };
    let omitted = w_from + i_from;
    let mut show: Vec<&Record> = always;
    show.extend(&warn[w_from..]);
    show.extend(&info[i_from..]);
    show.sort_by(|a, b| a.event.ts.cmp(&b.event.ts));
    if show.is_empty() && omitted == 0 {
        return Ok(String::new());
    }
    let mut sb = String::new();
    for r in show {
        let directed = r.event.addressed_to(&me);
        let mut body = r.event.msg.clone();
        if r.event.level != "urgent"
            && !directed
            && let Ok(t) = usize::try_from(trunc)
            && t > 0
            && body.chars().count() > t
        {
            let cut: String = body.chars().take(t).collect();
            body = format!(
                "{} \u{2026} [truncated \u{2014} full text: foremain bus tail --format text]",
                cut.trim_end_matches([' ', '\t', '\r', '\n'])
            );
        }
        sb.push_str(&render_event(r, &me, &body));
    }
    if omitted > 0 {
        sb.push_str(&format!(
            "({omitted} older event(s) omitted \u{2014} read with: foremain bus tail --ns {ns} --format text)\n"
        ));
    }
    Ok(if ns == INTERNAL {
        sb
    } else {
        external_block(ns, &sb)
    })
}
