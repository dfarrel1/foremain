//! The work graph end to end with the built binary (design 43): `foremain
//! dag validate`, `reconcile --once`, `approve` and `status --json` on a
//! real repository, a real bus and the real asks folder, on the real clock
//! (durations of a few seconds). A node owned by a session that never acts
//! goes silent: the session is woken on the bus (addressed
//! `session:<id>`), then an ask is raised to the person and listed by
//! `foremain asks list`. The tag the node waits for then lands, the person
//! approves the manual node, and both nodes are done, each step in the
//! audit log.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

/// The caller's PATH without any directory that holds a `foremain`.
fn system_path() -> String {
    std::env::var("PATH")
        .unwrap_or_default()
        .split(':')
        .filter(|d| !d.is_empty() && !Path::new(d).join("foremain").exists())
        .collect::<Vec<_>>()
        .join(":")
}

struct Home {
    _dir: tempfile::TempDir,
    root: PathBuf,
    repo: PathBuf,
    graph: PathBuf,
}

impl Home {
    fn new() -> Home {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let repo = root.join("app");
        fs::create_dir_all(root.join("bin")).unwrap();
        fs::create_dir_all(root.join("config/agent-bus")).unwrap();
        fs::create_dir_all(&repo).unwrap();
        std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_foremain"), root.join("bin/foremain"))
            .unwrap();
        fs::write(
            root.join("config/agent-bus/config.yaml"),
            "party: p1\nmachine: m1\n",
        )
        .unwrap();
        fs::write(repo.join(".agent-bus.yaml"), "bus: b\n").unwrap();
        let graph = root.join("graph.yaml");
        fs::write(
            &graph,
            format!(
                "schema_version: 1
program: rel
title: the build tagged and the release approved
goal: ship
escalate_to: self
grants: [wake, raise]
defaults:
  expect: 6s
  quiet: 2s
  reassign_after: 2s
  raise_after: 2s
nodes:
  - id: build
    title: the build is tagged
    owner: session:s1
    step: tag v1
    done: {{kind: tag_exists, repo: {repo}, tag: v1}}
  - id: ship
    title: the release is approved
    owner: person:lead
    depends_on: [build]
    done: {{kind: manual, approver: person:lead}}
",
                repo = repo.display()
            ),
        )
        .unwrap();
        let h = Home {
            _dir: dir,
            root,
            repo,
            graph,
        };
        h.git(&["init", "-q", "-b", "main"]);
        h.git(&[
            "commit",
            "-q",
            "--allow-empty",
            "--no-gpg-sign",
            "-m",
            "init",
        ]);
        h
    }

    fn cmd(&self, program: &Path) -> Command {
        let mut c = Command::new(program);
        c.env_clear()
            .env("HOME", &self.root)
            .env("XDG_STATE_HOME", self.root.join("state"))
            .env("XDG_CONFIG_HOME", self.root.join("config"))
            .env("TMUX_TMPDIR", &self.root)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .env("FOREMAIN_OWNER", "lead")
            .env(
                "PATH",
                format!("{}:{}", self.root.join("bin").display(), system_path()),
            )
            .current_dir(&self.repo)
            .stdin(Stdio::null());
        c
    }

    fn git(&self, args: &[&str]) {
        let o = self.cmd(Path::new("git")).args(args).output().unwrap();
        assert!(o.status.success(), "git {args:?}: {o:?}");
    }

    fn foremain(&self, args: &[&str]) -> Output {
        self.cmd(&self.root.join("bin/foremain"))
            .args(args)
            .output()
            .unwrap()
    }

    fn ok(&self, args: &[&str]) -> String {
        let o = self.foremain(args);
        assert!(
            o.status.success(),
            "foremain {args:?}: {}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8_lossy(&o.stdout).into_owned()
    }

    /// One reconcile pass; its printed status.
    fn pass(&self) -> String {
        self.ok(&["dag", "reconcile", "--once", self.graph.to_str().unwrap()])
    }

    /// Each node's outcome, from `dag status --json`.
    fn outcomes(&self) -> Vec<(String, String)> {
        let v: Value = serde_json::from_str(&self.ok(&[
            "dag",
            "status",
            "--json",
            self.graph.to_str().unwrap(),
        ]))
        .unwrap();
        v["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| {
                (
                    n["id"].as_str().unwrap().to_owned(),
                    n["outcome"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    }

    /// The bus messages with topic `dag`: wakes addressed to a session, and
    /// the reconciler's summaries of outcome changes, addressed to no one.
    fn dag_posts(&self) -> Vec<Value> {
        self.ok(&["bus", "tail", "--bus", "b", "--format", "json"])
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .filter(|m| m["topic"] == "dag")
            .collect()
    }

    fn open_asks(&self) -> Vec<Value> {
        serde_json::from_str::<Vec<Value>>(&self.ok(&["asks", "list", "--json"]))
            .unwrap()
            .into_iter()
            .filter(|a| a["status"] == "open")
            .collect()
    }

    fn audit(&self) -> String {
        fs::read_to_string(self.root.join("state/foremain/dag/rel/audit.jsonl")).unwrap_or_default()
    }
}

/// Run passes until `done` holds, at most 40 seconds.
fn passes_until(h: &Home, what: &str, mut done: impl FnMut(&Home) -> bool) -> String {
    let t = Instant::now();
    let mut said = String::new();
    while t.elapsed() < Duration::from_secs(40) {
        said.push_str(&h.pass());
        if done(h) {
            return said;
        }
        std::thread::sleep(Duration::from_millis(700));
    }
    panic!(
        "no pass reached {what} in 40 s:\n{said}\naudit:\n{}",
        h.audit()
    );
}

#[test]
fn a_silent_node_is_woken_then_raised_and_the_program_finishes() {
    let h = Home::new();
    let graph = h.graph.to_str().unwrap().to_owned();
    assert!(
        h.ok(&["dag", "validate", &graph])
            .contains("valid, 2 nodes")
    );

    // The owner never acts: it is woken on the bus, addressed as a session.
    let to_s1 = |h: &Home| {
        h.dag_posts()
            .into_iter()
            .find(|m| m["to"] == serde_json::json!(["session:s1"]))
    };
    let said = passes_until(&h, "a wake to session:s1 on the bus", |h| {
        to_s1(h).is_some()
    });
    let wake = to_s1(&h).unwrap();
    assert!(
        wake["msg"].as_str().unwrap().contains("tag v1"),
        "the wake names the next step: {wake}"
    );
    assert!(said.contains("did: build: posted to s1"), "{said}");

    // Still silent: the person is asked, in the queue `asks list` reads.
    let said = passes_until(&h, "an open ask", |h| !h.open_asks().is_empty());
    let asks = h.open_asks();
    assert_eq!(asks.len(), 1, "{asks:?}");
    assert!(
        asks[0]["title"]
            .as_str()
            .unwrap()
            .contains("build is silent"),
        "{asks:?}"
    );
    assert!(said.contains("raised"), "{said}");

    // The tag lands: build is done; ship waits on its approver.
    h.git(&["tag", "v1"]);
    h.pass();
    let o = h.outcomes();
    assert!(o.contains(&("build".into(), "done".into())), "{o:?}");
    assert!(!o.contains(&("ship".into(), "done".into())), "{o:?}");

    // Someone who is not the approver is refused; the approver is not.
    let refused = h
        .cmd(&h.root.join("bin/foremain"))
        .env("FOREMAIN_OWNER", "someone-else")
        .args(["dag", "approve", &graph, "ship"])
        .output()
        .unwrap();
    assert!(!refused.status.success(), "{refused:?}");
    h.ok(&["dag", "approve", &graph, "ship"]);
    h.pass();
    let o = h.outcomes();
    assert_eq!(
        o,
        vec![
            ("build".to_owned(), "done".to_owned()),
            ("ship".to_owned(), "done".to_owned())
        ]
    );

    // Each step is in the audit log.
    let audit = h.audit();
    for what in [
        "\"what\":\"outcome\"",
        "posted to s1",
        "raised",
        "approved by lead",
    ] {
        assert!(
            audit.contains(what),
            "{what} not in the audit log:\n{audit}"
        );
    }
}

#[test]
fn every_pass_records_drift_and_dag_drift_lists_the_silent_node_until_it_is_done() {
    let h = Home::new();
    let graph = h.graph.to_str().unwrap().to_owned();
    let drift = |h: &Home, extra: &[&str]| {
        let mut args = vec!["dag", "drift", graph.as_str()];
        args.extend_from_slice(extra);
        h.foremain(&args)
    };

    // Woken once: a node with no kind scores the wake threshold's bits.
    passes_until(&h, "build woken", |h| h.audit().contains("posted to s1"));
    let o = drift(&h, &[]);
    let text = String::from_utf8_lossy(&o.stdout).into_owned();
    assert_eq!(
        o.status.code(),
        Some(2),
        "{text}{}",
        String::from_utf8_lossy(&o.stderr)
    );
    assert!(text.contains("drift: +"), "{text}");
    assert!(text.contains("silent   build"), "{text}");
    assert!(text.contains("passes)"), "the trend has today: {text}");

    let o = drift(&h, &["--json"]);
    assert_eq!(o.status.code(), Some(2));
    let v: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["schema_version"], 1);
    assert_eq!(v["program"], "rel");
    assert_eq!(v["differences"][0]["id"], "build");
    assert_eq!(v["differences"][0]["surprise"]["class"], "silent");
    assert!(v["differences"][0]["surprise"]["bits"].as_f64().unwrap() >= 3.3);
    let ledger = &v["drift"]["ledger"];
    assert_eq!(ledger["nodes"], 2);
    assert_eq!(ledger["waiting"], 1);
    assert_eq!(v["trend"]["days"].as_array().unwrap().len(), 1);

    // Each writing pass appended one line; `dag status` and `dag drift`
    // wrote none.
    let lines = fs::read_to_string(h.root.join("state/foremain/dag/rel/drift.jsonl")).unwrap();
    let n = lines.lines().count();
    assert!(n >= 2, "{lines}");
    h.ok(&["dag", "status", &graph]);
    let _ = drift(&h, &[]);
    let after = fs::read_to_string(h.root.join("state/foremain/dag/rel/drift.jsonl")).unwrap();
    assert_eq!(after.lines().count(), n);
    let first: Value = serde_json::from_str(lines.lines().next().unwrap()).unwrap();
    assert_eq!(first["table_version"], 1);

    let o = drift(&h, &["--node", "build"]);
    let text = String::from_utf8_lossy(&o.stdout).into_owned();
    assert!(o.status.success(), "{text}");
    assert!(text.contains("plan:   owner session:s1"), "{text}");
    assert!(text.contains("surprise: "), "{text}");
    assert!(!drift(&h, &["--node", "nope"]).status.success());

    // Done and approved: nothing differs.
    h.git(&["tag", "v1"]);
    h.pass();
    h.ok(&["dag", "approve", &graph, "ship"]);
    h.pass();
    let o = drift(&h, &[]);
    assert_eq!(
        o.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&o.stdout)
    );
}

#[test]
fn a_done_claim_counts_until_the_predicate_bears_it_out() {
    let h = Home::new();
    let graph = h.graph.to_str().unwrap().to_owned();
    let claim = |h: &Home| -> Value {
        let v: Value =
            serde_json::from_str(&h.ok(&["dag", "status", "--json", graph.as_str()])).unwrap();
        v["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["id"] == "build")
            .unwrap()
            .clone()
    };

    // Refused: a node the graph lacks, a word that is not a stage.
    assert!(
        !h.foremain(&["dag", "claim", &graph, "nope", "done"])
            .status
            .success()
    );
    assert!(
        !h.foremain(&["dag", "claim", &graph, "build", "finished"])
            .status
            .success()
    );

    // The session says build is done before the tag exists.
    let out = h.ok(&["dag", "claim", &graph, "build", "done"]);
    assert!(out.contains("build: claim stage done recorded"), "{out}");
    let claims = fs::read_to_string(h.root.join("state/foremain/dag/rel/claims.jsonl")).unwrap();
    let line: Value = serde_json::from_str(claims.lines().next().unwrap()).unwrap();
    assert_eq!(line["claim"], "stage");
    assert_eq!(line["stage"], "done");
    assert_eq!(line["by"], "person:lead");
    assert!(h.audit().contains("\"what\":\"claim\""), "{}", h.audit());

    // A pass checks it: the tag is missing, so the claim counts at no less
    // than the reassign bits, and `dag drift --node` names it.
    h.pass();
    let n = claim(&h);
    assert_eq!(n["claim"]["verified"], false, "{n}");
    assert!(n["surprise"]["bits"].as_f64().unwrap() >= 5.6, "{n}");
    let text = h.ok(&["dag", "drift", &graph, "--node", "build"]);
    assert!(
        text.contains("claim:  stage done") && text.contains("card to the claimant"),
        "{text}"
    );

    // The tag lands: the claim is borne out.
    h.git(&["tag", "v1"]);
    h.pass();
    let n = claim(&h);
    assert_eq!(n["claim"]["verified"], true, "{n}");
    assert_eq!(n["outcome"], "done");
}

#[test]
fn an_order_left_for_a_node_dropped_from_the_graph_is_listed_as_untracked() {
    let h = Home::new();
    let graph = h.graph.to_str().unwrap().to_owned();
    // The order went to a node the graph has; then the graph dropped it.
    h.ok(&["dag", "claim", &graph, "build", "review"]);
    let text = fs::read_to_string(&h.graph).unwrap();
    fs::write(
        &h.graph,
        text.replace("id: build", "id: build2")
            .replace("[build]", "[build2]"),
    )
    .unwrap();
    h.pass();
    let o = h.foremain(&["dag", "drift", &graph, "--json"]);
    let v: Value = serde_json::from_slice(&o.stdout).unwrap();
    let ids: Vec<&str> = v["differences"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["id"].as_str().unwrap())
        .collect();
    assert!(ids.contains(&"untracked:build"), "{ids:?}");
    assert_eq!(v["drift"]["ledger"]["untracked"], 1);
    let text = h.ok(&["dag", "drift", &graph, "--node", "untracked:build"]);
    assert!(text.contains("rel has no node build"), "{text}");
}

#[test]
fn a_node_taken_over_is_never_woken_or_raised() {
    let h = Home::new();
    let graph = h.graph.to_str().unwrap().to_owned();
    assert!(
        !h.foremain(&["dag", "take", &graph, "nope"])
            .status
            .success()
    );
    let out = h.ok(&["dag", "take", &graph, "build"]);
    assert!(out.contains("build: taken over by person:lead"), "{out}");

    // Quiet 2 s, reassign and raise 2 s each: ten seconds of passes go past
    // every rung, and nothing is posted or asked.
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(10) {
        h.pass();
        std::thread::sleep(Duration::from_millis(500));
    }
    let silent = h
        .outcomes()
        .into_iter()
        .any(|(id, o)| id == "build" && o == "silent");
    assert!(silent, "{:?}", h.outcomes());
    assert!(
        h.dag_posts()
            .iter()
            .all(|m| m["to"] != serde_json::json!(["session:s1"])),
        "{:?}",
        h.dag_posts()
    );
    assert!(h.open_asks().is_empty(), "{:?}", h.open_asks());
    assert!(
        h.audit().contains("person:lead took it over"),
        "{}",
        h.audit()
    );
    let text = h.ok(&["dag", "drift", &graph, "--node", "build"]);
    assert!(text.contains("taken:  by person:lead"), "{text}");
}

#[test]
fn three_silent_nodes_file_a_root_cause_item_and_its_fix_closes_it() {
    let h = Home::new();
    let graph = h.graph.to_str().unwrap().to_owned();
    fs::write(
        &h.graph,
        "schema_version: 1
program: rel
escalate_to: self
grants: [wake, raise]
defaults: {quiet: 2s, reassign_after: 60s, raise_after: 60s}
nodes:
  - {id: a, owner: session:s1, done: {kind: manual, approver: person:lead}}
  - {id: b, owner: session:s2, done: {kind: manual, approver: person:lead}}
  - {id: c, owner: session:s3, done: {kind: manual, approver: person:lead}}
  - {id: d, owner: person:lead, depends_on: [a, b, c], done: {kind: manual, approver: person:lead}}
",
    )
    .unwrap();
    let close = |h: &Home, class: &str| {
        h.foremain(&[
            "dag",
            "rootcause",
            "close",
            &graph,
            class,
            "--fix",
            "acme/app#9",
        ])
    };
    // Nothing filed yet: closing is refused.
    assert!(!close(&h, "silent").status.success());

    passes_until(&h, "a root-cause ask", |h| {
        h.open_asks().iter().any(|a| {
            a["title"]
                .as_str()
                .is_some_and(|t| t.contains("root cause of silent"))
        })
    });
    let text = String::from_utf8_lossy(&h.foremain(&["dag", "drift", &graph]).stdout).into_owned();
    assert!(text.contains("rootcause silent: open"), "{text}");
    assert!(h.audit().contains("filed silent"), "{}", h.audit());

    assert!(!close(&h, "nope").status.success());
    let out = String::from_utf8_lossy(&close(&h, "silent").stdout).into_owned();
    assert!(
        out.contains("rootcause:silent: fix acme/app#9 recorded"),
        "{out}"
    );
    h.pass();
    let text = String::from_utf8_lossy(&h.foremain(&["dag", "drift", &graph]).stdout).into_owned();
    assert!(
        text.contains("rootcause silent: closed") && text.contains("fix acme/app#9 by person:lead"),
        "{text}"
    );
    let v: Value =
        serde_json::from_slice(&h.foremain(&["dag", "drift", &graph, "--json"]).stdout).unwrap();
    assert_eq!(v["rootcause"][0]["item"]["class"], "silent");
    assert_eq!(v["rootcause"][0]["item"]["fix"]["fix"], "acme/app#9");
}

#[test]
fn a_released_claim_waits_on_the_release_tag() {
    let h = Home::new();
    let graph = h.graph.to_str().unwrap().to_owned();
    let text = fs::read_to_string(&h.graph).unwrap();
    let tag = format!(
        "    done: {{kind: tag_exists, repo: {}, tag: v1}}\n",
        h.repo.display()
    );
    assert!(text.contains(&tag), "{text}");
    fs::write(
        &h.graph,
        text.replace(
            &tag,
            &format!(
                "{tag}    release: {{kind: tag_exists, repo: {}, tag: release-v1}}\n",
                h.repo.display()
            ),
        ),
    )
    .unwrap();
    h.ok(&["dag", "validate", &graph]);
    h.git(&["tag", "v1"]);
    h.pass();
    h.ok(&["dag", "claim", &graph, "build", "released"]);
    let build = |h: &Home| -> Value {
        let v: Value =
            serde_json::from_str(&h.ok(&["dag", "status", "--json", graph.as_str()])).unwrap();
        v["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["id"] == "build")
            .unwrap()
            .clone()
    };
    h.pass();
    let n = build(&h);
    assert_eq!(n["outcome"], "done");
    assert_eq!(n["claim"]["verified"], false, "{n}");
    assert_eq!(n["surprise"]["class"], "claimed_not_verified", "{n}");
    h.git(&["tag", "release-v1"]);
    h.pass();
    assert_eq!(build(&h)["claim"]["verified"], true);
}
