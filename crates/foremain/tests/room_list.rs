//! `foremain room list` (design 52.7) against the binary: who holds each
//! folder, links not followed, what was not counted named, nothing changed.

mod common;

use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};

use common::Fx;
use serde_json::{Value, json};

const MIB: usize = 1 << 20;

fn fill(dir: &Path, mib: usize) {
    fs::create_dir_all(dir).unwrap();
    // Not zeros: a file system may store those without blocks.
    let data: Vec<u8> = (0..=250).cycle().take(mib * MIB).collect();
    let f = fs::File::create(dir.join("data")).unwrap();
    std::io::Write::write_all(&mut &f, &data).unwrap();
    f.sync_all().unwrap();
}

/// A root with a plain folder, a leased one two levels down and a link out,
/// and the folder of the lease files.
fn world(fx: &Fx) -> (PathBuf, PathBuf) {
    let root = fx.p("room-root");
    fill(&root.join("plain"), 1);
    fill(&root.join("jobs/tests-7/deep"), 3);
    fill(&root.join("jobs/other"), 1);
    fill(&fx.p("outside"), 8);
    symlink(fx.p("outside"), root.join("plain/out")).unwrap();
    let root = fs::canonicalize(root).unwrap();
    let folder = root.join("jobs/tests-7");
    let m = fs::metadata(&folder).unwrap();
    let leases = fx.p("st/foremain/room/leases");
    fs::create_dir_all(&leases).unwrap();
    let lease = json!({
        "schema": "room-lease.v1", "id": "tests-7",
        "owner": { "kind": "job", "name": "tests" },
        "path": folder, "device": MetadataExt::dev(&m), "inode": m.ino(), "uid": m.uid(),
        "gib": 4, "taken_at": 1_000_000_000, "until": { "kind": "days", "days": 1 },
        "why": "a test checkout",
    });
    fs::write(leases.join("tests-7.json"), lease.to_string()).unwrap();
    (root, leases)
}

fn list(fx: &Fx, root: &Path, more: &[&str]) -> Value {
    let state = fx.p("st");
    let mut args = vec!["room", "list", "--json", "--root", root.to_str().unwrap()];
    args.extend(more);
    let out = fx.run_env(root, &args, &[("XDG_STATE_HOME", state.to_str().unwrap())]);
    assert_eq!(out.code, Some(0), "{}", out.all());
    serde_json::from_str(&out.out).unwrap()
}

fn row<'a>(v: &'a Value, root: &Path, rel: &str) -> &'a Value {
    let want = root.join(rel);
    v["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["path"] == want.to_str().unwrap())
        .unwrap_or_else(|| panic!("{rel}: {v}"))
}

fn mib(r: &Value) -> u64 {
    r["bytes"].as_u64().unwrap() >> 20
}

#[test]
fn a_leased_folder_has_its_own_row_and_owner() {
    let fx = Fx::new();
    let (root, _) = world(&fx);
    let v = list(&fx, &root, &[]);
    let held = row(&v, &root, "jobs/tests-7");
    assert_eq!(held["lease"]["owner"]["name"], "tests");
    assert_eq!(mib(held), 3);
    // The folder around it does not count it again, and a link adds nothing.
    let jobs = row(&v, &root, "jobs");
    assert_eq!((mib(jobs), &jobs["lease"]), (1, &Value::Null));
    assert_eq!(mib(row(&v, &root, "plain")), 1);
    assert_eq!(v["rows"][0]["path"], held["path"], "largest first");
    assert_eq!(v["not_counted"]["unfinished_folders"], 0);
    // From inside, the folder is still the lease's.
    let v = list(&fx, &root.join("jobs/tests-7"), &[]);
    let deep = row(&v, &root, "jobs/tests-7/deep");
    assert_eq!(deep["lease"]["id"], "tests-7");
}

#[test]
fn a_half_written_or_foreign_lease_names_no_owner() {
    let fx = Fx::new();
    let (root, leases) = world(&fx);
    let file = leases.join("tests-7.json");
    let whole = fs::read_to_string(&file).unwrap();
    fs::write(&file, &whole[..whole.len() / 2]).unwrap();
    let v = list(&fx, &root, &["--depth", "2"]);
    assert_eq!(row(&v, &root, "jobs/tests-7")["lease"], Value::Null);
    assert_eq!(v["unread_leases"].as_array().unwrap().len(), 1);
    // A folder made anew at the leased path is not the leased one.
    let mut l: Value = serde_json::from_str(&whole).unwrap();
    l["inode"] = json!(1);
    fs::write(&file, l.to_string()).unwrap();
    let v = list(&fx, &root, &["--depth", "2"]);
    assert_eq!(row(&v, &root, "jobs/tests-7")["lease"], Value::Null);
}

#[test]
fn a_file_with_two_names_counts_once() {
    let fx = Fx::new();
    let (root, _) = world(&fx);
    fs::hard_link(root.join("plain/data"), root.join("jobs/other/same")).unwrap();
    let v = list(&fx, &root, &[]);
    assert_eq!(v["counted_bytes"].as_u64().unwrap() >> 20, 5, "{v}");
}

#[test]
fn what_cannot_be_read_is_named() {
    if common::is_root() {
        return;
    }
    let fx = Fx::new();
    let (root, _) = world(&fx);
    let shut = root.join("plain/shut");
    fs::create_dir(&shut).unwrap();
    fs::set_permissions(&shut, fs::Permissions::from_mode(0o000)).unwrap();
    let v = list(&fx, &root, &[]);
    let out = fx.run(&root, &["room", "list", "--root", "."]);
    fs::set_permissions(&shut, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(v["not_counted"]["unreadable_folders"], 1);
    assert_eq!(row(&v, &root, "plain")["at_least"], true);
    assert!(
        out.out.contains("not counted: 1 folder(s)"),
        "{}",
        out.all()
    );
    assert!(out.out.contains("at least"), "{}", out.all());
    assert!(out.out.contains("no lease"), "{}", out.all());
}

#[test]
fn a_root_that_is_not_there_is_refused() {
    let fx = Fx::new();
    let out = fx.run(&fx.p(""), &["room", "list", "--root", "nowhere"]);
    assert_eq!(out.code, Some(1), "{}", out.all());
    assert!(out.err.contains("cannot look in"), "{}", out.all());
}
