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

/// Session ids named on any running process's command line.
pub fn session_ids_on_command_lines() -> Result<BTreeSet<String>, String> {
    match foremain_git::run("ps", ["axww", "-o", "command="], None, PROBE_TIMEOUT) {
        Outcome::Success(o) => Ok(foremain_core::scratch::session_ids_in(&o.stdout)),
        other => Err(crate::tools::common::describe("ps", &other)),
    }
}

/// A process's start, in clock ticks since boot (`/proc/<pid>/stat` field
/// 22), when it lives and is not a zombie. With the pid it names one
/// process: a pid used again has another start.
pub fn start_ticks(pid: i64) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let (_, rest) = stat.rsplit_once(") ")?;
    let mut fields = rest.split_whitespace();
    if fields.next()? == "Z" {
        return None;
    }
    // `rest` starts at field 3 (state); field 22 is the 20th from here.
    fields.nth(18)?.parse().ok()
}

/// The boot this machine runs in.
pub fn boot_id() -> Result<String, String> {
    let p = "/proc/sys/kernel/random/boot_id";
    std::fs::read_to_string(p)
        .map(|s| s.trim().to_owned())
        .map_err(|e| format!("{p}: {e}"))
}

/// A process's parent pid (`/proc/<pid>/stat` field 4), when it lives.
pub fn parent_pid(pid: i64) -> Option<i64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let (_, rest) = stat.rsplit_once(") ")?;
    rest.split_whitespace().nth(1)?.parse().ok()
}

/// A variable in a process's environment (`/proc/<pid>/environ`), when it
/// is readable and set.
pub fn env_var(pid: i64, name: &str) -> Option<String> {
    let raw = std::fs::read(format!("/proc/{pid}/environ")).ok()?;
    env_in(&raw, name)
}

/// `name` in a NUL-separated environment block, when set and not empty.
pub fn env_in(environ: &[u8], name: &str) -> Option<String> {
    let key = format!("{name}=");
    environ
        .split(|b| *b == 0)
        .find_map(|kv| kv.strip_prefix(key.as_bytes()))
        .map(|v| String::from_utf8_lossy(v).into_owned())
        .filter(|v| !v.is_empty())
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
