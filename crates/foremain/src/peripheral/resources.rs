//! Reading this machine's resources (design 30.8) and keeping the short
//! history its disk forecasts come from. The model, the parsers and the
//! forecast are in `foremain_core::peripheral_resources`.
//!
//! Linux reads `/proc/loadavg` and `/proc/meminfo`; macOS reads
//! `sysctl -n vm.loadavg hw.memsize vm.swapusage` and `vm_stat`; both read
//! `df -kP`. The history is `${XDG_STATE_HOME}/foremain/peripheral/resources.jsonl`:
//! one sample a minute at most, a day kept.

use std::path::{Path, PathBuf};
use std::time::Duration;

use foremain_core::peripheral_resources::{self as model, Resources, Sample};

/// Keep this much history.
const KEEP_SECS: i64 = 24 * 3600;
/// At most one sample this often.
const EVERY_SECS: i64 = 60;
/// A day of samples a minute apart is about 150 KB; past this the older
/// half goes.
const CAP_BYTES: u64 = 512 * 1024;

/// The history file.
pub fn history_path(state: &Path) -> PathBuf {
    state.join("peripheral/resources.jsonl")
}

fn sh(program: &str, args: &[&str]) -> Option<String> {
    foremain_git::run(program, args, None, Duration::from_secs(5)).stdout()
}

/// This machine's resources now, with no forecast.
pub fn read(now: i64) -> Resources {
    // The machine's CPUs, not this process's share of them: a build or a
    // session can run under a CPU quota that hides the rest.
    let cores = std::fs::read_to_string("/proc/cpuinfo")
        .ok()
        .map(|t| model::parse_cpuinfo(&t))
        .filter(|n| *n > 0)
        .or_else(|| sh("sysctl", &["-n", "hw.logicalcpu"]).and_then(|t| t.trim().parse().ok()))
        .or_else(|| {
            std::thread::available_parallelism()
                .ok()
                .and_then(|n| u32::try_from(n.get()).ok())
        })
        .unwrap_or(0);
    let mut r = Resources {
        at: now,
        cores,
        disks: sh("df", &["-kP"]).map_or_default(|t| model::parse_df(&t)),
        ..Resources::default()
    };
    if let Ok(t) = std::fs::read_to_string("/proc/loadavg") {
        if let Some((a, b, c)) = model::parse_loadavg(&t) {
            (r.load1, r.load5, r.load15) = (a, b, c);
        }
        if let Some((t, a, st, sf)) = std::fs::read_to_string("/proc/meminfo")
            .ok()
            .and_then(|t| model::parse_meminfo(&t))
        {
            (r.mem_total, r.mem_available, r.swap_total, r.swap_free) = (t, a, st, sf);
        }
    } else {
        if let Some((a, b, c)) =
            sh("sysctl", &["-n", "vm.loadavg"]).and_then(|t| model::parse_loadavg(&t))
        {
            (r.load1, r.load5, r.load15) = (a, b, c);
        }
        r.mem_total = sh("sysctl", &["-n", "hw.memsize"])
            .and_then(|t| t.trim().parse().ok())
            .unwrap_or(0);
        r.mem_available = sh("vm_stat", &[])
            .and_then(|t| model::parse_vm_stat(&t))
            .unwrap_or(0);
    }
    r
}

/// The history, oldest first; unreadable lines skipped.
pub fn history(state: &Path) -> Vec<Sample> {
    std::fs::read_to_string(history_path(state))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}

/// Read this machine, forecast each disk from the history, and add this
/// reading to the history when the last sample is a minute old.
pub fn sample(state: &Path, now: i64) -> Resources {
    let mut r = read(now);
    let hist = history(state);
    r.forecast(&hist);
    if hist.last().is_none_or(|s| now - s.at >= EVERY_SECS) {
        record(state, &hist, &r.sample());
    }
    r
}

fn record(state: &Path, hist: &[Sample], s: &Sample) {
    let path = history_path(state);
    let Ok(line) = serde_json::to_string(s) else {
        return;
    };
    // Drop samples older than a day once they make up a tenth of the file.
    let old = hist.iter().filter(|h| h.at < s.at - KEEP_SECS).count();
    if old > 0 && old * 10 >= hist.len() {
        let kept: String = hist
            .iter()
            .filter(|h| h.at >= s.at - KEEP_SECS)
            .filter_map(|h| serde_json::to_string(h).ok())
            .map(|l| l + "\n")
            .collect();
        let _ = foremain_sys::fsx::write_atomic(
            &path,
            kept.as_bytes(),
            foremain_sys::fsx::Mode::Private,
            foremain_sys::fsx::Durability::Atomic,
        );
    }
    let _ = foremain_sys::fsx::append_line(&path, &line, CAP_BYTES);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_this_machine() {
        let r = read(1);
        assert!(r.cores > 0);
        assert!(r.mem_total >= r.mem_available);
        assert!(r.disks.iter().all(|d| d.total >= d.available));
    }

    #[test]
    fn samples_once_a_minute_and_drops_a_day_old() {
        let d = tempfile::tempdir().unwrap();
        let s = |at| Sample {
            at,
            disks: vec![("/".into(), 5)],
        };
        record(d.path(), &[], &s(100));
        let _ = sample(d.path(), 130);
        assert_eq!(history(d.path()).len(), 1, "under a minute: not kept");
        let _ = sample(d.path(), 200);
        assert_eq!(history(d.path()).len(), 2);
        let hist = history(d.path());
        record(d.path(), &hist, &s(150 + KEEP_SECS));
        let ats: Vec<i64> = history(d.path()).iter().map(|h| h.at).collect();
        assert_eq!(ats, [200, 150 + KEEP_SECS]);
    }
}
