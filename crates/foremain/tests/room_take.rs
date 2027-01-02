//! `foremain room take` (design 52.1) against the binary: the folder and its
//! lease, and every refusal that leaves neither behind.

#![cfg(target_os = "linux")]

mod common;

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use common::{Fx, Ran};
use serde_json::Value;

/// The fixture and a folder to take room in.
fn world() -> (Fx, PathBuf) {
    let fx = Fx::new();
    // Whatever this disk has free, the floor leaves room for the tests.
    let config = fx.config.join("foremain/config.yaml");
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    fs::write(config, "fleet: {min_disk_gib: 0}\n").unwrap();
    let at = fx.p("jobs");
    fs::create_dir_all(&at).unwrap();
    let at = fs::canonicalize(at).unwrap();
    (fx, at)
}

fn take(fx: &Fx, at: &Path, name: &str, until: &str) -> Ran {
    let state = fx.p("st");
    fx.run_env(
        at,
        &[
            "room",
            "take",
            name,
            "--gib",
            "3",
            "--until",
            until,
            "--why",
            "a test run",
        ],
        &[
            ("XDG_STATE_HOME", state.to_str().unwrap()),
            ("USER", "tester"),
        ],
    )
}

fn lease(fx: &Fx, name: &str) -> Value {
    let p = fx.p("st/foremain/room/leases").join(format!("{name}.json"));
    serde_json::from_str(&fs::read_to_string(p).unwrap()).unwrap()
}

#[test]
fn a_take_makes_the_folder_and_its_lease() {
    let (fx, at) = world();
    let out = take(&fx, &at, "tests-7", "days:2");
    assert_eq!(out.code, Some(0), "{}", out.all());
    let folder = at.join("tests-7");
    assert_eq!(out.out.trim(), folder.to_str().unwrap());
    let (l, m) = (lease(&fx, "tests-7"), fs::metadata(&folder).unwrap());
    assert_eq!(l["schema"], "room-lease.v1");
    assert_eq!(l["path"], folder.to_str().unwrap());
    assert_eq!(l["device"], MetadataExt::dev(&m));
    assert_eq!(l["inode"], m.ino());
    assert_eq!(l["gib"], 3);
    assert_eq!(l["until"]["days"], 2);
    assert_eq!(l["owner"]["kind"], "person");
    assert_eq!(l["owner"]["name"], "tester");
    let left = fs::read_dir(fx.p("st/foremain/room/leases")).unwrap();
    assert_eq!(left.count(), 1, "no temporary file stays");
    // The ask is noted for the early warning.
    let asks = fs::read_to_string(fx.p("st/foremain/room/asks")).unwrap();
    assert_eq!(asks.trim(), format!("{} 3", l["taken_at"]));
}

#[test]
fn a_job_lease_names_the_calling_process() {
    let (fx, at) = world();
    let out = take(&fx, &at, "job-1", "job");
    assert_eq!(out.code, Some(0), "{}", out.all());
    let l = lease(&fx, "job-1");
    assert_eq!(l["until"]["pid"], std::process::id());
    assert!(l["until"]["start"].as_u64().unwrap() > 0);
    assert_eq!(l["owner"]["kind"], "job");
}

#[test]
fn a_branch_lease_records_where_the_branch_points() {
    let (fx, at) = world();
    let g = |args: &[&str]| fx.git(&at, args);
    g(&["init", "-q", "-b", "main"]);
    g(&["commit", "-q", "--allow-empty", "-m", "one"]);
    let on_trunk = take(&fx, &at, "t", "branch-merged");
    assert_ne!(on_trunk.code, Some(0));
    assert!(on_trunk.all().contains("trunk"), "{}", on_trunk.all());
    assert!(!at.join("t").exists());
    g(&["checkout", "-q", "-b", "feat/x"]);
    let out = take(&fx, &at, "t", "branch-merged");
    assert_eq!(out.code, Some(0), "{}", out.all());
    let u = &lease(&fx, "t")["until"];
    assert_eq!(u["branch"], "feat/x");
    assert_eq!(u["repo"], at.to_str().unwrap());
    assert_eq!(u["tip"], g(&["rev-parse", "HEAD"]).trim());
    assert_eq!(u["own_commit"], false);
    g(&["commit", "-q", "--allow-empty", "-m", "two"]);
    assert_eq!(take(&fx, &at, "u", "branch-merged").code, Some(0));
    assert_eq!(lease(&fx, "u")["until"]["own_commit"], true);
}

#[test]
fn a_refused_take_leaves_nothing_behind() {
    let (fx, at) = world();
    fs::create_dir(at.join("there")).unwrap();
    for (name, until) in [
        ("../up", "keep"),
        ("a/b", "keep"),
        ("x", "days:0"),
        ("x", "later"),
        ("x", "branch-merged"),
        ("there", "keep"),
    ] {
        let out = take(&fx, &at, name, until);
        assert_ne!(out.code, Some(0), "{name} {until}: {}", out.all());
    }
    assert_eq!(fs::read_dir(&at).unwrap().count(), 1);
    assert!(!fx.p("st/foremain/room/leases").exists());
}

#[test]
fn a_name_is_leased_once() {
    let (fx, at) = world();
    assert_eq!(take(&fx, &at, "one", "keep").code, Some(0));
    let before = lease(&fx, "one");
    let other = at.join("one");
    let again = take(&fx, &other, "one", "keep");
    assert_ne!(again.code, Some(0));
    assert!(!other.join("one").exists());
    assert_eq!(lease(&fx, "one"), before);
}
