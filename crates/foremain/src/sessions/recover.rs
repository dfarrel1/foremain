//! `foremain sessions scan|open|name|publish` (design 8.1), ported from
//! today's `session-recover`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use foremain_adapters::transcripts::{self, Transcript};
use foremain_core::recover::{self, Dead, Permission, Spec};
use foremain_core::session::SessionState;
use foremain_core::session_view::{self, clip, one_line};

use super::collect;
use super::ctx::Ctx;
use super::terminal::{Tab, Terminal};
use crate::hook::state;

/// Transcripts smaller than this are skipped by `scan` (a session with no
/// real work in it).
pub const MIN_TRANSCRIPT_BYTES: u64 = 20_000;

fn read_all(p: &Path) -> String {
    fs::read(p).map_or_default(|b| String::from_utf8_lossy(&b).into_owned())
}

/// The last known directory of every Claude Code session id, from its
/// registry (live or not).
fn registry_cwds(ctx: &Ctx) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    if let Ok(rd) = fs::read_dir(ctx.claude().join("sessions")) {
        for e in rd.flatten() {
            if let Ok(t) = fs::read_to_string(e.path())
                && let Ok(v) = serde_json::from_str::<serde_json::Value>(&t)
                && let (Some(id), Some(cwd)) = (
                    v.get("sessionId").and_then(|x| x.as_str()),
                    v.get("cwd").and_then(|x| x.as_str()),
                )
            {
                out.insert(id.to_owned(), cwd.to_owned());
            }
        }
    }
    out
}

/// The directory a Claude Code session resumes from: the candidate whose
/// encoded name is the transcript's project folder (`claude --resume` looks
/// sessions up by that folder), else the registry's, else the first
/// recorded, else the home directory.
pub fn claude_resume_dir(
    ctx: &Ctx,
    transcript: &Path,
    reg: Option<&String>,
    first: Option<&String>,
) -> String {
    let folder = transcript
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .unwrap_or("");
    let enc = |c: &str| {
        c.chars()
            .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '-' })
            .collect::<String>()
    };
    for c in [reg, first].into_iter().flatten() {
        if enc(c) == folder && Path::new(c).is_dir() {
            return c.clone();
        }
    }
    reg.or(first)
        .cloned()
        .unwrap_or_else(|| ctx.home.display().to_string())
}

/// Sessions that are running now: Claude Code's live registry, ids on
/// running command lines, and other harnesses' registry entries with an
/// event in the last 10 minutes.
fn live_ids(ctx: &Ctx) -> BTreeSet<String> {
    let mut live: BTreeSet<String> = collect::claude_live(ctx).into_keys().collect();
    live.extend(ctx.resumed_ids());
    for rec in collect::registry_live(ctx) {
        let last = foremain_core::session::parse_rfc3339(&rec.last_activity).unwrap_or(0);
        if rec.state != SessionState::Closed && ctx.now - last <= collect::REGISTRY_WORKING_SECS {
            live.insert(rec.session_id);
        }
    }
    live
}

fn me(ctx: &Ctx) -> Option<String> {
    ctx.env
        .first(&["FOREMAIN_SESSION_ID", "CLAUDE_CODE_SESSION_ID"])
        .map(str::to_owned)
}

fn dead_of(harness: &str, id: &str, p: &Path, t: &Transcript, cwd: String, mtime: i64) -> Dead {
    Dead {
        harness: harness.into(),
        id: id.into(),
        title: t.title.clone(),
        cwd,
        path: p.display().to_string(),
        mtime,
        prompts: t.prompts,
        last_prompt: clip(&t.last_prompt, 240).to_owned(),
        last_said: t.last_said.clone(),
        permission: t.permission.clone(),
        looks_finished: recover::looks_finished(&t.last_said),
    }
}

/// Sessions whose transcript changed in the last `hours` and that are not
/// running, newest first.
pub fn scan(ctx: &Ctx, hours: f64) -> (Vec<Dead>, usize) {
    let live = live_ids(ctx);
    let reg = registry_cwds(ctx);
    let me = me(ctx);
    #[allow(clippy::cast_possible_truncation)]
    let cutoff = ctx.now - (hours * 3600.0) as i64;
    let mut rows = Vec::new();
    let consider = |id: &str, p: &Path| -> Option<i64> {
        let m = foremain_sys::fsx::mtime(p)?;
        let size = fs::metadata(p).ok()?.len();
        (m >= cutoff
            && !live.contains(id)
            && me.as_deref() != Some(id)
            && size >= MIN_TRANSCRIPT_BYTES)
            .then_some(m)
    };
    for (id, p) in collect::claude_transcripts(ctx) {
        let Some(m) = consider(&id, &p) else { continue };
        let t = transcripts::claude(&read_all(&p), false);
        let cwd = claude_resume_dir(ctx, &p, reg.get(&id), t.first_cwd.as_ref());
        rows.push(dead_of("claude-code", &id, &p, &t, cwd, m));
    }
    for (id, p) in collect::codex_transcripts(ctx) {
        let Some(m) = consider(&id, &p) else { continue };
        let t = transcripts::codex(&read_all(&p));
        let cwd = t
            .first_cwd
            .clone()
            .unwrap_or_else(|| ctx.home.display().to_string());
        rows.push(dead_of("codex", &id, &p, &t, cwd, m));
    }
    rows.sort_by(|a, b| b.mtime.cmp(&a.mtime).then_with(|| a.id.cmp(&b.id)));
    (rows, live.len())
}

/// Print `scan` as today's tool does.
pub fn print_scan(
    rows: &[Dead],
    live: usize,
    hours: f64,
    out: &mut dyn Write,
) -> std::io::Result<()> {
    writeln!(
        out,
        "{} dead session(s) active in the last {hours}h (live sessions skipped: {live})\n",
        rows.len()
    )?;
    for r in rows {
        writeln!(
            out,
            "== {}  {}  [{}]",
            r.id,
            r.title.as_deref().unwrap_or("(no title)"),
            r.harness
        )?;
        writeln!(
            out,
            "   project {}  | last {}  | prompts {}  | {}  | looks finished: {}",
            r.cwd,
            clip(&foremain_core::session::rfc3339(r.mtime), 16),
            r.prompts,
            r.permission.describe(),
            if r.looks_finished { "yes" } else { "no" }
        )?;
        writeln!(out, "   last prompt: {}", clip(&r.last_prompt, 200))?;
        writeln!(
            out,
            "   last said:   {}\n",
            clip(&one_line(&r.last_said), 600)
        )?;
    }
    writeln!(
        out,
        "reopen with: foremain sessions open <<< '<session-id>|<tab name>|-'"
    )?;
    Ok(())
}

/// One planned reopen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Planned {
    /// Harness.
    pub harness: String,
    /// Session id.
    pub session_id: String,
    /// Tab name.
    pub name: String,
    /// Directory.
    pub cwd: String,
    /// The resume command.
    pub argv: Vec<String>,
    /// Kicked with the restart prompt.
    pub kick: bool,
    /// Recorded permission.
    pub permission: Permission,
    /// Launcher script path.
    pub script: PathBuf,
    /// Launcher text.
    pub text: String,
}

/// Options of `sessions open`.
#[derive(Debug, Clone, Default)]
pub struct OpenOpts {
    /// Pass the harness's permission-skipping flag instead of the recorded mode.
    pub skip_permissions: bool,
    /// Send the restart prompt to specs marked `kick`.
    pub kick: bool,
    /// The restart prompt file; foremAIn writes its default when absent.
    pub prompt_file: Option<PathBuf>,
}

/// Plan each spec: skip running sessions and unknown ids with a line saying
/// why; resolve the harness, directory and recorded permission mode.
pub fn plan(ctx: &Ctx, specs: &[Spec], o: &OpenOpts, notes: &mut Vec<String>) -> Vec<Planned> {
    let live = collect::claude_live(ctx);
    let resumed = ctx.resumed_ids();
    let reg = registry_cwds(ctx);
    let claude_tx = collect::claude_transcripts(ctx);
    let codex_tx = collect::codex_transcripts(ctx);
    let prompt_file = o
        .prompt_file
        .clone()
        .unwrap_or_else(|| ctx.launch_dir().join("kickoff.txt"));
    let mut out = Vec::new();
    for s in specs {
        let sid = &s.session_id;
        if let Some(e) = live.get(sid) {
            notes.push(format!(
                "skip {sid}: already running (pid {}); close it first",
                e.pid.unwrap_or(0)
            ));
            continue;
        }
        if resumed.contains(sid) {
            notes.push(format!(
                "skip {sid}: already running (named on a running command line); close it first"
            ));
            continue;
        }
        let found = match s.harness.as_deref() {
            Some("claude-code") => claude_tx.get(sid).map(|p| ("claude-code", p)),
            Some("codex") => codex_tx.get(sid).map(|p| ("codex", p)),
            Some(other) => {
                notes.push(format!(
                    "skip {sid}: reopening a {other} session is {} (foremAIn resumes claude-code and codex sessions)",
                    foremain_core::NOT_BUILT
                ));
                continue;
            }
            None => claude_tx
                .get(sid)
                .map(|p| ("claude-code", p))
                .or_else(|| codex_tx.get(sid).map(|p| ("codex", p))),
        };
        let Some((harness, path)) = found else {
            notes.push(format!("skip {sid}: no transcript found (looked in ~/.claude/projects and ~/.codex/sessions)"));
            continue;
        };
        let text = read_all(path);
        let (t, cwd) = if harness == "codex" {
            let t = transcripts::codex(&text);
            let cwd = t
                .first_cwd
                .clone()
                .unwrap_or_else(|| ctx.home.display().to_string());
            (t, cwd)
        } else {
            let t = transcripts::claude(&text, false);
            let cwd = claude_resume_dir(ctx, path, reg.get(sid), t.first_cwd.as_ref());
            (t, cwd)
        };
        let argv = match recover::resume_argv(harness, sid, &t.permission, o.skip_permissions) {
            Ok(a) => a,
            Err(e) => {
                notes.push(format!("skip {sid}: {e}"));
                continue;
            }
        };
        if s.kick && !o.kick {
            notes.push(format!(
                "note {}: kick needs --kick; resuming idle",
                clip(sid, 8)
            ));
        }
        let kick = s.kick && o.kick;
        let pf = prompt_file.display().to_string();
        let script = ctx.launch_dir().join(format!("resume-{harness}-{sid}.sh"));
        out.push(Planned {
            harness: harness.into(),
            session_id: sid.clone(),
            name: s.name.clone(),
            text: recover::launcher_script(&cwd, &argv, kick.then_some(pf.as_str()), None),
            cwd,
            argv,
            kick,
            permission: t.permission,
            script,
        });
    }
    out
}

/// The plan line printed for one reopen.
pub fn plan_line(p: &Planned) -> String {
    let flags: Vec<&str> = p.argv.iter().skip(3).map(String::as_str).collect();
    format!(
        "open {}  {:<30} {:<11} {}  {}  {}",
        clip(&p.session_id, 8),
        p.name,
        p.harness,
        if p.kick { "kick" } else { "idle" },
        if flags.is_empty() {
            "default permissions".to_owned()
        } else {
            flags.join(" ")
        },
        p.cwd
    )
}

/// Write the launchers (0700), the restart prompt and the tab names, then
/// open the tabs.
pub fn execute(
    ctx: &Ctx,
    planned: &[Planned],
    o: &OpenOpts,
    term: &dyn Terminal,
) -> Result<(), String> {
    if planned.is_empty() {
        return Ok(());
    }
    if o.prompt_file.is_none() && planned.iter().any(|p| p.kick) {
        state::write_private(
            &ctx.launch_dir().join("kickoff.txt"),
            format!("{}\n", recover::KICK_PROMPT).as_bytes(),
        )
        .map_err(|e| format!("write the restart prompt: {e}"))?;
    }
    let mut tabs = Vec::new();
    for p in planned {
        state::write_private(&p.script, p.text.as_bytes())
            .map_err(|e| format!("write {}: {e}", p.script.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&p.script, fs::Permissions::from_mode(0o700))
                .map_err(|e| format!("chmod {}: {e}", p.script.display()))?;
        }
        ctx.remember_name(&p.session_id, &p.name)
            .map_err(|e| format!("record the tab name: {e}"))?;
        tabs.push(Tab {
            script: p.script.clone(),
            name: p.name.clone(),
        });
    }
    term.open(&tabs)
}

/// `sessions publish`: post this computer's sessions that changed since the
/// last publish to the bus (`session-summary.v1`, topic `session`).
pub fn publish_once(ctx: &Ctx, bus: &str, verbose: bool) -> Result<usize, String> {
    let rows = collect::snapshot(ctx);
    let path = ctx.keeper_dir().join("published.json");
    let mut sent: BTreeMap<String, i64> = fs::read_to_string(&path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    let dir = ctx.home.clone();
    let opened = foremain_bus::ops::open(&ctx.env, &dir, Some(bus)).map_err(|e| e.to_string())?;
    // The heartbeat goes out on every call, changed or not: it is how other
    // computers tell this one is still here (design 27.8).
    let beat = super::fleet::Heartbeat::new(&ctx.machine, ctx.now, rows.len());
    foremain_bus::ops::post(
        &opened.bus,
        &opened.identity,
        &foremain_bus::ops::PostOpts {
            level: "info".into(),
            topic: super::fleet::TOPIC.into(),
            msg: serde_json::to_string(&beat).map_err(|e| e.to_string())?,
            force: true,
            ..Default::default()
        },
    )
    .map_err(|e| e.to_string())?;
    let mut n = 0;
    for r in &rows {
        let key = format!("{}/{}", r.harness, r.session_id);
        // Changed, or not posted in this half hour: a quiet session is still
        // republished so other computers keep showing it.
        let stamp = (r.active.max(r.spoke) * 10 + i64::from(r.state as u8)) ^ (ctx.now / 1800);
        if sent.get(&key) == Some(&stamp) {
            continue;
        }
        let s = recover::summary_of(r, ctx.config.publish_text);
        let msg = serde_json::to_string(&s).map_err(|e| e.to_string())?;
        let o = foremain_bus::ops::PostOpts {
            level: "info".into(),
            topic: "session".into(),
            msg,
            force: true,
            ..Default::default()
        };
        foremain_bus::ops::post(&opened.bus, &opened.identity, &o).map_err(|e| e.to_string())?;
        sent.insert(key, stamp);
        n += 1;
        if verbose {
            println!("published {} {}", clip(&r.session_id, 8), r.label);
        }
    }
    let keep: BTreeSet<String> = rows
        .iter()
        .map(|r| format!("{}/{}", r.harness, r.session_id))
        .collect();
    sent.retain(|k, _| keep.contains(k));
    let text = serde_json::to_vec(&sent).map_err(|e| e.to_string())?;
    state::write_private(&path, &text).map_err(|e| e.to_string())?;
    Ok(n)
}

/// Add `published` rows (from [`published_rows`]) for the computers that
/// `rows` does not already cover: a computer read directly (this one, or
/// one over SSH) is fresher than its bus summaries. Returns the computers
/// added, each once.
pub fn add_published(
    rows: &mut Vec<session_view::Row>,
    published: Vec<session_view::Row>,
) -> Vec<String> {
    let covered: BTreeSet<String> = rows.iter().map(|r| r.machine.clone()).collect();
    let mut added = Vec::new();
    for r in published {
        if covered.contains(&r.machine) {
            continue;
        }
        if !added.contains(&r.machine) {
            added.push(r.machine.clone());
        }
        rows.push(r);
    }
    added
}

/// What the bus says about other computers: their heartbeats and the
/// newest summary of each of their sessions (design 27.8); this computer's
/// own are left out.
pub fn heard(ctx: &Ctx, bus: &str) -> super::fleet::Heard {
    let mut heard = super::fleet::Heard::default();
    let Ok(opened) = foremain_bus::ops::open(&ctx.env, &ctx.home, Some(bus)) else {
        return heard;
    };
    let size = opened.bus.size(foremain_core::bus::INTERNAL).unwrap_or(0);
    let Ok((recs, _)) = opened.bus.read(
        foremain_core::bus::INTERNAL,
        size.saturating_sub(512 * 1024),
    ) else {
        return heard;
    };
    for r in recs {
        let posted = collect::iso_secs(Some(&r.event.ts));
        if r.event.topic == super::fleet::TOPIC {
            if let Ok(b) = serde_json::from_str::<super::fleet::Heartbeat>(&r.event.msg)
                && b.machine != ctx.machine
            {
                heard.beat(&b.machine, posted);
            }
            continue;
        }
        if r.event.topic != "session" {
            continue;
        }
        let Ok(s) = serde_json::from_str::<recover::Summary>(&r.event.msg) else {
            continue;
        };
        if s.machine == ctx.machine {
            continue;
        }
        heard.session(posted, recover::row_of(&s));
    }
    heard
}

/// Other computers' sessions published on the bus: a live computer's from
/// the last 40 minutes, a severed computer's last ones however old (design
/// 27.8), the latest summary per session; this computer's own are left out.
pub fn published_rows(ctx: &Ctx, bus: &str) -> Vec<session_view::Row> {
    heard(ctx, bus).rows(ctx.now, PUBLISHED_WINDOW, ctx.severed_after())
}

/// How long a live computer's published session summary is shown.
pub const PUBLISHED_WINDOW: i64 = 40 * 60;

#[cfg(test)]
mod tests {
    use super::*;

    fn row(machine: &str, id: &str) -> session_view::Row {
        serde_json::from_value(serde_json::json!({
            "machine": machine, "harness": "codex", "session_id": id, "label": id,
            "state": "idle", "named": true, "cwd": "", "repo": null, "active": 0,
            "spoke": 0, "last_prompt": "", "last_said": "", "pid": null, "cpu": 0.0,
            "rss": 0, "waiting_for": null, "account": null, "tab": null, "note": null,
        }))
        .unwrap()
    }

    #[test]
    fn published_rows_fill_in_only_computers_not_read_directly() {
        let mut rows = vec![row("host-a", "a1"), row("host-c", "c1")];
        let published = vec![
            row("host-a", "a1-stale"),
            row("host-b", "b1"),
            row("host-b", "b2"),
            row("host-c", "c1-stale"),
        ];
        let added = add_published(&mut rows, published);
        assert_eq!(added, vec!["host-b".to_owned()]);
        let ids: Vec<&str> = rows.iter().map(|r| r.session_id.as_str()).collect();
        assert_eq!(ids, ["a1", "c1", "b1", "b2"]);
    }
}
