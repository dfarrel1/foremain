//! A job queue folder as `top` rows (design 27.2): the row source for a
//! computer that runs jobs rather than sessions, such as a cloud job
//! runner fed from a queue folder on an always-on machine.
//!
//! The folder holds `STATUS` (one line the relay rewrites while it runs),
//! `queue/<job>/`, `running/<job>/` and `done/<job>/`; a job folder may
//! hold `run.log` and, once finished, `exit` (the exit code). Read with
//! `foremain top --json --queue <dir> --machine <name>`.

use std::fs;
use std::path::Path;

use foremain_core::session_view::{Row, View};

/// The relay counts as up while `STATUS` is younger than this (seconds).
pub const RELAY_FRESH_SECS: i64 = 60;
/// A finished job shows for this long (seconds).
pub const DONE_SHOWN_SECS: i64 = 30 * 60;

fn mtime(p: &Path) -> Option<i64> {
    super::collect::file_mtime(p)
}

/// The last non-empty line of a job's `run.log` (its last 400 bytes).
fn last_line(p: &Path) -> String {
    super::collect::read_tail(p, 400).map_or_else(String::new, |(t, _)| {
        t.lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("")
            .trim()
            .to_owned()
    })
}

fn job_row(
    machine: &str,
    dir: &Path,
    job: &str,
    state: View,
    what: String,
    at: i64,
    named: bool,
) -> Row {
    Row {
        machine: machine.to_owned(),
        harness: "job".into(),
        session_id: format!("{machine}-{job}"),
        label: format!("job {job}"),
        state,
        named,
        cwd: dir.display().to_string(),
        repo: None,
        active: at,
        spoke: at,
        last_prompt: String::new(),
        last_said: what,
        pid: None,
        cpu: 0.0,
        rss: 0,
        waiting_for: None,
        account: None,
        tab: None,
        note: None,
    }
}

fn jobs(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir).map_or_else(
        |_| Vec::new(),
        |rd| {
            rd.flatten()
                .filter(|e| e.path().is_dir())
                .filter_map(|e| e.file_name().to_str().map(str::to_owned))
                .collect()
        },
    );
    v.sort();
    v
}

/// Every row of the queue at `dir`: the relay first, then running, queued
/// and recently finished jobs.
pub fn rows(dir: &Path, machine: &str, now: i64) -> Vec<Row> {
    let status = dir.join("STATUS");
    let line = fs::read_to_string(&status)
        .map_or_else(|_| "no STATUS file".into(), |t| t.trim().to_owned());
    let at = mtime(&status).unwrap_or(0);
    let up = at > 0 && now - at < RELAY_FRESH_SECS;
    let relay = if up {
        "relay up".to_owned()
    } else if at > 0 {
        format!("relay down: STATUS {} min old", (now - at) / 60)
    } else {
        "relay down: no STATUS file".to_owned()
    };
    let mut out = vec![job_row(
        machine,
        dir,
        "relay",
        if up && !line.contains("running=0") {
            View::Busy
        } else {
            View::Idle
        },
        format!("{relay} · {line}"),
        at,
        true,
    )];
    out[0].session_id = format!("{machine}-relay");
    out[0].label = "queue relay".into();
    for (kind, state) in [("running", View::Busy), ("queue", View::Idle)] {
        let d = dir.join(kind);
        for job in jobs(&d) {
            let jd = d.join(&job);
            let log = jd.join("run.log");
            let at = mtime(&log).or_else(|| mtime(&jd)).unwrap_or(0);
            let tail = last_line(&log);
            let what = if tail.is_empty() {
                kind.to_owned()
            } else {
                format!("{kind}: {tail}")
            };
            out.push(job_row(machine, dir, &job, state, what, at, true));
        }
    }
    let done = dir.join("done");
    for job in jobs(&done) {
        let jd = done.join(&job);
        let at = mtime(&jd.join("exit")).or_else(|| mtime(&jd)).unwrap_or(0);
        if now - at > DONE_SHOWN_SECS {
            continue;
        }
        let code = fs::read_to_string(jd.join("exit"))
            .map_or_else(|_| String::new(), |t| t.trim().to_owned());
        let tail = last_line(&jd.join("run.log"));
        let what = match code.as_str() {
            "0" => format!("finished · {tail}"),
            "" => format!("finished, no exit code · {tail}"),
            c => format!("FAILED exit {c} · {tail}"),
        };
        out.push(job_row(machine, dir, &job, View::Idle, what, at, false));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime};

    fn touch(p: &Path, text: &str, ago: u64) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
        let t = SystemTime::now() - Duration::from_secs(ago);
        fs::File::options()
            .write(true)
            .open(p)
            .unwrap()
            .set_modified(t)
            .unwrap();
    }

    #[test]
    fn queue_folder_becomes_rows() {
        let d = tempfile::tempdir().unwrap();
        let q = d.path();
        touch(&q.join("STATUS"), "up running=1/6 queued=1\n", 5);
        touch(
            &q.join("running/build-1/run.log"),
            "start\n12:00 compiling widgets\n",
            30,
        );
        touch(&q.join("queue/build-2/run.sh"), "#!/bin/sh\n", 60);
        touch(&q.join("done/build-0/run.log"), "total 3m\n", 120);
        touch(&q.join("done/build-0/exit"), "2\n", 120);
        touch(&q.join("done/old/exit"), "0\n", 7200);
        let now = super::super::ctx::unix_now();
        let rows = rows(q, "runner", now);
        let got: Vec<(&str, View, &str)> = rows
            .iter()
            .map(|r| (r.label.as_str(), r.state, r.last_said.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                (
                    "queue relay",
                    View::Busy,
                    "relay up · up running=1/6 queued=1"
                ),
                (
                    "job build-1",
                    View::Busy,
                    "running: 12:00 compiling widgets"
                ),
                ("job build-2", View::Idle, "queue"),
                ("job build-0", View::Idle, "FAILED exit 2 · total 3m"),
            ]
        );
        assert!(
            rows.iter()
                .all(|r| r.machine == "runner" && r.harness == "job")
        );
        // A relay that stopped writing STATUS is down.
        // `now` was read above; a busy runner can take seconds to get here,
        // so 630 s keeps the age at 10 whole minutes either way.
        touch(&q.join("STATUS"), "up running=1/6\n", 630);
        let r = &super::rows(q, "runner", now)[0];
        assert_eq!(r.state, View::Idle);
        assert!(
            r.last_said.starts_with("relay down: STATUS 10 min old"),
            "{}",
            r.last_said
        );
    }
}
