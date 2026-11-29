//! Which processes are running where: the facts behind "never remove a
//! directory a running process is using".

use std::collections::BTreeSet;
use std::time::Duration;

use foremain_core::git_text::{ProcCwd, parse_lsof_cwds};
use foremain_git::Outcome;

const PROBE_TIMEOUT: Duration = Duration::from_secs(20);

/// Every process's current directory, read once. `Err` when no probe is
/// available: the caller must treat that as unknown.
pub fn cwd_table() -> Result<Vec<ProcCwd>, String> {
    match foremain_git::run("lsof", ["-a", "-d", "cwd", "-Fpcn"], None, PROBE_TIMEOUT) {
        // lsof exits 1 when it could not read some processes; what it read
        // still counts.
        Outcome::Success(o) => return Ok(parse_lsof_cwds(&o.stdout)),
        Outcome::Failed(o) if !o.stdout.is_empty() => return Ok(parse_lsof_cwds(&o.stdout)),
        Outcome::NotFound | Outcome::Failed(_) => {}
        Outcome::TimedOut(t) => return Err(format!("lsof timed out after {}s", t.as_secs())),
        Outcome::Error(e) => return Err(format!("lsof: {e}")),
    }
    proc_cwds()
}

fn proc_cwds() -> Result<Vec<ProcCwd>, String> {
    let rd =
        std::fs::read_dir("/proc").map_err(|_| "neither lsof nor /proc is available".to_owned())?;
    let mut out = Vec::new();
    for e in rd.flatten() {
        let pid = e.file_name().to_string_lossy().into_owned();
        if !pid.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let Ok(cwd) = std::fs::read_link(e.path().join("cwd")) else {
            continue;
        };
        let comm = std::fs::read_to_string(e.path().join("comm")).unwrap_or_default();
        out.push(ProcCwd {
            pid,
            comm: comm.trim().to_owned(),
            cwd: cwd.display().to_string(),
        });
    }
    Ok(out)
}

/// Whether process `pid` exists (signal 0; a process owned by another user
/// counts as existing).
#[cfg(unix)]
pub fn pid_alive(pid: i64) -> bool {
    // Zero and negative values name process groups, not a process.
    let Some(p) = i32::try_from(pid)
        .ok()
        .filter(|p| *p > 0)
        .and_then(rustix::process::Pid::from_raw)
    else {
        return false;
    };
    match rustix::process::test_kill_process(p) {
        Ok(()) => true,
        Err(e) => e == rustix::io::Errno::PERM,
    }
}

/// Off Unix every pid reads as alive, so nothing is removed on its account.
#[cfg(not(unix))]
pub fn pid_alive(_pid: i64) -> bool {
    true
}

/// Session ids named on any running process's command line.
pub fn session_ids_on_command_lines() -> Result<BTreeSet<String>, String> {
    match foremain_git::run("ps", ["axww", "-o", "command="], None, PROBE_TIMEOUT) {
        Outcome::Success(o) => Ok(foremain_core::scratch::session_ids_in(&o.stdout)),
        other => Err(crate::tools::common::describe("ps", &other)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn this_process_is_alive_and_a_huge_pid_is_not() {
        assert!(pid_alive(i64::from(std::process::id())));
        assert!(!pid_alive(i64::from(i32::MAX)));
        assert!(!pid_alive(-1));
    }

    #[test]
    fn an_empty_temp_dir_has_no_process() {
        let t = tempfile::tempdir().unwrap();
        let real = std::fs::canonicalize(t.path()).unwrap();
        if let Ok(table) = cwd_table() {
            let found = foremain_core::git_text::cwds_under(&table, &real.display().to_string());
            assert_eq!(found, Vec::<String>::new());
        }
    }
}
