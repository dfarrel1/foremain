//! Work maps and the summary digest: lens writes them today
//! (`~/.claude/lens/{maps/,overview.json}`); foremAIn reads its own
//! directory first (`${XDG_STATE_HOME}/foremain/maps/`), then lens's, one
//! file at a time.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use foremain_core::session_view::{self, Overview, Progress};
use serde_json::Value;

use super::ctx::Ctx;

fn dirs(ctx: &Ctx) -> [PathBuf; 2] {
    [ctx.state.join("maps"), ctx.claude().join("lens/maps")]
}

fn overview_paths(ctx: &Ctx) -> [PathBuf; 2] {
    [
        ctx.state.join("maps/overview.json"),
        ctx.claude().join("lens/overview.json"),
    ]
}

fn read(p: &PathBuf) -> Option<Value> {
    serde_json::from_str(&fs::read_to_string(p).ok()?).ok()
}

/// Work maps by session id, newest per session; the overview's maps count
/// unless they were only a basic report.
pub fn maps(ctx: &Ctx) -> BTreeMap<String, Value> {
    let mut out: BTreeMap<String, Value> = BTreeMap::new();
    let upd = |v: &Value| v.get("updatedAt").and_then(Value::as_i64).unwrap_or(0);
    let mut put = |v: Value| {
        if let Some(id) = v
            .get("sessionId")
            .and_then(Value::as_str)
            .map(str::to_owned)
            && out.get(&id).is_none_or(|old| upd(&v) >= upd(old))
        {
            out.insert(id, v);
        }
    };
    for p in overview_paths(ctx) {
        if let Some(ov) = read(&p) {
            for m in ov
                .get("sessions")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let basic = m
                    .get("etaBasis")
                    .and_then(Value::as_str)
                    .is_some_and(|b| b.contains("basic report"));
                if m.get("mainline").is_some() && !basic {
                    put(m.clone());
                }
            }
        }
    }
    for d in dirs(ctx) {
        let Ok(rd) = fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().is_some_and(|x| x == "json")
                && p.file_name().is_some_and(|n| n != "overview.json")
                && let Some(v) = read(&p)
            {
                put(v);
            }
        }
    }
    out
}

/// Progress keyed `machine/session_id` (a map without a machine counts as
/// this computer's).
pub fn progress(ctx: &Ctx) -> BTreeMap<String, Progress> {
    maps(ctx)
        .into_iter()
        .filter_map(|(id, m)| {
            let mach = m
                .get("machine")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map_or_else(|| ctx.machine.clone(), str::to_owned);
            session_view::progress_of(&m).map(|p| (format!("{mach}/{id}"), p))
        })
        .collect()
}

/// The newest summary digest.
pub fn overview(ctx: &Ctx) -> Overview {
    overview_paths(ctx)
        .iter()
        .filter_map(|p| serde_json::from_str::<Overview>(&fs::read_to_string(p).ok()?).ok())
        .max_by_key(|o| o.at)
        .unwrap_or_default()
}
