//! The line for disk room (design 52.10) against the binary: grants under
//! one lock, waiting with a limit, and waiters that die or lose their reader.

#![cfg(target_os = "linux")]

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

use common::{Fx, Ran};
use serde_json::Value;

fn world(config: &str) -> (Fx, PathBuf) {
    let fx = Fx::new();
    set(&fx, config);
    let at = fs::canonicalize(fx.p("jobs")).unwrap_or_else(|_| {
        fs::create_dir_all(fx.p("jobs")).unwrap();
        fs::canonicalize(fx.p("jobs")).unwrap()
    });
    (fx, at)
}

fn set(fx: &Fx, config: &str) {
    let p = fx.config.join("foremain/config.yaml");
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, config).unwrap();
}

fn args<'a>(name: &'a str, gib: &'a str, more: &[&'a str]) -> Vec<&'a str> {
    let mut a = vec![
        "room", "take", name, "--gib", gib, "--until", "keep", "--why", "a test",
    ];
    a.extend(more);
    a
}

fn take(fx: &Fx, at: &Path, name: &str, gib: &str, more: &[&str]) -> Ran {
    fx.run(at, &args(name, gib, more))
}

fn room(fx: &Fx) -> PathBuf {
    fx.state.join("foremain/room")
}

fn line(fx: &Fx) -> Vec<Value> {
    match fs::read_to_string(room(fx).join("line.json")) {
        Ok(t) => {
            let v: Value = serde_json::from_str(&t).unwrap();
            assert_eq!(v["schema"], "room-line.v1");
            v["entries"].as_array().unwrap().clone()
        }
        Err(_) => Vec::new(),
    }
}

fn leases(fx: &Fx) -> Vec<Value> {
    let Ok(d) = fs::read_dir(room(fx).join("leases")) else {
        return Vec::new();
    };
    d.map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .map(|p| serde_json::from_str(&fs::read_to_string(p).unwrap()).unwrap())
        .collect()
}

/// Wait until `f` holds, for at most `secs`.
fn until(secs: u64, mut f: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < end {
        if f() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

fn waiter(fx: &Fx, at: &Path, name: &str, more: &[&str]) -> Child {
    fx.command(at, &args(name, "1", more))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

/// GiB free where the jobs go, rounded down.
fn free_gib(at: &Path) -> u64 {
    let s = rustix::fs::statvfs(at).unwrap();
    s.f_bavail * s.f_frsize / (1 << 30)
}

/// GiB a user can ever have on the file system where the jobs go, rounded
/// down.
fn size_gib(at: &Path) -> u64 {
    let s = rustix::fs::statvfs(at).unwrap();
    (s.f_blocks - (s.f_bfree - s.f_bavail)) * s.f_frsize / (1 << 30)
}

/// A world where a need of 1 GiB can be met by this file system but not
/// now: the floor leaves 2 GiB of all there is, and less than that of what
/// is free.
fn without_room() -> (Fx, PathBuf) {
    let (fx, at) = world("");
    let size = size_gib(&at);
    assert!(free_gib(&at) + 3 < size, "this test needs a disk in use");
    set(&fx, &format!("fleet: {{min_disk_gib: {}}}\n", size - 2));
    (fx, at)
}

#[test]
fn without_gib_a_job_is_promised_ten_and_the_lease_says_what_it_holds() {
    let (fx, at) = world("fleet: {min_disk_gib: 0}\n");
    let out = fx.run(
        &at,
        &[
            "room",
            "take",
            "j",
            "--until",
            "keep",
            "--why",
            "a test",
            "--content",
            "remake",
            "--node",
            "book/build-3",
        ],
    );
    assert_eq!(out.code, Some(0), "{}", out.all());
    let l = &leases(&fx)[0];
    assert_eq!(l["gib"], 10);
    assert_eq!(l["content"], "remake");
    assert_eq!(l["node"], "book/build-3");
    assert_eq!(line(&fx), Vec::<Value>::new());
    let bad = take(&fx, &at, "k", "1", &["--node", "no-graph"]);
    assert_ne!(bad.code, Some(0));
}

#[test]
fn a_need_over_all_this_disk_can_give_is_refused_at_once_even_with_wait() {
    let (fx, at) = world("fleet: {min_disk_gib: 0}\n");
    let over = (size_gib(&at) + 1).to_string();
    let out = take(&fx, &at, "j", &over, &["--wait"]);
    assert_eq!(out.code, Some(1), "{}", out.all());
    assert!(out.err.contains("can never be granted"), "{}", out.all());
    let most = format!("ask for at most {} GiB", size_gib(&at));
    assert!(out.err.contains(&most), "{}", out.all());
    assert!(!at.join("j").exists());
    assert_eq!(line(&fx), Vec::<Value>::new());
}

#[test]
fn with_no_room_a_take_is_refused_and_leaves_nothing() {
    let (fx, at) = without_room();
    let out = take(&fx, &at, "j", "1", &[]);
    assert_eq!(out.code, Some(1), "{}", out.all());
    assert!(out.err.contains("no room for j now"), "{}", out.all());
    assert!(out.err.contains("--wait"), "{}", out.all());
    assert!(!at.join("j").exists());
    assert_eq!(leases(&fx), Vec::<Value>::new());
    assert_eq!(line(&fx), Vec::<Value>::new());
}

#[test]
fn a_wait_ends_with_exit_3_when_its_limit_comes_first() {
    let (fx, at) = without_room();
    let started = Instant::now();
    let out = take(&fx, &at, "j", "1", &["--wait", "3s"]);
    assert_eq!(out.code, Some(3), "{}", out.all());
    assert!(started.elapsed() >= Duration::from_secs(3));
    assert!(out.err.contains("j waits, 1 in line"), "{}", out.all());
    assert!(out.err.contains("within the limit"), "{}", out.all());
    assert!(!at.join("j").exists());
    assert_eq!(line(&fx), Vec::<Value>::new());
}

#[test]
fn a_waiter_is_granted_once_there_is_room() {
    let (fx, at) = without_room();
    let mut w = waiter(&fx, &at, "j", &["--wait"]);
    assert!(until(10, || line(&fx).len() == 1), "it stands in line");
    let e = &line(&fx)[0];
    assert_eq!(e["id"], "j");
    assert_eq!(e["process"]["pid"], w.id());
    assert!(e["why"].as_str().unwrap().contains("needs"), "{e}");
    set(&fx, "fleet: {min_disk_gib: 0}\n");
    let done = w.wait().unwrap();
    assert_eq!(done.code(), Some(0));
    assert!(at.join("j").is_dir());
    assert_eq!(leases(&fx).len(), 1);
    assert_eq!(line(&fx), Vec::<Value>::new());
}

#[test]
fn a_killed_waiter_leaves_the_line() {
    let (fx, at) = without_room();
    let mut w = waiter(&fx, &at, "dead", &["--wait"]);
    assert!(until(10, || line(&fx).len() == 1));
    w.kill().unwrap();
    w.wait().unwrap();
    assert_eq!(line(&fx).len(), 1, "nobody has looked since");
    set(&fx, "fleet: {min_disk_gib: 0}\n");
    let out = take(&fx, &at, "next", "1", &[]);
    assert_eq!(out.code, Some(0), "{}", out.all());
    assert!(line(&fx).is_empty(), "{:?}", line(&fx));
    assert!(!at.join("dead").exists());
}

#[test]
fn a_waiter_whose_output_closes_leaves_the_line() {
    let (fx, at) = without_room();
    let mut w = waiter(&fx, &at, "j", &["--wait"]);
    assert!(until(10, || line(&fx).len() == 1));
    drop(w.stdout.take());
    assert!(until(10, || w.try_wait().unwrap().is_some()), "it ends");
    assert_eq!(w.wait().unwrap().code(), Some(1));
    assert_eq!(line(&fx), Vec::<Value>::new());
}

#[test]
fn waiters_killed_at_any_moment_leave_nothing_that_stops_the_next() {
    let (fx, at) = without_room();
    for i in 0..12u64 {
        let mut w = waiter(&fx, &at, &format!("k{i}"), &["--wait"]);
        std::thread::sleep(Duration::from_millis(7 * i));
        let _ = w.kill();
        w.wait().unwrap();
    }
    set(&fx, "fleet: {min_disk_gib: 0}\n");
    let out = take(&fx, &at, "next", "1", &[]);
    assert_eq!(out.code, Some(0), "{}", out.all());
    assert!(line(&fx).is_empty(), "{:?}", line(&fx));
    let left: Vec<_> = fs::read_dir(room(&fx).join("leases"))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| Path::new(n).extension().is_some_and(|x| x == "json"))
        .collect();
    assert!(left.contains(&"next.json".to_owned()), "{left:?}");
}

#[test]
fn a_hundred_at_once_are_never_promised_more_than_there_is() {
    let (fx, at) = world("");
    // Leave about 30 GiB to promise, whatever this disk has free.
    let floor = free_gib(&at).saturating_sub(30);
    set(&fx, &format!("fleet: {{min_disk_gib: {floor}}}\n"));
    let room_gib = free_gib(&at).saturating_sub(floor);
    let all: Vec<Child> = (0..100)
        .map(|i| {
            fx.command(&at, &args(&format!("p{i:03}"), "1", &[]))
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap()
        })
        .collect();
    let granted = all
        .into_iter()
        .map(|mut c| c.wait().unwrap().code())
        .filter(|c| *c == Some(0))
        .count() as u64;
    let promised: u64 = leases(&fx).iter().map(|l| l["gib"].as_u64().unwrap()).sum();
    assert_eq!(promised, granted);
    assert!(
        granted <= room_gib + 1,
        "{granted} GiB promised of {room_gib}"
    );
    assert!(
        granted + 2 >= room_gib.min(100),
        "{granted} of {room_gib}: the room was handed out"
    );
    assert_eq!(line(&fx), Vec::<Value>::new());
}

#[test]
fn a_killed_jobs_promise_ends() {
    let (fx, at) = world("");
    let floor = free_gib(&at).saturating_sub(15);
    set(&fx, &format!("fleet: {{min_disk_gib: {floor}}}\n"));
    let me = env!("CARGO_BIN_EXE_foremain");
    // A job that takes 10 GiB until it exits, then goes on.
    let script = format!(
        "'{me}' room take big --gib 10 --until job --why 'a test job' >/dev/null 2>&1; exec sleep 60"
    );
    let mut job = fx.shell(&at, &script).spawn().unwrap();
    assert!(
        until(10, || at.join("big").is_dir()),
        "the job took its room"
    );
    let other = take(&fx, &at, "other", "10", &[]);
    assert_eq!(other.code, Some(1), "promised twice: {}", other.all());
    job.kill().unwrap();
    job.wait().unwrap();
    let other = take(&fx, &at, "other", "10", &[]);
    assert_eq!(other.code, Some(0), "{}", other.all());
}

#[test]
fn foremain_waits_shows_who_waits_in_line_for_room() {
    let (fx, at) = without_room();
    let mut w = waiter(&fx, &at, "j", &["--wait"]);
    assert!(until(10, || line(&fx).len() == 1));
    let out = fx.run(&at, &["waits", "--format", "json"]);
    let _ = w.kill();
    w.wait().unwrap();
    assert_eq!(out.code, Some(0), "{}", out.all());
    let v: Value = serde_json::from_str(&out.out).unwrap();
    let all = v.to_string();
    let rows: Vec<&Value> = v["waits"].as_array().map_or_else(Vec::new, |a| {
        a.iter().filter(|w| w["kind"] == "room").collect()
    });
    assert_eq!(rows.len(), 1, "{all}");
    let on = rows[0]["on"].as_str().unwrap();
    assert!(on.contains("asks 1.0 GiB of disk"), "{on}");
    assert!(!on.contains("expected"), "{on}");
    assert_eq!(rows[0]["who"], "j", "{all}");
}

#[test]
fn the_process_that_runs_the_work_adopts_a_starting_lease() {
    let (fx, at) = world("fleet: {min_disk_gib: 0}\n");
    let bin = env!("CARGO_BIN_EXE_foremain");
    let taken = fx.run(
        &at,
        &[
            "room",
            "take",
            "j",
            "--gib",
            "1",
            "--starting",
            "--why",
            "a test",
        ],
    );
    assert_eq!(taken.code, Some(0), "{}", taken.all());
    assert!(leases(&fx)[0].get("starting").is_some());
    // A shell adopts it and prints its own pid.
    let out = fx
        .shell(&at, &format!("'{bin}' room adopt j && echo $$"))
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let pid: i64 = String::from_utf8_lossy(&out.stdout).trim().parse().unwrap();
    let l = &leases(&fx)[0];
    assert_eq!(l["until"]["kind"], "job", "{l}");
    assert_eq!(l["until"]["pid"], pid, "{l}");
    assert!(l.get("starting").is_none(), "{l}");
    // Once adopted, no other process takes it over.
    let again = fx.run(&at, &["room", "adopt", "j"]);
    assert_eq!(again.code, Some(1), "{}", again.all());
    assert!(
        again.err.contains("does not wait for its work to start"),
        "{}",
        again.all()
    );
    let none = fx.run(&at, &["room", "adopt", "nobody"]);
    assert_eq!(none.code, Some(1), "{}", none.all());
    assert!(none.err.contains("no lease nobody"), "{}", none.all());
}
