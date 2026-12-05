//! Handlers that call tools other phases built: bus delivery (phase 5) and
//! the session temp-space checks (phase 4). Each adds to the outcome and
//! logs its own failures; none can block a hook.

use foremain_bus::deliver::{self, Harness, Policy};
use foremain_bus::env::Env as BusEnv;
use foremain_core::event::Outcome;
use foremain_core::handlers::names;

use super::Run;
use crate::tools::scratch;

fn bus_env(run: &Run) -> BusEnv {
    BusEnv::from_pairs(run.env.vars.iter().map(|(k, v)| (k.as_str(), v.as_str())))
}

/// `bus.deliver` (session start: catch-up; prompt: new events), through
/// `foremain_bus::deliver`, which formats for the harness and frames the
/// events as reports from other sessions.
///
/// Claude Code and Codex input goes to delivery as received. For the other
/// harnesses delivery gets the event in Claude Code's terms, built from what
/// the adapter parsed (session id after `--session`, directory after
/// `--repo`), so a hook running outside the project still reads its bus.
pub fn bus_deliver(run: &Run, out: &mut Outcome) {
    let env = bus_env(run);
    let policy = Policy::from_env(&env, run.env.now.saturating_mul(1000));
    let synthesized;
    let input = if matches!(run.harness, "claude-code" | "codex") {
        run.input
    } else {
        synthesized = serde_json::json!({
            "session_id": run.session_id().unwrap_or_default(),
            "hook_event_name": if run.event.kind == foremain_core::event::EventKind::SessionStart {
                "SessionStart"
            } else {
                "UserPromptSubmit"
            },
            "cwd": run.cwd.display().to_string(),
        })
        .to_string();
        synthesized.as_str()
    };
    let d = deliver::deliver(&env, Harness::ClaudeCode, run.bus, input, &run.cwd, policy);
    for e in &d.errors {
        run.log(names::BUS_DELIVER, e);
    }
    let text = d.output.trim();
    if !text.is_empty() {
        out.context.push(text.to_owned());
    }
}

/// Session temp space is on unless the person turned it off.
fn scratch_on(run: &Run) -> bool {
    !run.env
        .first(&["FOREMAIN_SCRATCH", "AGENT_SCRATCH_SWEEP"])
        .is_some_and(|v| v.eq_ignore_ascii_case("off"))
}

/// The project directory name Claude Code uses: the transcript's parent.
fn project(run: &Run) -> Option<String> {
    let t = run.event.transcript.as_deref()?;
    std::path::Path::new(t)
        .parent()?
        .file_name()?
        .to_str()
        .map(str::to_owned)
}

/// `scratch.stale` at session start: report finished sessions' temp dirs;
/// removes nothing (design 13.1).
pub fn scratch_stale(run: &Run, out: &mut Outcome) {
    if !scratch_on(run) {
        return;
    }
    let me = run.session_id();
    if let Some(msg) = scratch::stale_report(&scratch::default_root(), me.as_deref()) {
        out.notices.push(msg);
    }
}

/// `scratch.watch` on each prompt: low disk or a large own temp dir.
pub fn scratch_watch(run: &Run, out: &mut Outcome) {
    if !scratch_on(run) {
        return;
    }
    let (Some(session), Some(project)) = (run.session_id(), project(run)) else {
        return;
    };
    let lim = scratch::WatchLimits {
        disk_min_gb: num(
            run,
            &["FOREMAIN_SCRATCH_DISK_MIN_GB", "AGENT_SCRATCH_DISK_MIN_GB"],
            5.0,
        ),
        self_max_gb: num(
            run,
            &["FOREMAIN_SCRATCH_SELF_MAX_GB", "AGENT_SCRATCH_SELF_MAX_GB"],
            2.0,
        ),
        ..scratch::WatchLimits::default()
    };
    if let Some(msg) = scratch::watch_for(&scratch::default_root(), &session, &project, lim) {
        out.context.push(msg);
    }
}

fn num(run: &Run, keys: &[&str], def: f64) -> f64 {
    run.env
        .first(keys)
        .and_then(|v| v.parse().ok())
        .unwrap_or(def)
}

/// `scratch.remove-own` at session end: only when the person turned it on
/// (`FOREMAIN_SCRATCH_REMOVE_ON_END=1`), because a later resume expects the
/// session's temp dir to still be there.
pub fn scratch_remove_own(run: &Run) {
    let on = run
        .env
        .first(&[
            "FOREMAIN_SCRATCH_REMOVE_ON_END",
            "AGENT_SCRATCH_REMOVE_ON_END",
        ])
        .is_some_and(|v| matches!(v, "1" | "on" | "true"));
    if !on || !scratch_on(run) {
        return;
    }
    let (Some(session), Some(project)) = (run.session_id(), project(run)) else {
        return;
    };
    if let Err(e) = scratch::remove_own(&scratch::default_root(), &session, &project) {
        run.log(names::SCRATCH_REMOVE_OWN, &e);
    }
}
