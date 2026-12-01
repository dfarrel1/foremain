//! foremAIn's own state under `${XDG_STATE_HOME}/foremain/` (design 12):
//! atomic writes, 0600 files in 0700 directories, logs capped at 256 KB.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use foremain_core::session::{self, CLOSED_RETENTION_SECS, SessionRecord, SessionState};

/// Log size cap (design 12).
pub const LOG_CAP: u64 = 256 * 1024;

/// `${XDG_STATE_HOME:-$HOME/.local/state}/foremain`, or `None` without
/// either variable.
pub fn state_dir(xdg_state: Option<&str>, home: Option<&str>) -> Option<PathBuf> {
    match (xdg_state.filter(|s| s.starts_with('/')), home) {
        (Some(x), _) => Some(Path::new(x).join("foremain")),
        (None, Some(h)) if !h.is_empty() => Some(Path::new(h).join(".local/state/foremain")),
        _ => None,
    }
}

/// Create `dir` (and parents) with mode 0700 for the directories created.
pub fn ensure_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
    }
    #[cfg(not(unix))]
    {
        fs::create_dir_all(dir)
    }
}

fn open_private(path: &Path, append: bool) -> std::io::Result<fs::File> {
    let mut o = OpenOptions::new();
    o.create(true);
    if append {
        o.append(true);
    } else {
        o.write(true).truncate(true);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o.open(path)
}

/// Write `data` to `path` atomically: a temp file beside it, then rename.
pub fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    ensure_dir(dir)?;
    let tmp = dir.join(format!(
        ".{}.tmp-{}",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("f"),
        std::process::id()
    ));
    {
        let mut f = open_private(&tmp, false)?;
        f.write_all(data)?;
        f.sync_all()?;
    }
    fs::rename(&tmp, path)
}

/// Append one line to a log, keeping it under [`LOG_CAP`] by dropping its
/// older half when it grows past the cap.
pub fn append_capped(path: &Path, line: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        ensure_dir(dir)?;
    }
    if fs::metadata(path).is_ok_and(|m| m.len() > LOG_CAP) {
        // Bytes, not text: the half-way point may fall inside a character,
        // and a log with invalid UTF-8 is trimmed rather than emptied.
        let bytes = fs::read(path).unwrap_or_default();
        let keep = bytes.len() / 2;
        let cut = bytes[keep..]
            .iter()
            .position(|&b| b == b'\n')
            .map_or(bytes.len(), |i| keep + i + 1);
        write_atomic(path, &bytes[cut..])?;
    }
    let mut f = open_private(path, true)?;
    writeln!(f, "{}", line.replace('\n', " "))
}

/// Append one redacted harness-neutral lens activity event for this session.
pub fn record_lens_event(state: &Path, ev: &foremain_core::lens::LensEvent) -> std::io::Result<()> {
    let Some(base) = session::file_name(&ev.harness, &ev.session_id) else {
        return Ok(());
    };
    let stem = base.strip_suffix(".json").unwrap_or(&base);
    let path = state.join("sessions").join(format!("{stem}.events.jsonl"));
    let line = serde_json::to_string(ev).map_err(std::io::Error::other)?;
    append_capped(&path, &line)
}

/// Write this session's registry entry after an event (design 4.1).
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
    let mut text = serde_json::to_vec_pretty(&rec).map_err(std::io::Error::other)?;
    text.push(b'\n');
    write_atomic(&path, &text)?;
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
        )
        .unwrap();
        assert!(!t.path().join("x.json").exists());
    }

    #[test]
    fn log_stays_under_cap() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("l.log");
        let line = "x".repeat(1000);
        for _ in 0..600 {
            append_capped(&p, &line).unwrap();
        }
        assert!(fs::metadata(&p).unwrap().len() <= LOG_CAP + 2000);
    }

    #[test]
    fn log_rotation_cuts_at_a_line_inside_multibyte_text() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("l.log");
        // The half-way byte falls inside a two-byte character.
        let mut text = String::from("a");
        while text.len() <= usize::try_from(LOG_CAP).unwrap() {
            text.push_str(&"\u{e9}".repeat(99));
            text.push('\n');
        }
        while text.is_char_boundary(text.len() / 2) {
            text.insert(0, 'a');
        }
        fs::write(&p, &text).unwrap();
        append_capped(&p, "next \u{2026}").unwrap();
        let after = fs::read_to_string(&p).unwrap();
        assert!(after.len() < text.len());
        assert!(after.ends_with("next \u{2026}\n"));
        assert!(after.starts_with('\u{e9}'), "starts on a line boundary");

        // Invalid UTF-8 is trimmed, not emptied.
        let mut bytes = vec![0xff_u8; usize::try_from(LOG_CAP).unwrap()];
        bytes.extend_from_slice(b"\nkept\n");
        fs::write(&p, &bytes).unwrap();
        append_capped(&p, "x").unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"kept\nx\n");
    }

    #[test]
    fn state_dir_prefers_xdg() {
        assert_eq!(
            state_dir(Some("/s"), Some("/h")),
            Some(PathBuf::from("/s/foremain"))
        );
        assert_eq!(
            state_dir(None, Some("/h")),
            Some(PathBuf::from("/h/.local/state/foremain"))
        );
        assert_eq!(state_dir(Some("relative"), None), None);
    }
}
