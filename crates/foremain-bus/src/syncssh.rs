//! The degraded path while the live link is down: copy the internal bus
//! file's lines one computer lacks to the other, over ssh, by id. Each
//! daemon then signs and publishes what it gained as usual; when the link
//! heals, id dedup keeps every event single. A second run copies nothing.
//!
//! Only lines the live path accepts cross (`check_wire_line`, agent-bus
//! #14), so ssh never carries a line abusd would refuse. This crate opens no
//! socket: it runs the `ssh` program.

use anyhow::{Result, anyhow};
use foremain_core::bus::{INTERNAL, check_wire_line, line_id, parse_line};
use std::collections::HashSet;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

/// The ssh program: `FOREMAIN_SSH`, then `ABUS_SSH` (the agent-bus name
/// tests use), then `ssh`.
pub fn ssh_program() -> String {
    ["FOREMAIN_SSH", "ABUS_SSH"]
        .iter()
        .find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()))
        .unwrap_or_else(|| "ssh".into())
}

/// Runs a shell command on `host` in batch mode: no prompt, and a host that
/// needs a password or has an unknown key fails fast.
pub fn remote_run(ssh: &str, host: &str, command: &str, stdin: Option<&[u8]>) -> Result<Vec<u8>> {
    let mut c = Command::new(ssh);
    c.args([
        "-o",
        "BatchMode=yes",
        "-o",
        "ConnectTimeout=10",
        host,
        command,
    ])
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .stdin(if stdin.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    });
    let mut child = c
        .spawn()
        .map_err(|e| anyhow!("ssh {host}: cannot run {ssh}: {e}"))?;
    if let (Some(data), Some(mut w)) = (stdin, child.stdin.take()) {
        w.write_all(data)?;
    }
    let out = child.wait_with_output()?;
    if !out.status.success() {
        return Err(anyhow!(
            "ssh {host}: {}: {}",
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(out.stdout)
}

/// Single-quotes a string for a POSIX shell.
pub fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// The lines of a file's text that the live path would accept for this
/// bus's internal namespace, first copy of each id only, with their ids.
fn wire_lines<'a>(text: &'a str, bus: &str, now: i64) -> (HashSet<String>, Vec<(String, &'a str)>) {
    let mut ids = HashSet::new();
    let mut lines = vec![];
    for l in text.lines() {
        let l = l.trim_end_matches('\r');
        if !l.starts_with('{') || check_wire_line(l, INTERNAL, bus, now).is_err() {
            continue;
        }
        let Some(view) = parse_line(l) else { continue };
        let id = line_id(l, &view);
        if ids.insert(id.clone()) {
            lines.push((id, l));
        }
    }
    (ids, lines)
}

/// How many lines each side gained.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SyncResult {
    pub pulled: usize,
    pub pushed: usize,
}

/// The other computer's internal file of a bus, relative to its home: the
/// same layout as here.
pub fn default_remote_file(bus: &str) -> String {
    format!(".local/state/agent-bus/buses/{bus}/internal.jsonl")
}

/// Copies the internal file's missing lines both ways between `local` and
/// `remote_file` on `host`, with the ssh program `ssh`.
pub fn sync_ssh(
    ssh: &str,
    local: &Path,
    bus: &str,
    host: &str,
    remote_file: &str,
    now: i64,
) -> Result<SyncResult> {
    let mine = match std::fs::read(local) {
        Ok(b) => String::from_utf8_lossy(&b).into_owned(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e.into()),
    };
    let q = shell_quote(remote_file);
    let theirs = remote_run(ssh, host, &format!("cat {q} 2>/dev/null || true"), None)?;
    let theirs = String::from_utf8_lossy(&theirs);
    let (my_ids, my_lines) = wire_lines(&mine, bus, now);
    let (their_ids, their_lines) = wire_lines(&theirs, bus, now);

    let mut r = SyncResult::default();
    let mut pull = String::new();
    for (id, l) in &their_lines {
        if !my_ids.contains(id) {
            pull.push_str(l);
            pull.push('\n');
            r.pulled += 1;
        }
    }
    let mut push = String::new();
    for (id, l) in &my_lines {
        if !their_ids.contains(id) {
            push.push_str(l);
            push.push('\n');
            r.pushed += 1;
        }
    }
    if !pull.is_empty() {
        if let Some(dir) = local.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(local)?;
        f.write_all(pull.as_bytes())?;
    }
    if !push.is_empty() {
        let cmd = format!("mkdir -p \"$(dirname {q})\" && cat >> {q}");
        remote_run(ssh, host, &cmd, Some(push.as_bytes()))?;
    }
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v2(id: &str, msg: &str) -> String {
        format!(
            r#"{{"v":2,"id":"{id}","ts":"2026-12-04T10:00:00Z","level":"info","topic":"update","msg":"{msg}","ns":"internal","bus":"b","owner":"o","party":"p","session_id":"s"}}"#
        )
    }

    /// Copies missing lines both ways, is idempotent, never copies a line
    /// the live path refuses, and fails when ssh fails. The stand-in ssh
    /// runs the remote command locally with HOME at the "remote" directory.
    #[test]
    fn copies_missing_lines_both_ways() {
        let dir = tempfile::tempdir().unwrap();
        let remote_home = dir.path().join("remote");
        let rel = default_remote_file("b");
        let rfile = remote_home.join(&rel);
        std::fs::create_dir_all(rfile.parent().unwrap()).unwrap();
        let fake = dir.path().join("fake-ssh");
        std::fs::write(
            &fake,
            format!(
                "#!/bin/sh\n# skip -o opts and host\nwhile [ \"$1\" = -o ]; do shift 2; done\nshift\ncd {} && exec sh -c \"$1\"\n",
                shell_quote(&remote_home.display().to_string())
            ),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let local = dir.path().join("local.jsonl");
        let here = v2("01JCD4ZQ8N3W5X7Y9A2B4C6D81", "here only");
        let there = v2("01JCD4ZQ8N3W5X7Y9A2B4C6D82", "there only");
        let both = v2("01JCD4ZQ8N3W5X7Y9A2B4C6D83", "both");
        let refused =
            r#"{"ts":"2026-12-04T10:00:00Z","level":"shout","msg":"bad level","owner":"o"}"#;
        std::fs::write(&local, format!("{here}\n{both}\n")).unwrap();
        std::fs::write(&rfile, format!("{there}\n{both}\n{refused}\n")).unwrap();
        let now = foremain_core::bus::time::parse_ts("2026-12-04T10:05:00Z").unwrap();
        let fake = fake.display().to_string();
        let run = |host: &str| sync_ssh(&fake, &local, "b", host, &rel, now);
        assert_eq!(
            run("h").unwrap(),
            SyncResult {
                pulled: 1,
                pushed: 1
            }
        );
        let lt = std::fs::read_to_string(&local).unwrap();
        let rt = std::fs::read_to_string(&rfile).unwrap();
        assert!(
            lt.contains("there only") && !lt.contains("bad level"),
            "{lt}"
        );
        assert!(rt.contains("here only"), "{rt}");
        assert_eq!(
            run("h").unwrap(),
            SyncResult::default(),
            "second run copies nothing"
        );
        let failing = dir.path().join("failing-ssh");
        std::fs::write(
            &failing,
            "#!/bin/sh\necho 'connect: timed out' >&2\nexit 255\n",
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&failing, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let err =
            sync_ssh(&failing.display().to_string(), &local, "b", "h", &rel, now).unwrap_err();
        assert!(format!("{err:#}").contains("timed out"), "{err:#}");
    }
}
