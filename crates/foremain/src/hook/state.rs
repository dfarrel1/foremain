//! foremAIn's own state under `${XDG_STATE_HOME}/foremain/` (design 12):
//! atomic writes, 0600 files in 0700 directories, logs capped at 256 KB.

use std::fs;
use std::path::{Path, PathBuf};

use foremain_sys::fsx::{self, Durability, Mode};
use foremain_sys::paths::Paths;

pub use foremain_sys::fsx::ensure_private_dir;

use foremain_core::session::{self, CLOSED_RETENTION_SECS, SessionRecord, SessionState};

/// Log size cap (design 12).
pub const LOG_CAP: u64 = 256 * 1024;

/// `${XDG_STATE_HOME:-$HOME/.local/state}/foremain` from a variable lookup;
/// `None` when neither variable is an absolute path.
pub fn state_dir_in(get: impl Fn(&str) -> Option<String>) -> Option<PathBuf> {
    Paths::from_lookup(get).state().ok()
}

/// `${XDG_STATE_HOME:-$HOME/.local/state}/foremain` from this process's
/// environment.
pub fn state_dir() -> Result<PathBuf, String> {
    Paths::from_process().state().map_err(|e| e.to_string())
}

/// Write a file of foremAIn's own state: 0600 in 0700 directories, flushed
/// to disk before the rename.
pub fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    fsx::write_atomic(path, data, Mode::Private, Durability::Durable)
}

/// Write state that every hook rewrites (the session registry, throttle
/// stamps): atomic for readers, not flushed, since losing the last write
/// in a crash costs nothing and a flush costs 5 to 10 ms on macOS.
pub fn write_volatile(path: &Path, data: &[u8]) -> std::io::Result<()> {
    fsx::write_atomic(path, data, Mode::Private, Durability::Atomic)
}

/// Append one line to a private log capped at [`LOG_CAP`].
pub fn append_log(path: &Path, line: &str) -> std::io::Result<()> {
    fsx::append_line(path, line, LOG_CAP)
}

/// Open a private log capped at [`LOG_CAP`] for another writer, such as a
/// child process's redirected output.
pub fn open_log(path: &Path) -> std::io::Result<fs::File> {
    fsx::open_log(path, LOG_CAP)
}

/// Append one redacted harness-neutral lens activity event for this session.
pub fn record_lens_event(state: &Path, ev: &foremain_core::lens::LensEvent) -> std::io::Result<()> {
    let Some(base) = session::file_name(&ev.harness, &ev.session_id) else {
        return Ok(());
    };
    let stem = base.strip_suffix(".json").unwrap_or(&base);
    let path = state.join("sessions").join(format!("{stem}.events.jsonl"));
    let line = serde_json::to_string(ev).map_err(std::io::Error::other)?;
    append_log(&path, &line)
}

/// Write this session's registry entry after an event (design 4.1); `vars`
/// say whether a host app (T3 Code) started the session.
#[allow(clippy::too_many_arguments)]
pub fn heartbeat(
    state: &Path,
    harness: &str,
    session_id: &str,
    kind: foremain_core::event::EventKind,
    now: i64,
    repo: Option<String>,
    worktree: Option<String>,
    track: Option<String>,
    identity: Option<foremain_core::team::Attribution>,
    vars: &foremain_sys::ctx::Vars,
) -> std::io::Result<()> {
    let Some(name) = session::file_name(harness, session_id) else {
        return Ok(());
    };
    let dir = state.join("sessions");
    let path = dir.join(&name);
    let prev: Option<SessionRecord> = fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok());
    let rec = SessionRecord::next(
        prev.as_ref(),
        harness,
        session_id,
        kind,
        &session::rfc3339(now),
        repo,
        worktree,
        track,
    );
    let mut rec = rec;
    if let Some(a) = identity.filter(|a| a.owner.is_some() || a.party.is_some()) {
        rec.attribution = a;
    }
    // A session a host app started (T3 Code) says so, for `top` (design 5.3).
    if let Some((host, thread)) =
        foremain_adapters::t3code::host_from_env(|k| vars.get(k).map(str::to_owned))
    {
        rec = rec.with_native("host", host);
        if let Some(t) = thread {
            rec = rec.with_native("t3code_thread", &t);
        }
    }
    let mut text = serde_json::to_vec_pretty(&rec).map_err(std::io::Error::other)?;
    text.push(b'\n');
    write_volatile(&path, &text)?;
    if rec.state == SessionState::Closed {
        prune_closed(&dir, now);
    }
    Ok(())
}

/// Remove closed registry entries older than the retention period.
pub fn prune_closed(dir: &Path, now: i64) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.extension().is_none_or(|x| x != "json") {
            continue;
        }
        let Some(rec) = fs::read(&p)
            .ok()
            .and_then(|b| serde_json::from_slice::<SessionRecord>(&b).ok())
        else {
            continue;
        };
        let age = session::parse_rfc3339(&rec.last_activity).map(|t| now - t);
        if rec.state == SessionState::Closed && age.is_some_and(|a| a > CLOSED_RETENTION_SECS) {
            let _ = fs::remove_file(&p);
            // The session's activity stream goes with its registry entry.
            let _ = fs::remove_file(p.with_extension("events.jsonl"));
        }
    }
}

/// Seconds since `path` was last modified, `None` when it does not exist.
pub fn age_secs(path: &Path, now: i64) -> Option<u64> {
    let m = fs::metadata(path).ok()?.modified().ok()?;
    let t = m.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    Some(u64::try_from(now).unwrap_or(0).saturating_sub(t))
}

#[cfg(test)]
mod tests {
    use super::*;
    use foremain_core::event::EventKind;

    #[test]
    fn heartbeat_writes_private_file_and_close_prunes_old() {
        let t = tempfile::tempdir().unwrap();
        heartbeat(
            t.path(),
            "claude-code",
            "s1",
            EventKind::SessionStart,
            1000,
            None,
            None,
            None,
            None,
            &foremain_sys::ctx::Vars::default(),
        )
        .unwrap();
        let p = t.path().join("sessions/claude-code-s1.json");
        let rec: SessionRecord = serde_json::from_slice(&fs::read(&p).unwrap()).unwrap();
        assert_eq!(rec.state, SessionState::Waiting);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&p).unwrap().permissions().mode() & 0o777,
                0o600
            );
            let d = fs::metadata(t.path().join("sessions")).unwrap();
            assert_eq!(d.permissions().mode() & 0o777, 0o700);
        }
        heartbeat(
            t.path(),
            "claude-code",
            "old",
            EventKind::SessionEnd,
            1000,
            None,
            None,
            None,
            None,
            &foremain_sys::ctx::Vars::default(),
        )
        .unwrap();
        heartbeat(
            t.path(),
            "claude-code",
            "s1",
            EventKind::SessionEnd,
            1000 + CLOSED_RETENTION_SECS + 10,
            None,
            None,
            None,
            None,
            &foremain_sys::ctx::Vars::default(),
        )
        .unwrap();
        assert!(!t.path().join("sessions/claude-code-old.json").exists());
        assert!(p.exists(), "just closed, kept");
        // An id that could escape the directory writes nothing.
        heartbeat(
            t.path(),
            "claude-code",
            "../x",
            EventKind::SessionStart,
            1,
            None,
            None,
            None,
            None,
            &foremain_sys::ctx::Vars::default(),
        )
        .unwrap();
        assert!(!t.path().join("x.json").exists());
    }
}
