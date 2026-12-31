//! A job queue folder as `top` rows (design 27.2): the row source for a
//! computer that runs jobs rather than sessions, such as a cloud job
//! runner fed from a queue folder on an always-on machine.
//!
//! The folder holds `STATUS` (one line the relay rewrites while it runs),
//! `queue/<job>/`, `running/<job>/` and `done/<job>/`; a job folder may
//! hold `run.log` and, once finished, `exit` (the exit code). Read with
//! `foremain top --json --queue <dir> --machine <name>`.
//!
//! Failed jobs that failed the same way show as one row (design 23.18):
//! `same failure x<N> · <the failure line> · jobs <a, b, …>`. The groups
//! are the relay's `repeats/<fingerprint>/` (`line`, `jobs`: a failure line
//! found in failed jobs with different scripts) and failed jobs whose
//! `done/<job>/failure-fingerprint` is the same.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use foremain_core::session_view::{HELD, HELD_BOUND_SECS, HELD_STALLED, Row, SAME_FAILURE, View};
use foremain_sys::fsx::mtime;

/// The relay counts as up while `STATUS` is younger than this (seconds).
pub const RELAY_FRESH_SECS: i64 = 60;
/// A finished job is sent for this long (seconds): the computer showing the
/// rows lists one that passed for 10 minutes, one that failed until a
/// session names it, and settles waits on jobs against all of them.
pub const DONE_SHOWN_SECS: i64 = 24 * 3600;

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
        waits: Vec::new(),
        holds: None,
    }
}

/// One group of failed jobs that failed the same way: its fingerprint, the
/// failure line, every job in it (oldest first, shown or not).
#[derive(Debug, Clone, PartialEq)]
struct Failure {
    fp: String,
    line: String,
    jobs: Vec<String>,
}

fn first_line(p: &Path) -> String {
    fs::read_to_string(p)
        .ok()
        .and_then(|t| t.lines().find(|l| !l.trim().is_empty()).map(str::to_owned))
        .unwrap_or_default()
        .trim()
        .to_owned()
}

/// The groups of two or more failed jobs: the relay's repeats, then jobs
/// with the same failure fingerprint.
fn failures(dir: &Path) -> Vec<Failure> {
    let mut out = Vec::new();
    let rep = dir.join("repeats");
    for fp in jobs(&rep) {
        let jobs: Vec<String> = fs::read_to_string(rep.join(&fp).join("jobs"))
            .unwrap_or_default()
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_owned)
            .collect();
        if jobs.len() >= 2 {
            out.push(Failure {
                line: first_line(&rep.join(&fp).join("line")),
                fp,
                jobs,
            });
        }
    }
    let done = dir.join("done");
    let mut by_fp: BTreeMap<String, Vec<(i64, String)>> = BTreeMap::new();
    for job in jobs(&done) {
        let fp = first_line(&done.join(&job).join("failure-fingerprint"));
        if fp.is_empty() || fp == "none" {
            continue;
        }
        let at = mtime(&done.join(&job).join("exit")).unwrap_or(0);
        by_fp.entry(fp).or_default().push((at, job));
    }
    for (fp, mut v) in by_fp {
        if v.len() >= 2 {
            v.sort();
            out.push(Failure {
                line: first_line(&done.join(&v[v.len() - 1].1).join("failure-tail")),
                fp,
                jobs: v.into_iter().map(|(_, j)| j).collect(),
            });
        }
    }
    out
}

/// A held job's row text: `held at step 3: 2 needs (probe-a, no fix named)
/// · since 12:00Z`, starting `held past 15 min` once it has been held longer
/// than [`HELD_BOUND_SECS`].
pub fn held_said(h: &foremain_core::inchworm_gate::Held, since: i64, now: i64) -> String {
    let mut needs: Vec<&str> = h.needs.iter().map(String::as_str).collect();
    needs.dedup();
    let n = h.needs.len();
    let at = foremain_core::session::rfc3339(since);
    let body = format!(
        "at step {}: {n} need{} ({}) · since {}Z",
        h.step,
        if n == 1 { "" } else { "s" },
        needs.join(", "),
        at.get(11..16).unwrap_or("")
    );
    if now - since > HELD_BOUND_SECS {
        format!("{HELD_STALLED} {body}")
    } else {
        format!("{HELD} {body}")
    }
}

/// The files directly in `dir`, sorted.
fn files(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir).map_or_else(
        |_| Vec::new(),
        |rd| {
            rd.flatten()
                .filter(|e| e.path().is_file())
                .filter_map(|e| e.file_name().to_str().map(str::to_owned))
                .collect()
        },
    );
    v.sort();
    v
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

/// Since when a queued job's folder is there: its creation, else the oldest
/// time of a file in it. The folder's own time moves with every file put
/// into it, which would begin the wait anew.
fn queued_at(created: Option<i64>, job: &Path) -> Option<i64> {
    created.filter(|t| *t > 0).or_else(|| {
        let files = files(job);
        files.iter().filter_map(|f| mtime(&job.join(f))).min()
    })
}

/// When `p` was created, where the file system keeps that.
fn created(p: &Path) -> Option<i64> {
    let t = fs::metadata(p).ok()?.created().ok()?;
    let t = t.duration_since(std::time::UNIX_EPOCH).ok()?;
    i64::try_from(t.as_secs()).ok()
}

/// The time of a job's row: a queued one's start of waiting, else the last
/// change of its log.
fn job_at(state: View, job: &Path) -> i64 {
    let queued = (state == View::Idle).then(|| queued_at(created(job), job));
    queued
        .flatten()
        .or_else(|| mtime(&job.join("run.log")))
        .or_else(|| mtime(job))
        .unwrap_or(0)
}

/// The relay's row (harness `relay`): up while `STATUS` is fresh, with
/// the line it wrote.
fn relay_row(dir: &Path, machine: &str, now: i64) -> Row {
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
    let state = if up && !line.contains("running=0") {
        View::Busy
    } else {
        View::Idle
    };
    let mut r = job_row(
        machine,
        dir,
        "relay",
        state,
        format!("{relay} · {line}"),
        at,
        true,
    );
    r.session_id = format!("{machine}-relay");
    r.label = "queue relay".into();
    r.harness = "relay".into();
    r
}

/// Every row of the queue at `dir`: the relay first (harness `relay`), then
/// running, queued and finished jobs (harness `job`).
pub fn rows(dir: &Path, machine: &str, now: i64) -> Vec<Row> {
    let mut out = vec![relay_row(dir, machine, now)];
    for (folder, kind, state) in [
        ("running", "running", View::Busy),
        ("queue", "queued", View::Idle),
    ] {
        let d = dir.join(folder);
        for job in jobs(&d) {
            let jd = d.join(&job);
            let log = jd.join("run.log");
            let at = job_at(state, &jd);
            let tail = last_line(&log);
            let what = if tail.is_empty() {
                kind.to_owned()
            } else {
                format!("{kind}: {tail}")
            };
            out.push(job_row(machine, dir, &job, state, what, at, true));
        }
    }
    // A job the inchworm check holds (`held/<name>`, design 38) shows as
    // held, in place of its queued row.
    let held = dir.join("held");
    for name in files(&held) {
        let file = held.join(&name);
        let h = foremain_core::inchworm_gate::parse_held(
            &fs::read_to_string(&file).unwrap_or_default(),
        );
        let since = foremain_core::time::parse_utc_seconds(&h.since)
            .or_else(|| mtime(&file))
            .unwrap_or(0);
        let label = format!("job {name}");
        out.retain(|r| !(r.label == label && r.last_said.starts_with("queued")));
        out.push(job_row(
            machine,
            dir,
            &name,
            View::Idle,
            held_said(&h, since, now),
            since,
            true,
        ));
    }
    let done = dir.join("done");
    let groups = failures(dir);
    // A shown failed job in a group goes into the group's one row: the group
    // with the most jobs, when it is in several.
    let group_of = |job: &str| {
        groups
            .iter()
            .filter(|g| g.jobs.iter().any(|j| j == job))
            .max_by(|a, b| a.jobs.len().cmp(&b.jobs.len()).then(b.fp.cmp(&a.fp)))
    };
    let mut grouped: BTreeMap<String, (usize, i64, Vec<String>)> = BTreeMap::new();
    for job in jobs(&done) {
        let jd = done.join(&job);
        let at = mtime(&jd.join("exit")).or_else(|| mtime(&jd)).unwrap_or(0);
        if now - at > DONE_SHOWN_SECS {
            continue;
        }
        let code = fs::read_to_string(jd.join("exit"))
            .map_or_else(|_| String::new(), |t| t.trim().to_owned());
        if !matches!(code.as_str(), "0" | "")
            && let Some(g) = group_of(&job)
        {
            let e = grouped
                .entry(g.fp.clone())
                .or_insert_with(|| (out.len(), 0, Vec::new()));
            e.1 = e.1.max(at);
            e.2.push(job);
            continue;
        }
        let tail = last_line(&jd.join("run.log"));
        let what = match code.as_str() {
            "0" => format!("finished · {tail}"),
            "" => format!("finished, no exit code · {tail}"),
            c => format!("FAILED exit {c} · {tail}"),
        };
        out.push(job_row(machine, dir, &job, View::Idle, what, at, false));
    }
    // Each group's row goes where its first shown job would have been; the
    // later ones first, so the earlier places do not move.
    let mut rows: Vec<(usize, Row)> = grouped
        .into_iter()
        .filter_map(|(fp, (pos, at, shown))| {
            let g = groups.iter().find(|g| g.fp == fp)?;
            let newest = g.jobs.iter().rev().find(|j| shown.contains(j))?;
            let what = format!(
                "{SAME_FAILURE}{} · {} · jobs {}",
                g.jobs.len(),
                g.line,
                g.jobs.join(", ")
            );
            let mut r = job_row(machine, dir, newest, View::Idle, what, at, true);
            r.session_id = format!("{machine}-failure-{fp}");
            r.label = format!("job {newest} +{}", g.jobs.len() - 1);
            Some((pos, r))
        })
        .collect();
    rows.sort_by_key(|r| std::cmp::Reverse(r.0));
    for (pos, r) in rows {
        out.insert(pos, r);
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
    fn a_queued_job_waits_since_its_folder_was_made_whatever_is_put_into_it() {
        let d = tempfile::tempdir().unwrap();
        let job = d.path().join("queue/build-1");
        let now = crate::sessions::ctx::unix_now();
        touch(&job.join("script"), "x", 0);
        // As if a file had been put into the folder an hour later.
        let later = SystemTime::now() + Duration::from_secs(3600);
        fs::File::open(&job).unwrap().set_modified(later).unwrap();
        let rows = rows(d.path(), "runner", now);
        let r = rows.iter().find(|r| r.label == "job build-1").unwrap();
        assert!((r.active - now).abs() < 60, "{} at {now}", r.active);

        // Without a creation time, the oldest file says it.
        touch(&job.join("script"), "x", 500);
        touch(&job.join("note"), "x", 20);
        let at = queued_at(None, &job).unwrap();
        assert!((now - at - 500).abs() < 60, "{at} at {now}");
        assert_eq!(queued_at(Some(7), &job), Some(7));
    }

    #[test]
    fn a_held_job_replaces_its_queued_row_and_is_stalled_past_15_minutes() {
        use foremain_core::session_view::{Group, JobKind, group_of, job_kind};
        let d = tempfile::tempdir().unwrap();
        let q = d.path();
        touch(&q.join("STATUS"), "up running=0/6 queued=2\n", 5);
        touch(&q.join("queue/measure-1/script"), "x", 60);
        touch(&q.join("queue/measure-2/script"), "x", 60);
        let now = crate::sessions::ctx::unix_now();
        let at = |ago: i64| foremain_core::session::rfc3339(now - ago);
        touch(
            &q.join("held/measure-1"),
            &format!(
                "class: measure\ncommit: abc\nstep: 3\nsince: {}\nneed: fp1 test probe-net\nneed: fp2 test \"no fix named\"\n",
                at(60)
            ),
            60,
        );
        touch(
            &q.join("held/measure-2"),
            &format!(
                "class: measure\ncommit: abc\nstep: 4\nsince: {}\nneed: fp1 test probe-net\n",
                at(1200)
            ),
            1200,
        );
        let rows = rows(q, "runner", now);
        let jobs: Vec<&Row> = rows.iter().filter(|r| r.harness == "job").collect();
        assert_eq!(jobs.len(), 2, "{jobs:?}");
        let one = jobs.iter().find(|r| r.label == "job measure-1").unwrap();
        assert!(
            one.last_said
                .starts_with("held at step 3: 2 needs (probe-net, no fix named) · since "),
            "{}",
            one.last_said
        );
        assert_eq!(
            (job_kind(one), group_of(one)),
            (JobKind::Held, Group::Waiting)
        );
        let two = jobs.iter().find(|r| r.label == "job measure-2").unwrap();
        assert!(
            two.last_said
                .starts_with("held past 15 min at step 4: 1 need (probe-net)"),
            "{}",
            two.last_said
        );
        assert_eq!(
            (job_kind(two), group_of(two)),
            (JobKind::Held, Group::Stalled)
        );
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
        touch(&q.join("done/old/exit"), "0\n", 2 * 86_400);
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
                ("job build-2", View::Idle, "queued"),
                ("job build-0", View::Idle, "FAILED exit 2 · total 3m"),
            ]
        );
        assert_eq!(rows[0].harness, "relay");
        assert!(
            rows[1..]
                .iter()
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

    #[test]
    fn failed_jobs_that_fail_the_same_way_are_one_row() {
        let d = tempfile::tempdir().unwrap();
        let q = d.path();
        touch(&q.join("STATUS"), "up running=0/6 queued=0 repeats=1\n", 5);
        // Three jobs with different scripts share a failure line (the relay's
        // repeat record); one of them is older than the window.
        for (job, ago) in [("gj-a-1", 9000), ("gj-a-2", 600), ("gj-b-1", 300)] {
            touch(
                &q.join(format!("done/{job}/run.log")),
                "test t ... FAILED\nstep: done\n",
                ago,
            );
            touch(&q.join(format!("done/{job}/exit")), "1\n", ago);
        }
        touch(
            &q.join("repeats/aad1700121de/line"),
            "test t ... FAILED\n",
            300,
        );
        touch(
            &q.join("repeats/aad1700121de/jobs"),
            "gj-a-1\ngj-a-2\ngj-b-1\n",
            300,
        );
        // Two more with the same failure fingerprint and no repeat record.
        for (job, ago) in [("x-1", 500), ("x-2", 200)] {
            touch(&q.join(format!("done/{job}/exit")), "101\n", ago);
            touch(
                &q.join(format!("done/{job}/failure-fingerprint")),
                "0123456789ab\n",
                ago,
            );
            touch(
                &q.join(format!("done/{job}/failure-tail")),
                "error: pathspec '<hex>' did not match\n",
                ago,
            );
        }
        // A failure of its own, and a job that passed.
        touch(&q.join("done/lone/run.log"), "boom\n", 100);
        touch(&q.join("done/lone/exit"), "2\n", 100);
        touch(&q.join("done/fine/exit"), "0\n", 100);
        let now = super::super::ctx::unix_now();
        let rows = rows(q, "runner", now);
        let got: Vec<(&str, &str)> = rows
            .iter()
            .skip(1)
            .map(|r| (r.label.as_str(), r.last_said.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                ("job fine", "finished · "),
                (
                    "job gj-b-1 +2",
                    "same failure x3 · test t ... FAILED · jobs gj-a-1, gj-a-2, gj-b-1"
                ),
                ("job lone", "FAILED exit 2 · boom"),
                (
                    "job x-2 +1",
                    "same failure x2 · error: pathspec '<hex>' did not match · jobs x-1, x-2"
                ),
            ]
        );
        let g = &rows[2];
        assert!(g.named, "a group row never folds");
        assert_eq!(g.session_id, "runner-failure-aad1700121de");
        // The summary's stuck list carries both groups.
        let stuck = foremain_core::session_view::repeat_failures(&rows);
        assert_eq!(stuck.len(), 2);
        assert_eq!(stuck[0].0, "runner job gj-b-1 +2");
    }
}
