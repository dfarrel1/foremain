//! The work graph end to end (design 43): a graph over a fake GitHub, a
//! real local repository, a relay folder and fake sessions, reconciled pass
//! by pass with the clock moved forward. A stalled node is woken, then
//! handed to an idle worker (typed into its pane), then raised to a person
//! as an ask; then the work lands and every node goes to done.

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

use foremain::dag::act::{Effects, Reach};
use foremain::dag::gh::GhApi;
use foremain::dag::read::Sandbox;
use foremain::dag::{PassOpts, World, pass, state_dir};
use foremain_workgraph::reconcile::{Outcome, WorkerState};

#[derive(Debug, Default)]
struct FakeGh {
    answers: BTreeMap<String, Option<String>>,
}

impl GhApi for FakeGh {
    fn call(&mut self, args: &[String]) -> Result<Option<String>, String> {
        self.answers
            .get(&args.join(" "))
            .cloned()
            .ok_or_else(|| format!("unexpected gh call: {}", args.join(" ")))
    }
}

const PR_KEY: &str = "pr view 7 -R acme/app --json state,mergedAt,reviewDecision,statusCheckRollup,commits,comments,reviews";

fn pr(state: &str, merged_at: &str) -> String {
    format!(
        r#"{{"state":"{state}","mergedAt":{merged_at},"reviewDecision":"","statusCheckRollup":[],"commits":[],"comments":[],"reviews":[]}}"#
    )
}

/// Records every effect; raises go into a real asks folder.
struct Recorder {
    asks: std::path::PathBuf,
    now: i64,
    posts: Vec<(String, String)>,
    typed: Vec<(String, String)>,
    raised: Vec<String>,
}

impl Effects for Recorder {
    fn post(&mut self, to: &str, text: &str) -> Result<(), String> {
        // The bus refuses a recipient without a kind.
        if !to.is_empty() && !to.contains(':') {
            return Err(format!("recipient must be <kind>:<value>, got {to:?}"));
        }
        self.posts.push((to.to_owned(), text.to_owned()));
        Ok(())
    }
    fn type_into(&mut self, pane: &str, text: &str) -> Result<(), String> {
        self.typed.push((pane.to_owned(), text.to_owned()));
        Ok(())
    }
    fn pane_command(&mut self, pane: &str) -> Option<String> {
        // w1's pane still runs its agent.
        (pane == "work:2").then(|| "claude".to_owned())
    }
    fn raise(
        &mut self,
        node: &str,
        route: &str,
        title: &str,
        why: &str,
        options: &[String],
    ) -> Result<String, String> {
        let r = foremain_core::ask::Raise {
            harness: "foremain".into(),
            session_id: format!("dag-rel-{node}"),
            session: "dag rel".into(),
            machine: "host-a".into(),
            title: title.into(),
            why: why.into(),
            options: options.to_vec(),
            route: route.into(),
            ..Default::default()
        };
        let a = foremain::sessions::asks::raise(&self.asks, &r, self.now * 1000)?;
        self.raised.push(a.id.clone());
        Ok(a.id)
    }
}

fn git(dir: &Path, args: &[&str]) {
    let st = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_AUTHOR_NAME", "w2")
        .env("GIT_AUTHOR_EMAIL", "w2@example.org")
        .env("GIT_COMMITTER_NAME", "w2")
        .env("GIT_COMMITTER_EMAIL", "w2@example.org")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .status()
        .unwrap();
    assert!(st.success(), "git {args:?}");
}

fn sessions() -> Vec<Reach> {
    vec![
        Reach {
            names: vec!["w0".into()],
            state: WorkerState::Working,
            pane: None,
        },
        Reach {
            names: vec!["w1".into()],
            state: WorkerState::Idle,
            pane: Some("work:2".into()),
        },
    ]
}

#[test]
#[allow(clippy::too_many_lines)]
fn a_stalled_node_is_woken_then_reassigned_then_raised_and_the_program_finishes() {
    let t = tempfile::tempdir().unwrap();
    let repo = t.path().join("app");
    let relay = t.path().join("relay");
    let state = t.path().join("state");
    let asks = t.path().join("asks");
    std::fs::create_dir_all(repo.join("docs")).unwrap();
    std::fs::create_dir_all(relay.join("queue")).unwrap();
    std::fs::create_dir_all(&asks).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("docs/gate.md"), "| R1 | not measured |\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "gate: R1 row"]);
    std::fs::write(relay.join("runs.tsv"), "").unwrap();

    let graph = t.path().join("rel.yaml");
    std::fs::write(
        &graph,
        format!(
            r#"schema_version: 1
program: rel
title: release of the example app
goal: ship
escalate_to: person:ana
grants: [wake, reassign, raise]
lanes:
  fixers: ["session:w1"]
defaults: {{quiet: 30m, reassign_after: 20m, raise_after: 20m}}
nodes:
  - id: fix
    title: fix the blocking bug
    owner: session:w0
    lane: fixers
    reassign: true
    expect: 2h
    step: push the fix to acme/app#7 and get it reviewed
    done: {{kind: pr_merged, pr: "acme/app#7"}}
  - id: soak
    title: soak the fix
    owner: lane:fixers
    depends_on: [fix]
    expect: 1h
    done: {{kind: relay_job_exit0, job: "soak-*"}}
  - id: record
    title: record the soak in the gate
    owner: session:w1
    depends_on: [soak]
    expect: 30m
    done: {{kind: file_contains, repo: "{repo}", path: docs/gate.md, regex: "R1 \\| measured"}}
  - id: ship
    title: ship it
    owner: person:ana
    depends_on: [record]
    expect: 30m
    done: {{kind: manual, approver: "person:ana"}}
"#,
            repo = repo.display()
        ),
    )
    .unwrap();

    let mut gh = FakeGh::default();
    gh.answers.insert(PR_KEY.into(), Some(pr("OPEN", "null")));
    let t0 = 1_800_000_000;
    let mut fx = Recorder {
        asks: asks.clone(),
        now: t0,
        posts: vec![],
        typed: vec![],
        raised: vec![],
    };
    let opts = |now: i64| PassOpts {
        now,
        act: true,
        write: true,
        recheck: false,
        ttl: 300,
        budget: 20,
        by: "foremain dag@host-a".into(),
    };
    let run = |gh: &mut FakeGh, fx: &mut Recorder, now: i64| {
        fx.now = now;
        let w = World {
            api: gh,
            relay_root: Some(relay.clone()),
            bus: vec![],
            reach: sessions(),
            sandbox: Sandbox::Missing,
        };
        pass(&graph, &state, w, fx, &opts(now)).unwrap()
    };
    let outcome = |r: &foremain::dag::Report, id: &str| {
        r.status.nodes.iter().find(|n| n.id == id).unwrap().outcome
    };

    // First pass: fix is ready and on track; the rest wait.
    let r = run(&mut gh, &mut fx, t0);
    assert_eq!(outcome(&r, "fix"), Outcome::OnTrack);
    assert_eq!(outcome(&r, "soak"), Outcome::Waiting);
    assert_eq!(r.status.critical, ["fix", "soak", "record", "ship"]);

    // 31 minutes of nothing: silent, the owner is woken on the bus. w0 is
    // working, so nothing is typed into a pane.
    let r = run(&mut gh, &mut fx, t0 + 31 * 60);
    assert_eq!(outcome(&r, "fix"), Outcome::Silent);
    let wake = fx
        .posts
        .iter()
        .find(|(to, _)| to == "session:w0")
        .expect("a wake to session:w0");
    assert!(
        wake.1.contains("Next step: push the fix to acme/app#7"),
        "{wake:?}"
    );
    assert_eq!(fx.typed, Vec::<(String, String)>::new());

    // 20 minutes after the wake: handed to w1, who is idle, so the step is
    // typed into its pane; w0 is told.
    let r = run(&mut gh, &mut fx, t0 + 51 * 60);
    assert!(
        r.done
            .iter()
            .any(|d| d.contains("typed into tmux pane work:2")),
        "{:?}",
        r.done
    );
    assert_eq!(fx.typed.len(), 1);
    assert_eq!(fx.typed[0].0, "work:2");
    assert!(
        fx.posts
            .iter()
            .any(|(to, m)| to == "session:w0" && m.contains("Handed to session:w1"))
    );
    let row = r.status.nodes.iter().find(|n| n.id == "fix").unwrap();
    assert_eq!(row.owner, "session:w1");

    // 20 minutes on, still nothing: raised to the person as an ask, which is
    // in the needs-you queue.
    let r = run(&mut gh, &mut fx, t0 + 71 * 60);
    assert_eq!(fx.raised.len(), 1);
    let mut skipped = Vec::new();
    let queue = foremain::sessions::asks::load_dir(&asks, &mut skipped);
    assert_eq!(queue.len(), 1);
    assert!(
        queue[0].ask.title.contains("rel: fix is silent"),
        "{}",
        queue[0].ask.title
    );
    assert!(
        queue[0].ask.why.contains("woken, then reassigned"),
        "{}",
        queue[0].ask.why
    );
    assert!(r.done.iter().any(|d| d.contains("raised")));

    // The fix merges: fix is done, soak becomes ready; a queued soak job is
    // an artifact and a suggestion.
    gh.answers.insert(
        PR_KEY.into(),
        Some(pr(
            "MERGED",
            &format!("\"{}\"", foremain_core::time::utc_seconds(t0 + 80 * 60)),
        )),
    );
    std::fs::write(relay.join("queue/soak-1"), "#!/bin/sh\n").unwrap();
    let r = run(&mut gh, &mut fx, t0 + 90 * 60);
    assert_eq!(outcome(&r, "fix"), Outcome::Done);
    assert_ne!(outcome(&r, "soak"), Outcome::Waiting);
    assert!(
        r.status
            .suggestions
            .iter()
            .any(|s| s.contains("give the next relay slot to soak-1")),
        "{:?}",
        r.status.suggestions
    );

    // The soak passes; the gate row is recorded in the repository.
    std::fs::write(
        relay.join("runs.tsv"),
        format!(
            "{}\tsoak-1\tsoak\tk\tc\t0\t3000\n",
            foremain_core::time::utc_seconds(t0 + 140 * 60)
        ),
    )
    .unwrap();
    std::fs::write(repo.join("docs/gate.md"), "| R1 | measured |\n").unwrap();
    git(&repo, &["commit", "-q", "-am", "gate: R1 measured"]);
    let r = run(&mut gh, &mut fx, t0 + 150 * 60);
    assert_eq!(outcome(&r, "soak"), Outcome::Done);
    assert_eq!(outcome(&r, "record"), Outcome::Done);
    assert_eq!(outcome(&r, "ship"), Outcome::OnTrack);

    // The manual node needs its approver's approval file.
    let dir = state_dir(&state, "rel");
    std::fs::write(
        dir.join("approvals.json"),
        format!(r#"{{"ship":{{"by":"ana","at":{}}}}}"#, t0 + 155 * 60),
    )
    .unwrap();
    let r = run(&mut gh, &mut fx, t0 + 160 * 60);
    assert!(
        r.status.nodes.iter().all(|n| n.outcome == Outcome::Done),
        "{:?}",
        r.status.nodes
    );

    // Every action is in the audit log, attributed to the file and its hash.
    let audit = std::fs::read_to_string(dir.join("audit.jsonl")).unwrap();
    for what in ["\"wake\"", "\"reassign\"", "\"raise\"", "\"done\""] {
        assert!(audit.contains(what), "no {what} in the audit log");
    }
    assert!(
        audit
            .lines()
            .all(|l| l.contains("foremain dag@host-a") && l.contains("sha256:"))
    );
    // The status file is the last pass's.
    let status: foremain_workgraph::reconcile::Status =
        serde_json::from_str(&std::fs::read_to_string(dir.join("status.json")).unwrap()).unwrap();
    assert_eq!(status.at, t0 + 160 * 60);
}

#[test]
fn a_refused_graph_changes_nothing() {
    let t = tempfile::tempdir().unwrap();
    let graph = t.path().join("bad.yaml");
    std::fs::write(
        &graph,
        "schema_version: 1\nprogram: bad\nnodes:\n  - {id: a, owner: unassigned, depends_on: [b], done: {kind: manual, approver: \"person:x\"}}\n  - {id: b, owner: unassigned, depends_on: [a], done: {kind: manual, approver: \"person:x\"}}\n",
    )
    .unwrap();
    let mut gh = FakeGh::default();
    let mut fx = Recorder {
        asks: t.path().join("asks"),
        now: 0,
        posts: vec![],
        typed: vec![],
        raised: vec![],
    };
    let w = World {
        api: &mut gh,
        relay_root: None,
        bus: vec![],
        reach: vec![],
        sandbox: Sandbox::Missing,
    };
    let o = PassOpts {
        now: 1,
        act: true,
        write: true,
        recheck: false,
        ttl: 300,
        budget: 5,
        by: "test".into(),
    };
    let e = pass(&graph, t.path(), w, &mut fx, &o).unwrap_err();
    assert!(e.iter().any(|l| l.starts_with("cycle: ")), "{e:?}");
    assert!(!state_dir(t.path(), "bad").exists());
}

#[test]
fn every_example_graph_validates() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/work-graph");
    let mut n = 0;
    for e in std::fs::read_dir(&dir).unwrap() {
        let p = e.unwrap().path();
        if p.extension().is_some_and(|x| x == "yaml") {
            if let Err(problems) = foremain::dag::load_graph(&p) {
                panic!("{}: {problems:?}", p.display());
            }
            n += 1;
        }
    }
    assert!(n > 0, "no example graphs in {}", dir.display());
}
