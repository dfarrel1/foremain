//! `foremain room plan` (design 53.6): the planned free room of this
//! machine, in shadow mode.

mod common;

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use common::Fx;
use serde_json::{Value, json};

fn config(fx: &Fx, text: &str) {
    let p = fx.config.join("foremain/config.yaml");
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
}

/// A lease of `folder` that serves `node`, promising 3 GiB.
fn lease(fx: &Fx, id: &str, folder: &Path, node: &str) {
    let leases = fx.state.join("foremain/room/leases");
    fs::create_dir_all(&leases).unwrap();
    let meta = fs::metadata(folder).unwrap();
    let l = json!({
        "schema": "room-lease.v1", "id": id,
        "owner": { "kind": "job", "name": id },
        "path": folder, "device": MetadataExt::dev(&meta), "inode": meta.ino(), "uid": meta.uid(),
        "gib": 3, "taken_at": 1_000_000_000, "until": {"kind": "keep"}, "why": "a test",
        "content": "remake", "node": node,
    });
    fs::write(leases.join(format!("{id}.json")), l.to_string()).unwrap();
}

/// A home with a leased folder that serves node `site/build` of a graph
/// in `dag.graphs`, whose kind states what a run takes, and one node no
/// lease serves.
fn machine() -> Fx {
    let fx = Fx::new();
    let work = fx.home.join("work/build");
    fs::create_dir_all(&work).unwrap();
    fs::write(work.join("out"), "x".repeat(50_000)).unwrap();
    lease(&fx, "build-1", &work, "site/build");
    let graph = fx.p("site.yaml");
    fs::write(
        &graph,
        "schema_version: 1
program: site
kinds:
  compile:
    prior: {median: 1h, p90: 2h}
    takes: {disk: {median: 2, p90: 3, stays: 1, cleanup: {median: 30m, p90: 1h}}}
nodes:
  - {id: build, owner: unassigned, expect: 1h, kind: compile, done: {kind: pr_merged, pr: 'acme/app#7'}}
  - {id: docs, owner: unassigned, expect: 1h, depends_on: [build], done: {kind: pr_merged, pr: 'acme/app#8'}}
",
    )
    .unwrap();
    config(
        &fx,
        &format!(
            "dag: {{graphs: [{}]}}\nfleet: {{min_disk_gib: 1}}\n",
            graph.display()
        ),
    );
    fx
}

#[test]
fn room_plan_prints_a_line_for_disk_and_memory_and_writes_nothing() {
    let fx = machine();
    let out = fx.run_env(&fx.root, &["room", "plan"], &[]);
    assert_eq!(out.code, Some(0), "{}", out.all());
    let lines: Vec<&str> = out.out.lines().collect();
    assert_eq!(lines.len(), 2, "{}", out.all());
    let host = lines[0].split_whitespace().next().unwrap();
    for (l, what) in lines
        .iter()
        .zip(["disk", "memory"])
        .chain(lines.iter().rev().zip(["disk", "memory"]))
    {
        if l.contains(&format!("  {what} ")) {
            assert!(l.starts_with(&format!("{host}  {what} ")), "{l}");
            assert!(l.contains(" GiB free, "), "{l}");
        }
    }
    assert!(out.out.contains("  disk "), "{}", out.all());
    // The node a lease here serves is drawn from its graph's forecast; on
    // memory it states nothing, and no lease holds memory for it.
    let disk = lines.iter().find(|l| l.contains("  disk ")).unwrap();
    assert!(!disk.contains("not counted"), "{disk}");
    let memory = lines.iter().find(|l| l.contains("  memory ")).unwrap();
    assert!(memory.ends_with("; 1 node not counted"), "{memory}");
    assert!(out.out.contains("  memory "), "{}", out.all());
    assert!(!fx.state.join("foremain/room/readings.jsonl").exists());
    assert!(!fx.state.join("foremain/room/plan.jsonl").exists());
    // The nodes, planned and measured, and other use, on this machine only.
    let out = fx.run_env(&fx.root, &["room", "plan", "--machine", host], &[]);
    assert_eq!(out.code, Some(0), "{}", out.all());
    assert!(
        out.out
            .contains("  lease build-1: holds 0.0 GiB, may take 3.0 more, for site/build"),
        "{}",
        out.all()
    );
    assert!(
        out.out
            .contains("  node site/build: planned peak 2.0 GiB, holds 0.0 GiB"),
        "{}",
        out.all()
    );
    assert!(
        !out.out.contains("site/docs"),
        "no lease serves it here: {}",
        out.all()
    );
    assert!(out.out.contains("  other use: "), "{}", out.all());
    let out = fx.run_env(&fx.root, &["room", "plan", "--machine", "elsewhere"], &[]);
    assert_eq!(out.code, Some(1), "{}", out.all());
    assert!(
        out.err.contains("elsewhere is not planned here"),
        "{}",
        out.all()
    );
}

#[test]
fn a_recorded_pass_keeps_its_reading_and_logs_each_curve_once() {
    let fx = machine();
    let out = fx.run_env(&fx.root, &["room", "plan", "--record"], &[]);
    assert_eq!(out.code, Some(0), "{}", out.all());
    let room = fx.state.join("foremain/room");
    let reads = fs::read_to_string(room.join("readings.jsonl")).unwrap();
    let read: Value = serde_json::from_str(reads.lines().next().unwrap()).unwrap();
    assert!(read["disk"].as_f64().unwrap() > 0.0, "{read}");
    assert!(
        read["leases"]["build-1"]["gib"].as_f64().is_some(),
        "{read}"
    );
    let log = fs::read_to_string(room.join("plan.jsonl")).unwrap();
    let kinds: Vec<Value> = log
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .collect();
    assert_eq!(kinds.len(), 2, "{log}");
    assert_eq!(
        (&kinds[0]["what"], &kinds[0]["resource"]),
        (&json!("curve"), &json!("disk"))
    );
    assert_eq!(kinds[0]["curve"]["points"].as_array().unwrap().len(), 289);
    assert_eq!(kinds[1]["resource"], "memory");
    // A minute has not gone: nothing is read or logged again.
    let again = fx.run_env(&fx.root, &["room", "plan", "--record"], &[]);
    assert_eq!(again.code, Some(0), "{}", again.all());
    assert!(
        again.out.contains("read less than a minute ago"),
        "{}",
        again.all()
    );
    assert_eq!(
        fs::read_to_string(room.join("readings.jsonl")).unwrap(),
        reads
    );
    assert_eq!(fs::read_to_string(room.join("plan.jsonl")).unwrap(), log);
    // The files are the user's alone.
    for f in ["readings.jsonl", "plan.jsonl", "plan.lock"] {
        let mode = fs::metadata(room.join(f)).unwrap().mode() & 0o777;
        assert_eq!(mode, 0o600, "{f}");
    }
    // --json prints the curves in force.
    let out = fx.run_env(&fx.root, &["room", "plan", "--json"], &[]);
    let out: Value = serde_json::from_str(&out.out).unwrap();
    assert_eq!(out["schema_version"], 1);
    let curves = out["curves"].as_array().unwrap();
    assert_eq!(curves.len(), 2, "{out}");
    assert_eq!(curves[0]["floor"], 1.0);
}
