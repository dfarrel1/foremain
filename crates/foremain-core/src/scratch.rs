//! `foremain scratch`: per-session temp space (design 13.1).
//!
//! A harness gives each session a temp directory and never removes it, so
//! clones and build output pile up until the disk is full. The rules:
//!
//! - a sweep reports by default; `--apply` removes;
//! - another session's directory is removed only after it has been idle for
//!   the threshold (72 hours by default) and no live process names it;
//! - the current session's directory is never swept;
//! - only directories shaped like a session id are considered.

use std::collections::BTreeSet;

use serde::Serialize;

/// Default idle threshold, hours.
pub const DEFAULT_STALE_HOURS: f64 = 72.0;

/// Bytes per GiB, for printing.
pub const GIB: f64 = 1_073_741_824.0;

/// A session directory name: a UUID (36 characters, four dashes).
pub fn is_session_id(name: &str) -> bool {
    name.len() == 36
        && name.char_indices().all(|(i, c)| {
            matches!(i, 8 | 13 | 18 | 23) == (c == '-') && (c == '-' || c.is_ascii_hexdigit())
        })
}

/// Every session id that appears in `text` (for example `ps` output).
pub fn session_ids_in(text: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let b = text.as_bytes();
    if b.len() < 36 {
        return out;
    }
    for i in 0..=b.len() - 36 {
        if let Some(w) = text.get(i..i + 36)
            && is_session_id(w)
            && (i == 0 || !b[i - 1].is_ascii_hexdigit())
            && b.get(i + 36).is_none_or(|c| !c.is_ascii_hexdigit())
        {
            out.insert(w.to_ascii_lowercase());
        }
    }
    out
}

/// One session directory as found on disk.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SessionDir {
    /// The project directory name it sits under.
    pub project: String,
    /// The session id (directory name).
    pub session: String,
    /// Absolute path.
    pub path: String,
    /// Bytes inside.
    pub bytes: u64,
    /// Hours since the session's transcript (or the directory) last changed.
    pub idle_hours: f64,
}

/// What a sweep does with one directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum SweepAction {
    /// Idle past the threshold, no live process: removed with `--apply`.
    Remove,
    /// The session running the sweep.
    KeepCurrent,
    /// A live process names it.
    KeepLive,
    /// Active within the threshold.
    KeepActive,
    /// It holds git work found nowhere else, or could not be read.
    KeepUnsaved,
}

/// One decision.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SweepRow {
    /// The directory.
    pub dir: SessionDir,
    /// The decision.
    pub action: SweepAction,
    /// What would be lost, for [`SweepAction::KeepUnsaved`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
}

/// Decide a sweep.
pub fn decide_sweep(
    dirs: &[SessionDir],
    live: &BTreeSet<String>,
    current: Option<&str>,
    hours: f64,
) -> Vec<SweepRow> {
    dirs.iter()
        .map(|d| {
            let action = if current.is_some_and(|c| c.eq_ignore_ascii_case(&d.session)) {
                SweepAction::KeepCurrent
            } else if live.contains(&d.session.to_ascii_lowercase()) {
                SweepAction::KeepLive
            } else if d.idle_hours >= hours {
                SweepAction::Remove
            } else {
                SweepAction::KeepActive
            };
            SweepRow {
                dir: d.clone(),
                action,
                why: None,
            }
        })
        .collect()
}

/// The sweep's summary line.
pub fn sweep_summary(rows: &[SweepRow], applied: bool, free_gib: Option<f64>) -> String {
    let gone: Vec<&SweepRow> = rows
        .iter()
        .filter(|r| r.action == SweepAction::Remove)
        .collect();
    #[allow(clippy::cast_precision_loss)]
    let bytes = gone.iter().map(|r| r.dir.bytes).sum::<u64>() as f64;
    let verb = if applied { "removed" } else { "would remove" };
    let free = free_gib.map_or_else(String::new, |f| format!("; {f:.1} GB free"));
    let hint = if applied || gone.is_empty() {
        String::new()
    } else {
        " (report only; foremain scratch sweep --apply removes them)".to_owned()
    };
    format!(
        "scratch: {verb} {} finished session(s), {:.2} GB{free}{hint}",
        gone.len(),
        bytes / GIB
    )
}

/// The message for the session when free disk is low or its own directory
/// is large; `None` when neither.
#[allow(clippy::too_many_arguments)]
pub fn watch_message(
    own_path: &str,
    own_bytes: u64,
    free_gib: f64,
    disk_min_gib: f64,
    self_max_gib: f64,
    others: &[(u64, String)],
) -> Option<String> {
    #[allow(clippy::cast_precision_loss)]
    let own_gib = own_bytes as f64 / GIB;
    if free_gib >= disk_min_gib && own_gib <= self_max_gib {
        return None;
    }
    #[allow(clippy::cast_precision_loss)]
    let biggest: Vec<String> = others
        .iter()
        .filter(|(b, _)| *b as f64 > 0.2 * GIB)
        .take(3)
        .map(|(b, s)| format!("{} {:.1} GB", &s[..s.len().min(8)], *b as f64 / GIB))
        .collect();
    let biggest = if biggest.is_empty() {
        "none over 0.2 GB".to_owned()
    } else {
        biggest.join(", ")
    };
    Some(format!(
        "Scratch space: {free_gib:.1} GB free on the temp volume; this session's temp dir {own_path} holds {own_gib:.1} GB. \
         Delete what you no longer need there now (clones, build output, virtual environments), and reuse one directory \
         instead of making new copies. Largest other sessions: {biggest}. Never delete another live session's files; ask it on the bus."
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "11111111-1111-1111-1111-111111111111";
    const B: &str = "22222222-2222-2222-2222-222222222222";

    fn dir(s: &str, idle: f64) -> SessionDir {
        SessionDir {
            project: "-p".into(),
            session: s.into(),
            path: format!("/t/-p/{s}"),
            bytes: 2048,
            idle_hours: idle,
        }
    }

    #[test]
    fn session_id_shape() {
        assert!(is_session_id(A));
        assert!(!is_session_id("not-a-session"));
        assert!(!is_session_id("11111111-1111-1111-1111-11111111111g"));
        assert!(!is_session_id("111111111-111-1111-1111-111111111111"));
    }

    #[test]
    fn ids_in_ps_output() {
        let ps = format!("claude --resume {A}\nsleeper-{B}\nx{A}0\n");
        let ids = session_ids_in(&ps);
        assert!(ids.contains(A));
        assert!(ids.contains(B));
        assert_eq!(ids.len(), 2);
    }

    #[test]
    fn sweep_keeps_current_live_and_active() {
        let c = "33333333-3333-3333-3333-333333333333";
        let l = "44444444-4444-4444-4444-444444444444";
        let dirs = vec![dir(A, 1000.0), dir(B, 24.0), dir(c, 1000.0), dir(l, 1000.0)];
        let live: BTreeSet<String> = [l.to_owned()].into();
        let rows = decide_sweep(&dirs, &live, Some(c), DEFAULT_STALE_HOURS);
        let acts: Vec<SweepAction> = rows.iter().map(|r| r.action).collect();
        assert_eq!(
            acts,
            vec![
                SweepAction::Remove,
                SweepAction::KeepActive,
                SweepAction::KeepCurrent,
                SweepAction::KeepLive
            ]
        );
        let s = sweep_summary(&rows, false, Some(10.0));
        assert!(s.contains("would remove 1 finished session(s)"));
        assert!(s.contains("--apply"));
        assert!(sweep_summary(&rows, true, None).starts_with("scratch: removed 1"));
    }

    #[test]
    fn watch_quiet_under_thresholds_and_loud_over() {
        assert!(watch_message("/o", 10, 50.0, 5.0, 2.0, &[]).is_none());
        let m = watch_message("/o", 10, 1.0, 5.0, 2.0, &[(1 << 30, B.into())]).unwrap();
        assert!(m.contains("Scratch space: 1.0 GB free"));
        assert!(m.contains("22222222 1.0 GB"));
        assert!(watch_message("/o", 3 << 30, 50.0, 5.0, 2.0, &[]).is_some());
    }
}
