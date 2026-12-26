//! `foremain scratch sweep|watch|report`: per-session temp space.
//!
//! Built for Claude Code's layout, the harness that has one today:
//! `${CLAUDE_CODE_TMPDIR:-/tmp}/claude-<uid>/<project>/<session-id>/`, with
//! transcripts at `${CLAUDE_CONFIG_DIR:-~/.claude}/projects/<project>/<session-id>.jsonl`
//! and live sessions registered at `${CLAUDE_CONFIG_DIR:-~/.claude}/sessions/<pid>.json`.

use foremain_adapters::HarnessExt as _;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use clap::{Arg, ArgAction, ArgMatches, Command};
use foremain_core::scratch::{self as core, GIB, SessionDir, SweepAction};
use serde_json::json;

use super::common::{dir_size, free_bytes, now_secs, refuse_to, state_dir, write_private};
use super::procs;
use crate::disk_care::guard::holds_work;

fn common_args(c: Command) -> Command {
    c.arg(
        Arg::new("harness")
            .long("harness")
            .value_name("HARNESS")
            .default_value("claude-code")
            .value_parser(["claude-code"])
            .help("Whose temp layout to read"),
    )
    .arg(
        Arg::new("root")
            .long("root")
            .value_name("DIR")
            .help("The temp root [default: the harness's]"),
    )
}

/// The verbs.
pub fn command(verb: &str) -> Command {
    match verb {
        "sweep" => common_args(Command::new("sweep").about("Report (or with --apply remove) finished sessions' temp dirs"))
            .arg(Arg::new("hours").long("hours").value_name("H").default_value("72").value_parser(clap::value_parser!(f64)).help("Idle hours before a session counts as finished"))
            .arg(Arg::new("except").long("except").value_name("SESSION").help("The current session, never swept"))
            .arg(Arg::new("apply").long("apply").action(ArgAction::SetTrue).help("Remove them (needs a working process list)"))
            .arg(crate::output::json_flag()),
        "watch" => common_args(Command::new("watch").about("Warn when free disk is low or this session's temp dir is large; at most once per interval"))
            .arg(Arg::new("session").long("session").required(true).value_name("ID"))
            .arg(
                Arg::new("project")
                    .long("project")
                    .required(true)
                    .value_name("SLUG")
                    .allow_hyphen_values(true)
                    .help("The project directory name (it often starts with -)"),
            )
            .arg(Arg::new("disk-min-gb").long("disk-min-gb").default_value("5").value_parser(clap::value_parser!(f64)))
            .arg(Arg::new("self-max-gb").long("self-max-gb").default_value("2").value_parser(clap::value_parser!(f64)))
            .arg(Arg::new("every-min").long("every-min").default_value("15").value_parser(clap::value_parser!(f64)))
            .arg(Arg::new("hook").long("hook").value_name("HARNESS").value_parser(["claude-code"]).help("Print in a harness's prompt hook format")),
        _ => common_args(Command::new("report").about("Size and idle time of every session temp dir, largest first, and free disk")).arg(crate::output::json_flag()),
    }
}

fn config_dir() -> Option<PathBuf> {
    foremain_adapters::Harness::ClaudeCode.config_dir(&|k| std::env::var(k).ok())
}

fn root(m: &ArgMatches) -> PathBuf {
    if let Some(r) = m.get_one::<String>("root") {
        return PathBuf::from(r);
    }
    default_root()
}

/// Claude Code's temp root (`Harness::scratch_root`), with symbolic links
/// in its base directory resolved, so `/tmp` on macOS reads as the
/// `/private/tmp` the harness reports.
pub fn default_root() -> PathBuf {
    let uid = rustix::process::getuid().as_raw();
    let root = foremain_adapters::Harness::ClaudeCode
        .scratch_root(&|k| std::env::var(k).ok(), uid)
        .expect("Claude Code has a scratch root");
    match (root.parent(), root.file_name()) {
        (Some(base), Some(name)) => fs::canonicalize(base).map_or(root.clone(), |b| b.join(name)),
        _ => root,
    }
}

fn mtime(p: &Path) -> Option<u64> {
    foremain_sys::fsx::mtime(p).and_then(|t| u64::try_from(t).ok())
}

/// Every session directory under the root.
pub(crate) fn sessions(root: &Path) -> Vec<SessionDir> {
    let now = now_secs();
    let transcripts = config_dir().map(|c| c.join("projects"));
    let mut out = Vec::new();
    let Ok(projects) = fs::read_dir(root) else {
        return out;
    };
    let mut projects: Vec<_> = projects.flatten().collect();
    projects.sort_by_key(fs::DirEntry::file_name);
    for p in projects {
        let Ok(t) = p.file_type() else { continue };
        if !t.is_dir() {
            continue;
        }
        let project = p.file_name().to_string_lossy().into_owned();
        let Ok(rd) = fs::read_dir(p.path()) else {
            continue;
        };
        let mut dirs: Vec<_> = rd.flatten().collect();
        dirs.sort_by_key(fs::DirEntry::file_name);
        for s in dirs {
            let session = s.file_name().to_string_lossy().into_owned();
            if !core::is_session_id(&session) || !s.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            let last = transcripts
                .as_ref()
                .and_then(|t| mtime(&t.join(&project).join(format!("{session}.jsonl"))))
                .or_else(|| mtime(&s.path()))
                .unwrap_or(now);
            #[allow(clippy::cast_precision_loss)]
            let idle_hours = now.saturating_sub(last) as f64 / 3600.0;
            out.push(SessionDir {
                project: project.clone(),
                session,
                path: s.path().display().to_string(),
                bytes: dir_size(&s.path()),
                idle_hours,
            });
        }
    }
    out
}

/// Session ids with a live process: the harness's registry where the pid is
/// alive, and every id named on a running command line. `Err` when the
/// process list could not be read.
pub(crate) fn live_sessions() -> Result<BTreeSet<String>, String> {
    let mut live = procs::session_ids_on_command_lines()?;
    if let Some(reg) = config_dir().map(|c| c.join("sessions"))
        && let Ok(rd) = fs::read_dir(reg)
    {
        for e in rd.flatten() {
            let Ok(text) = fs::read_to_string(e.path()) else {
                continue;
            };
            let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else {
                continue;
            };
            if let (Some(sid), Some(pid)) = (v["sessionId"].as_str(), v["pid"].as_i64())
                && procs::pid_alive(pid)
            {
                live.insert(sid.to_ascii_lowercase());
            }
        }
    }
    Ok(live)
}

#[allow(clippy::cast_precision_loss)]
fn free_gib(root: &Path) -> Option<f64> {
    free_bytes(root).map(|b| b as f64 / GIB)
}

fn sweep(m: &ArgMatches, io: &mut crate::repo::Io<'_>) -> u8 {
    let root = root(m);
    let apply = m.get_flag("apply");
    let hours = m
        .get_one::<f64>("hours")
        .copied()
        .unwrap_or(core::DEFAULT_STALE_HOURS);
    let live = match live_sessions() {
        Ok(l) => l,
        Err(e) if apply => {
            return refuse_to(
                io.err,
                "scratch sweep",
                "could not read the process list",
                &e,
                "a directory is removed only when no live process names it; fix ps, or re-run without --apply for a report",
            );
        }
        Err(_) => BTreeSet::new(),
    };
    let mut rows = core::decide_sweep(
        &sessions(&root),
        &live,
        m.get_one::<String>("except").map(String::as_str),
        hours,
    );
    for r in rows.iter_mut().filter(|r| r.action == SweepAction::Remove) {
        r.why = holds_work(Path::new(&r.dir.path));
        if r.why.is_some() {
            r.action = SweepAction::KeepUnsaved;
        }
    }
    let mut failed = 0;
    for r in rows.iter().filter(|r| r.action == SweepAction::Remove) {
        if apply && let Err(e) = fs::remove_dir_all(&r.dir.path) {
            failed += 1;
            crate::say!(io.err, "could not remove {}: {e}", r.dir.path);
        }
    }
    if m.get_flag("json") {
        crate::say!(
            io.out,
            "{}",
            serde_json::to_string_pretty(&crate::output::stamped(
                foremain_core::schema::Output::ScratchSweep,
                &json!({ "applied": apply, "root": root, "rows": rows })
            ))
            .unwrap_or_default()
        );
    } else {
        let verb = if apply { "removed" } else { "would remove" };
        #[allow(clippy::cast_precision_loss)]
        for r in rows.iter().filter(|r| r.action == SweepAction::Remove) {
            crate::say!(
                io.out,
                "{verb} {}  {:.2} GB  idle {:.0} h",
                r.dir.session,
                r.dir.bytes as f64 / GIB,
                r.dir.idle_hours
            );
        }
        for r in &rows {
            if let Some(why) = &r.why {
                crate::say!(io.out, "kept {}: {why}", r.dir.session);
            }
        }
        crate::say!(
            io.out,
            "{}",
            core::sweep_summary(&rows, apply, free_gib(&root))
        );
    }
    u8::from(failed > 0)
}

/// Limits for [`watch_for`].
#[derive(Debug, Clone, Copy)]
pub struct WatchLimits {
    /// Warn below this much free disk, in GB.
    pub disk_min_gb: f64,
    /// Warn when this session's own temp dir is larger, in GB.
    pub self_max_gb: f64,
    /// At most one warning per this many minutes.
    pub every_min: f64,
}

impl Default for WatchLimits {
    fn default() -> Self {
        Self {
            disk_min_gb: 5.0,
            self_max_gb: 2.0,
            every_min: 15.0,
        }
    }
}

/// The low-disk or large-temp-dir warning for one session, at most once per
/// interval; `None` when there is nothing to say.
pub fn watch_for(root: &Path, session: &str, project: &str, lim: WatchLimits) -> Option<String> {
    let stamp = state_dir()
        .ok()
        .map(|d| d.join("scratch").join(format!("watch-{session}")));
    if let Some(s) = &stamp
        && let Some(t) = mtime(s)
    {
        #[allow(clippy::cast_precision_loss)]
        if (now_secs().saturating_sub(t) as f64) < lim.every_min * 60.0 {
            return None;
        }
    }
    let own = root.join(project).join(session);
    let own_bytes = if own.is_dir() { dir_size(&own) } else { 0 };
    let mut others: Vec<(u64, String)> = sessions(root)
        .into_iter()
        .filter(|s| s.session != session)
        .map(|s| (s.bytes, s.session))
        .collect();
    others.sort_by(|a, b| b.cmp(a));
    let msg = core::watch_message(
        &own.display().to_string(),
        own_bytes,
        free_gib(root).unwrap_or(f64::MAX),
        lim.disk_min_gb,
        lim.self_max_gb,
        &others,
    )?;
    if let Some(s) = &stamp {
        let _ = write_private(s, b"");
    }
    Some(msg)
}

/// A one-line report of finished sessions' temp dirs that `scratch sweep
/// --apply` would remove; `None` when there are none. Removes nothing.
pub fn stale_report(root: &Path, except: Option<&str>) -> Option<String> {
    let dirs = sessions(root);
    // A live session only keeps a directory, so when none would go even with
    // no session live, the process table is not read (a `ps` of every
    // process costs tens of milliseconds at session start).
    let none_live = core::decide_sweep(&dirs, &BTreeSet::new(), except, core::DEFAULT_STALE_HOURS);
    if !none_live.iter().any(|r| r.action == SweepAction::Remove) {
        return None;
    }
    let live = live_sessions().unwrap_or_default();
    let rows = core::decide_sweep(&dirs, &live, except, core::DEFAULT_STALE_HOURS);
    rows.iter()
        .any(|r| r.action == SweepAction::Remove)
        .then(|| {
            format!(
                "{}\nfix: foremain scratch sweep --apply removes them",
                core::sweep_summary(&rows, false, free_gib(root))
            )
        })
}

/// Remove this session's own temp dir, `<root>/<project>/<session>`. Refuses
/// names that could reach outside it, and a directory holding git work found
/// nowhere else.
pub fn remove_own(root: &Path, session: &str, project: &str) -> Result<bool, String> {
    let ok =
        |s: &str| !s.is_empty() && s != "." && s != ".." && !s.contains('/') && !s.contains('\\');
    if !ok(session) || !ok(project) {
        return Err(format!(
            "refusing a session or project name that is not one path component: {project}/{session}"
        ));
    }
    let dir = root.join(project).join(session);
    if !dir.is_dir() {
        return Ok(false);
    }
    if let Some(why) = holds_work(&dir) {
        return Err(format!("kept {}: {why}", dir.display()));
    }
    fs::remove_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    Ok(true)
}

fn watch(m: &ArgMatches, io: &mut crate::repo::Io<'_>) -> u8 {
    let session = m.get_one::<String>("session").cloned().unwrap_or_default();
    let project = m.get_one::<String>("project").cloned().unwrap_or_default();
    let lim = WatchLimits {
        disk_min_gb: m.get_one::<f64>("disk-min-gb").copied().unwrap_or(5.0),
        self_max_gb: m.get_one::<f64>("self-max-gb").copied().unwrap_or(2.0),
        every_min: m.get_one::<f64>("every-min").copied().unwrap_or(15.0),
    };
    let Some(msg) = watch_for(&root(m), &session, &project, lim) else {
        return 0;
    };
    if m.get_one::<String>("hook").is_some() {
        crate::say!(
            io.out,
            "{}",
            json!({ "hookSpecificOutput": { "hookEventName": "UserPromptSubmit", "additionalContext": msg } })
        );
    } else {
        crate::say!(io.out, "{msg}");
    }
    0
}

fn report(m: &ArgMatches, io: &mut crate::repo::Io<'_>) -> u8 {
    let root = root(m);
    let mut rows = sessions(&root);
    rows.sort_by_key(|r| std::cmp::Reverse(r.bytes));
    if m.get_flag("json") {
        crate::say!(
            io.out,
            "{}",
            serde_json::to_string_pretty(&crate::output::stamped(
                foremain_core::schema::Output::ScratchReport,
                &json!({ "root": root, "free_gib": free_gib(&root), "sessions": rows })
            ))
            .unwrap_or_default()
        );
        return 0;
    }
    #[allow(clippy::cast_precision_loss)]
    for r in &rows {
        crate::say!(
            io.out,
            "{:6.2} GB  idle {:5.1} h  {}  {}",
            r.bytes as f64 / GIB,
            r.idle_hours,
            r.session,
            r.project
        );
    }
    #[allow(clippy::cast_precision_loss)]
    let total = rows.iter().map(|r| r.bytes).sum::<u64>() as f64 / GIB;
    crate::say!(
        io.out,
        "{total:.2} GB in {} session(s) under {}{}",
        rows.len(),
        root.display(),
        free_gib(&root).map_or_else(String::new, |f| format!("; {f:.1} GB free"))
    );
    0
}

/// Run one verb.
pub fn run(verb: &str, m: &ArgMatches, io: &mut crate::repo::Io<'_>) -> u8 {
    match verb {
        "sweep" => sweep(m, io),
        "watch" => watch(m, io),
        _ => report(m, io),
    }
}
