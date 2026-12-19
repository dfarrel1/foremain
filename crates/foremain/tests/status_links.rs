//! The effort board's links to and from the work graph, the zombie hunter,
//! hunger and placement (design 50.5), end to end in a hermetic home: every
//! link an effort has is also in the linked command, and commands print what
//! they printed before when no efforts file is configured.

#![cfg(unix)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;

struct Home {
    _dir: tempfile::TempDir,
    root: PathBuf,
}

fn put(p: &Path, text: &str) {
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

impl Home {
    /// A lane `pump-lane` whose loop died and left its lock, a
    /// work graph with one node it owns and one ready node, and a placement.
    fn new() -> Home {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let h = Home { _dir: dir, root };
        let state = h.root.join("state/foremain");
        fs::create_dir_all(h.root.join("app")).unwrap();
        h.git(&["init", "-q", "-b", "main", "app"]);
        h.git(&["init", "-q", "--bare", "-b", "main", "fleet.git"]);
        put(
            &h.root.join("config/agent-bus/config.yaml"),
            "party: p1\nmachine: m1\n",
        );
        put(
            &h.root.join("efforts.tsv"),
            "PUMP\tpump-lane\topen\tReplace the pump\t\n\
             valve\tvalve-lane\topen\tFix the valve\t\n\
             PAINT\tpaint-lane\topen\tPaint it\t\n",
        );
        put(
            &h.root.join("plant.yaml"),
            &format!(
                "schema_version: 1
program: plant
title: the plant runs
goal: pump
lanes: {{pump-lane: [\"session:gone-1\"]}}
escalate_to: self
repo: https://github.com/acme/app
nodes:
  - id: valve
    title: the valve is fixed
    owner: unassigned
    done: {{kind: tag_exists, repo: {repo}, tag: v1}}
  - id: pump
    title: the pump is replaced
    owner: lane:pump-lane
    depends_on: [valve]
    done: {{kind: tag_exists, repo: {repo}, tag: v2}}
",
                repo = h.root.join("app").display()
            ),
        );
        h.config(true);
        let root = h.root.display().to_string();
        h.ok(&[
            "sessions",
            "ledger",
            "record",
            "--session",
            "gone-1",
            "--cwd",
            &root,
            "--brief",
            "briefs/pump-lane.md",
        ]);
        // No process has this pid: it is above Linux's largest `pid_max`.
        put(&h.lock(), "4194305 1000\n");
        put(
            &state.join("fleet/registers/placements/m1.jsonl"),
            &format!(
                "{{\"schema_version\":1,\"at\":{},\"lane\":\"pump-lane\",\"target\":\"m1\",\"generation\":1,\"by\":\"m1\",\"headroom\":0.4}}\n",
                now() - 120
            ),
        );
        h.ok(&["dag", "reconcile", "--once", &h.graph()]);
        h
    }

    /// A lock the lane's loop left behind.
    fn lock(&self) -> PathBuf {
        self.root.join(".foremain/loops/pump-lane.lock")
    }

    fn graph(&self) -> String {
        self.root.join("plant.yaml").display().to_string()
    }

    fn config(&self, efforts: bool) {
        let r = self.root.display();
        let status = if efforts {
            format!("status:\n  efforts: {r}/efforts.tsv\n")
        } else {
            String::new()
        };
        put(
            &self.root.join("config/foremain/config.yaml"),
            &format!("dag:\n  graphs: [{r}/plant.yaml]\nfleet:\n  repo: {r}/fleet.git\n{status}"),
        );
    }

    fn cmd(&self, program: &str) -> Command {
        let mut c = Command::new(program);
        c.env_clear()
            .env("HOME", &self.root)
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("TMUX_TMPDIR", &self.root)
            .env("XDG_STATE_HOME", self.root.join("state"))
            .env("XDG_CONFIG_HOME", self.root.join("config"))
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .current_dir(&self.root)
            .stdin(Stdio::null());
        c
    }

    fn git(&self, args: &[&str]) {
        let o = self.cmd("git").args(args).output().unwrap();
        assert!(o.status.success(), "git {args:?}: {o:?}");
    }

    fn ok(&self, args: &[&str]) -> String {
        let o = self
            .cmd(env!("CARGO_BIN_EXE_foremain"))
            .args(args)
            .output()
            .unwrap();
        assert!(
            o.status.success(),
            "foremain {args:?}: {}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8_lossy(&o.stdout).into_owned()
    }

    fn json(&self, args: &[&str]) -> Value {
        serde_json::from_str(&self.ok(args)).unwrap()
    }
}

/// Each `(effort, service, item)` the board links.
fn links(board: &Value) -> Vec<(String, String, String)> {
    let s = |v: &Value| v.as_str().unwrap().to_owned();
    let mut out = Vec::new();
    for g in board["groups"].as_array().unwrap() {
        for e in g["entries"].as_array().unwrap() {
            for r in e["rows"].as_array().unwrap() {
                for l in r["links"].as_array().into_iter().flatten() {
                    out.push((s(&r["row"]["id"]), s(&l["service"]), s(&l["item"])));
                }
            }
        }
    }
    out.sort();
    out
}

#[test]
fn every_link_of_the_board_is_in_the_command_it_names() {
    let h = Home::new();
    let lock = h.lock().display().to_string();
    let board = h.json(&["status", "efforts", "--links", "--json"]);
    assert_eq!(
        links(&board),
        [
            ("PUMP", "placement", "pump-lane"),
            ("PUMP", "work graph", "plant/pump"),
            ("PUMP", "zombie hunter", lock.as_str()),
            ("valve", "hunger", "plant/valve"),
            ("valve", "work graph", "plant/valve"),
        ]
        .map(|(a, b, c)| (a.to_owned(), b.to_owned(), c.to_owned())),
        "{board:#}"
    );
    let graph = h.graph();
    for (args, item, effort) in [
        (
            vec!["dag", "status", "--json", &graph],
            "plant/pump",
            "PUMP",
        ),
        (
            vec!["dag", "status", "--json", &graph],
            "plant/valve",
            "valve",
        ),
        (vec!["hunt", "--json"], &lock, "PUMP"),
        (vec!["hunger", "--json"], "plant/valve", "valve"),
        (vec!["hunger", "--json"], "pump-lane", "PUMP"),
        (
            vec!["lane", "place", "pump-lane", "--json"],
            "pump-lane",
            "PUMP",
        ),
    ] {
        let v = h.json(&args);
        assert_eq!(
            v["efforts"]["items"][item],
            serde_json::json!([effort]),
            "{args:?}: {v:#}"
        );
        assert_eq!(v["efforts"].get("not_read"), None, "{args:?}");
    }
}

#[test]
fn the_text_says_why_and_names_the_command_that_shows_each_item() {
    let h = Home::new();
    let lock = h.lock().display().to_string();
    let t = h.ok(&["status", "efforts", "--links"]);
    assert!(!t.contains("not read"), "{t}");
    for want in [
        "work graph plant/pump: ",
        &format!("(foremain dag status {})", h.graph()),
        &format!("zombie hunter {lock}: dead-lock on m1"),
        "hunger plant/valve: waits: hunger is off",
        "placement pump-lane: placed on m1 2m ago: headroom 0.40 (foremain lane show pump-lane)",
    ] {
        assert!(t.contains(want), "{want}\n{t}");
    }
    let a = h.ok(&["ask", "valve"]);
    assert!(
        a.contains("hunger plant/valve: waits: hunger is off  [foremain hunger --all]"),
        "{a}"
    );
    let t = h.ok(&["hunt"]);
    assert!(
        t.ends_with(&format!(
            "efforts (foremain ask <effort>)\n  {lock}: PUMP\n"
        )),
        "{t}"
    );
}

#[test]
fn without_an_efforts_file_nothing_is_added() {
    let h = Home::new();
    h.config(false);
    let graph = h.graph();
    for args in [
        vec!["dag", "status", &graph],
        vec!["hunt"],
        vec!["hunger"],
        vec!["lane", "place", "pump-lane"],
    ] {
        assert!(!h.ok(&args).contains("efforts"), "{args:?}");
        let mut j = args.clone();
        j.push("--json");
        assert_eq!(h.json(&j).get("efforts"), None, "{args:?}");
    }
}
