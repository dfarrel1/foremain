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

const PR_KEY: &str = "pr view 7 -R acme/app --json state,mergedAt,reviewDecision,statusCheckRollup,commits,comments,reviews,createdAt,headRefOid,baseRefName,headRefName,mergeable,mergeStateStatus,isDraft";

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
#[allow(clippy::too_many_lines)]
fn a_long_run_is_probed_first_and_goes_stale_by_probability() {
    let t = tempfile::tempdir().unwrap();
    let relay = t.path().join("relay");
    let state = t.path().join("state");
    std::fs::create_dir_all(&relay).unwrap();
    let t0: i64 = 1_800_000_000;
    let line = |at: i64, name: &str, exit: u8, secs: &str| {
        format!(
            "{}\t{name}\thw\tk\tc\t{exit}\t{secs}\n",
            foremain_core::time::utc_seconds(at)
        )
    };
    // History: five passing runs of about two hours, one failure and one
    // without seconds, which do not count.
    let mut history = String::new();
    for (i, secs) in ["7000", "7400", "7200", "6800", "7600"].iter().enumerate() {
        let i = i64::try_from(i).unwrap();
        history.push_str(&line(
            t0 - 86_400 + i * 9000,
            &format!("hw-run-{i}"),
            0,
            secs,
        ));
    }
    history.push_str(&line(t0 - 3600, "hw-run-8", 1, "60"));
    history.push_str(&line(t0 - 1800, "hw-run-9", 0, "-"));
    std::fs::write(relay.join("runs.tsv"), &history).unwrap();

    let graph = t.path().join("hw.yaml");
    std::fs::write(
        &graph,
        r#"schema_version: 1
program: hw
goal: ship
grants: [wake, raise]
kinds:
  hw-run:
    prior: {median: 3h, p90: 6h}
    history:
      relay: "hw-run-*"
nodes:
  - id: run
    title: the hardware run
    owner: session:w0
    kind: hw-run
    probe: {kind: relay_job_exit0, job: "hw-probe-*"}
    done: {kind: relay_job_exit0, job: "j22-run-*"}
  - id: ship
    owner: person:ana
    depends_on: [run]
    done: {kind: manual, approver: "person:ana"}
"#,
    )
    .unwrap();

    let mut gh = FakeGh::default();
    let mut fx = Recorder {
        asks: t.path().join("asks"),
        now: t0,
        posts: vec![],
        typed: vec![],
        raised: vec![],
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
        let o = PassOpts {
            now,
            act: true,
            write: true,
            recheck: false,
            ttl: 300,
            budget: 20,
            by: "foremain dag@host-a".into(),
        };
        pass(&graph, &state, w, fx, &o).unwrap()
    };
    let row = |r: &foremain::dag::Report| {
        r.status
            .nodes
            .iter()
            .find(|n| n.id == "run")
            .cloned()
            .unwrap()
    };
    let to_w0 = |fx: &Recorder| fx.posts.iter().filter(|(to, _)| to == "session:w0").count();

    // Ready, the probe has not passed: one wake naming it.
    let r = run(&mut gh, &mut fx, t0);
    assert_eq!(row(&r).probe.as_deref(), Some("needed"));
    assert_eq!(to_w0(&fx), 1);
    assert!(
        fx.posts[0]
            .1
            .contains("a relay run of hw-probe-* that exits 0"),
        "{:?}",
        fx.posts
    );
    assert_eq!(r.status.kinds["hw-run"].n, 5);

    // The probe passes on the relay.
    history.push_str(&line(t0 + 300, "hw-probe-1", 0, "20"));
    std::fs::write(relay.join("runs.tsv"), &history).unwrap();
    let r = run(&mut gh, &mut fx, t0 + 600);
    let passed = format!("passed {}", foremain_core::time::utc_seconds(t0 + 300));
    assert_eq!(row(&r).probe.as_deref(), Some(passed.as_str()));
    assert_eq!(to_w0(&fx), 1);

    // An hour of silence would trip the fixed 45m timer; for a two-hour
    // kind it is not stale.
    let r = run(&mut gh, &mut fx, t0 + 3600);
    assert_eq!(row(&r).outcome, Outcome::OnTrack);
    assert!(row(&r).p_silent.unwrap() > 0.5, "{:?}", row(&r).p_silent);
    assert_eq!(to_w0(&fx), 1);

    // Eight hours: stale by probability, woken; it has also overrun, so
    // the probe is asked for again.
    let r = run(&mut gh, &mut fx, t0 + 8 * 3600);
    assert_eq!(row(&r).outcome, Outcome::Silent);
    assert!(row(&r).p_silent.unwrap() < 0.1);
    assert_eq!(row(&r).probe.as_deref(), Some("needed"));
    let texts: Vec<&str> = fx
        .posts
        .iter()
        .filter(|(to, _)| to == "session:w0")
        .map(|(_, m)| m.as_str())
        .collect();
    assert_eq!(texts.len(), 3, "{texts:?}");
    assert!(
        texts.iter().any(|m| m.contains("has produced nothing")),
        "{texts:?}"
    );
    assert!(texts.iter().any(|m| m.contains("probe again")), "{texts:?}");

    // status --json carries the forecasts.
    let v = serde_json::to_value(&r.status).unwrap();
    let node = v["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["id"] == "run")
        .unwrap();
    assert!(node["forecast"]["p50"].as_i64().unwrap() > t0 + 8 * 3600);
    assert!(node["p_critical"].as_f64().unwrap() > 0.99);
    assert!(node["p_silent"].is_number());
    assert_eq!(node["kind"], "hw-run");
    let p = &v["forecast"];
    assert!(p["p10"].as_i64() <= p["p50"].as_i64() && p["p50"].as_i64() <= p["p90"].as_i64());
    assert_eq!(v["kinds"]["hw-run"]["n"], 5);
    let text = foremain_workgraph::reconcile::render(&r.status);
    assert!(text.contains("forecast: finish "), "{text}");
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

#[test]
fn a_pass_on_a_stale_head_is_ready_but_red_and_a_merge_without_a_pass_is_recorded() {
    let t = tempfile::tempdir().unwrap();
    let state = t.path().join("state");
    let asks = t.path().join("asks");
    std::fs::create_dir_all(&asks).unwrap();
    let graph = t.path().join("rel.yaml");
    std::fs::write(
        &graph,
        "schema_version: 1\nprogram: rel\nescalate_to: person:ana\ngrants: []\nnodes:\n  - {id: fix, owner: \"session:w1\", done: {kind: pr_merged, pr: \"acme/app#7\"}}\n",
    )
    .unwrap();
    let h1 = "7594ff2cedbab75f8b223a8945f0b89898f61cfc";
    let h2 = "88209b2ea5a1aa039a4025e765faceb7c429006b";
    let view = |state: &str, merged_at: &str| {
        format!(
            r#"{{"state":"{state}","mergedAt":{merged_at},"reviewDecision":"","createdAt":"2027-01-15T00:00:00Z","headRefOid":"{h2}","baseRefName":"main",
              "statusCheckRollup":[{{"name":"ci","conclusion":"FAILURE"}},{{"name":"lint","conclusion":"SUCCESS"}}],
              "commits":[],"reviews":[],
              "comments":[{{"author":{{"login":"lead"}},"createdAt":"2027-01-15T01:00:00Z","body":"fm-rev: PASS at {h1}. Reviewed."}}]}}"#
        )
    };
    let mut gh = FakeGh::default();
    gh.answers.insert(PR_KEY.into(), Some(view("OPEN", "null")));
    gh.answers.insert(
        "api repos/acme/app/rules/branches/main".into(),
        Some(r#"[{"type":"required_status_checks","parameters":{"required_status_checks":[{"context":"ci"}]}}]"#.into()),
    );
    gh.answers.insert(
        "api repos/acme/app/branches/main".into(),
        Some(r#"{"protected":false}"#.into()),
    );
    let t0 = 1_800_000_000;
    let mut fx = Recorder {
        asks,
        now: t0,
        posts: vec![],
        typed: vec![],
        raised: vec![],
    };
    let mut run = |gh: &mut FakeGh, now: i64| {
        let w = World {
            api: gh,
            relay_root: None,
            bus: vec![],
            reach: sessions(),
            sandbox: Sandbox::Missing,
        };
        let o = PassOpts {
            now,
            act: true,
            write: true,
            recheck: false,
            ttl: 300,
            budget: 20,
            by: "foremain dag@host-a".into(),
        };
        pass(&graph, &state, w, &mut fx, &o).unwrap()
    };
    let r = run(&mut gh, t0);
    let fix = &r.status.nodes[0];
    let pr = fix.pr.as_ref().expect("the pull request's facts");
    assert_eq!(pr.required.as_deref(), Some(&["ci".to_owned()][..]));
    assert_eq!(pr.failed, ["ci"]);
    assert_eq!(pr.head, h2);
    let s = fix.surprise.as_ref().unwrap();
    assert_eq!(s.class, foremain_workgraph::surprise::Class::ReadyButRed);
    let d = r.status.drift.as_ref().unwrap();
    assert_eq!(d.top, ["fix"]);

    // Merged at h2, the only PASS names h1.
    gh.answers.insert(
        PR_KEY.into(),
        Some(view("MERGED", "\"2027-01-15T02:00:00Z\"")),
    );
    let r = run(&mut gh, t0 + 600);
    let fix = &r.status.nodes[0];
    assert_eq!(fix.outcome, Outcome::Done);
    assert_eq!(
        fix.surprise.as_ref().unwrap().class,
        foremain_workgraph::surprise::Class::MergedOverBlock
    );
    let lines = std::fs::read_to_string(state_dir(&state, "rel").join("drift.jsonl")).unwrap();
    assert_eq!(lines.lines().count(), 2, "{lines}");
}

/// GitHub's answers for an open refresh: three pushed heads (green, then
/// red twice) and a pin file moved to `target`.
fn refresh_answers([h1, h2, h3]: [&str; 3], target: &str) -> FakeGh {
    let mut gh = FakeGh::default();
    gh.answers.insert(
        PR_KEY.into(),
        Some(format!(
            r#"{{"state":"OPEN","mergedAt":null,"reviewDecision":"","createdAt":"2027-01-15T00:00:00Z","headRefOid":"{h3}","baseRefName":"main","headRefName":"chore/refresh",
              "statusCheckRollup":[{{"name":"render-diff","conclusion":"FAILURE"}}],"commits":[],"reviews":[],"comments":[]}}"#
        )),
    );
    gh.answers.insert(
        "api repos/acme/app/rules/branches/main".into(),
        Some(r#"[{"type":"required_status_checks","parameters":{"required_status_checks":[{"context":"render-diff"}]}}]"#.into()),
    );
    gh.answers.insert(
        "api repos/acme/app/branches/main".into(),
        Some(r#"{"protected":false}"#.into()),
    );
    // Newest first, as the API answers: h3 red, h2 red (and one run
    // cancelled), h1 green.
    gh.answers.insert(
        "api repos/acme/app/actions/runs?branch=chore/refresh&event=pull_request&per_page=100 --jq [.workflow_runs[]|{id,sha:.head_sha,at:.created_at,status,conclusion,prs:[.pull_requests[]?.number]}]".into(),
        // Run 40 belongs to another pull request on a branch of the same
        // name (#3, newer and red): it must not count as a head of #7.
        Some(format!(
            r#"[{{"id":40,"sha":"{other}","at":"2027-01-15T04:00:00Z","status":"completed","conclusion":"failure","prs":[3]}},
               {{"id":30,"sha":"{h3}","at":"2027-01-15T03:00:00Z","status":"completed","conclusion":"failure","prs":[7]}},
               {{"id":31,"sha":"{h3}","at":"2027-01-15T03:00:01Z","status":"completed","conclusion":"success","prs":[7]}},
               {{"id":20,"sha":"{h2}","at":"2027-01-15T02:00:00Z","status":"completed","conclusion":"failure","prs":[7]}},
               {{"id":21,"sha":"{h2}","at":"2027-01-15T02:00:01Z","status":"completed","conclusion":"cancelled","prs":[7]}},
               {{"id":10,"sha":"{h1}","at":"2027-01-15T01:00:00Z","status":"completed","conclusion":"success","prs":[7]}}]"#,
            other = "9".repeat(40)
        )),
    );
    let jobs = |id: u32| {
        format!(
            "api repos/acme/app/actions/runs/{id}/jobs?per_page=100 --jq [.jobs[]|select(.conclusion==\"failure\" or .conclusion==\"timed_out\")|.name]"
        )
    };
    gh.answers
        .insert(jobs(30), Some(r#"["render-diff"]"#.into()));
    gh.answers
        .insert(jobs(20), Some(r#"["render-diff","embargo"]"#.into()));
    gh.answers.insert(
        "api repos/acme/app/pulls/7/files?per_page=100 --jq [.[]|select(.filename|endswith(\".ref\"))|{filename,patch}]".into(),
        Some(format!(
            r#"[{{"filename":"goatcore.ref","patch":"@@ -1 +1 @@\n-cb4f79680000000000000000000000000000000\n+{target}"}}]"#
        )),
    );
    gh
}

#[test]
#[allow(clippy::too_many_lines)]
fn red_at_two_pushed_heads_and_a_pin_move_red_at_its_head_are_differences() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    let asks = dir.path().join("asks");
    std::fs::create_dir_all(&asks).unwrap();
    let graph = dir.path().join("rel.yaml");
    std::fs::write(
        &graph,
        "schema_version: 1\nprogram: rel\nescalate_to: person:ana\ngrants: []\nnodes:\n  - {id: refresh, owner: \"session:w1\", done: {kind: pr_merged, pr: \"acme/app#7\"}}\n",
    )
    .unwrap();
    let (h1, h2, h3) = (
        "a2b9f6b911aaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "91b7eb3b9ebbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
        "c633d1f68d5fc5bdd42168afb61453fb9fddeb9f",
    );
    let target = "e4c98cbe0123456789abcdef0123456789abcdef";
    let mut gh = refresh_answers([h1, h2, h3], target);
    let mut fx = Recorder {
        asks,
        now: 1_800_000_000,
        posts: vec![],
        typed: vec![],
        raised: vec![],
    };
    let world = World {
        api: &mut gh,
        relay_root: None,
        bus: vec![],
        reach: sessions(),
        sandbox: Sandbox::Missing,
    };
    let opts = PassOpts {
        now: 1_800_000_000,
        act: true,
        write: true,
        recheck: false,
        ttl: 300,
        budget: 20,
        by: "foremain dag@host-a".into(),
    };
    let res = pass(&graph, &state, world, &mut fx, &opts).unwrap();
    let node = &res.status.nodes[0];
    let pr = node.pr.as_ref().expect("the pull request's facts");
    assert_eq!(pr.heads_error, "");
    assert_eq!(
        pr.heads.iter().map(|h| h.sha.as_str()).collect::<Vec<_>>(),
        [h2, h3]
    );
    assert_eq!(pr.pins[0].path, "goatcore.ref");
    assert_eq!(pr.pins[0].to, target);
    let found = pr.findings();
    assert!(
        matches!(
            found[..],
            [
                foremain_workgraph::actual::Finding::RedTwice(_),
                foremain_workgraph::actual::Finding::RefreshUnprobed(_)
            ]
        ),
        "{found:?}"
    );
    assert_eq!(
        found[0].text(),
        "red at 91b7eb3b9e (embargo; render-diff, required) and then at c633d1f68d (render-diff, required)"
    );
    // The larger of the two: red_twice at the reassign threshold.
    assert_eq!(
        node.surprise.as_ref().unwrap().class,
        foremain_workgraph::surprise::Class::RedTwice
    );
    let text = foremain_workgraph::surprise::explain(&res.status, "refresh").unwrap();
    assert!(
        text.contains("differs: moves goatcore.ref to e4c98cbe01"),
        "{text}"
    );
    assert!(
        text.contains("remedy: order to the owner: no push until"),
        "{text}"
    );
    // Without the wake grant the remedy order is a suggestion only.
    assert!(
        res.status.suggestions.iter().any(
            |s| s.contains("red_twice+refresh_unprobed@") && s.contains("needs the wake grant")
        ),
        "{:?}",
        res.status.suggestions
    );
    let claims = state_dir(&state, "rel").join("claims.jsonl");
    assert!(!claims.exists());
    // With it, the owner gets the order once per red head, recorded as an
    // order so its acknowledgement is measured.
    std::fs::write(
        &graph,
        "schema_version: 1\nprogram: rel\nescalate_to: person:ana\ngrants: [wake]\nnodes:\n  - {id: refresh, owner: \"session:w1\", done: {kind: pr_merged, pr: \"acme/app#7\"}}\n",
    )
    .unwrap();
    for (now, lines) in [(1_800_000_060, 1), (1_800_000_120, 1)] {
        let mut gh = refresh_answers([h1, h2, h3], target);
        let world = World {
            api: &mut gh,
            relay_root: None,
            bus: vec![],
            reach: sessions(),
            sandbox: Sandbox::Missing,
        };
        let opts = PassOpts {
            now,
            act: true,
            write: true,
            recheck: false,
            ttl: 300,
            budget: 20,
            by: "foremain dag@host-a".into(),
        };
        let res = pass(&graph, &state, world, &mut fx, &opts).unwrap();
        let text = std::fs::read_to_string(&claims).unwrap();
        assert_eq!(text.lines().count(), lines, "{text}");
        assert!(
            text.contains("\"remedy\":\"red_twice+refresh_unprobed@"),
            "{text}"
        );
        // Orders are read at the start of a pass: the status shows it from
        // the next one.
        if now == 1_800_000_120 {
            let order = res.status.nodes[0].order.as_ref().expect("the order");
            assert_eq!(order.order.to, "session:w1");
            assert!(order.order.delivered(), "{}", order.order.delivery);
        }
    }
    let typed: Vec<&String> = fx
        .typed
        .iter()
        .filter(|(pane, _)| pane == "work:2")
        .map(|(_, t)| t)
        .collect();
    assert_eq!(typed.len(), 1, "{typed:?}");
    assert!(
        typed[0].contains("No push until every required check has run locally, together"),
        "{}",
        typed[0]
    );
    assert!(
        typed[0].contains("assemble, render and run the security checks at the target ref"),
        "{}",
        typed[0]
    );
}

#[test]
fn an_order_is_delivered_recorded_and_unacked_until_an_artifact_follows() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    let asks = dir.path().join("asks");
    std::fs::create_dir_all(&asks).unwrap();
    let graph = dir.path().join("ord.yaml");
    std::fs::write(
        &graph,
        "schema_version: 1\nprogram: ord\nescalate_to: person:ana\ngrants: []\ndefaults: {ack_within: 2m}\nnodes:\n  - {id: fix, title: fix the bug, owner: \"session:w1\", done: {kind: manual, approver: \"person:ana\"}}\n",
    )
    .unwrap();
    let t0 = 1_800_000_000;
    let mut fx = Recorder {
        asks,
        now: t0,
        posts: vec![],
        typed: vec![],
        raised: vec![],
    };
    let o = foremain::dag::order(
        &graph,
        &state,
        "fix",
        None,
        None,
        "person:ana",
        t0,
        &sessions(),
        &mut fx,
    )
    .unwrap();
    assert_eq!(o.to, "session:w1");
    assert!(o.delivered(), "{}", o.delivery);
    assert!(
        fx.typed
            .iter()
            .any(|(pane, text)| pane == "work:2" && text.contains("Order for fix")),
        "{:?}",
        fx.typed
    );
    let claims = std::fs::read_to_string(state_dir(&state, "ord").join("claims.jsonl")).unwrap();
    assert_eq!(claims.lines().count(), 1, "{claims}");
    assert!(
        foremain::dag::order(
            &graph,
            &state,
            "nope",
            None,
            None,
            "person:ana",
            t0,
            &sessions(),
            &mut fx
        )
        .is_err()
    );

    let mut run = |now: i64| {
        let mut gh = FakeGh::default();
        let world = World {
            api: &mut gh,
            relay_root: None,
            bus: vec![],
            reach: sessions(),
            sandbox: Sandbox::Missing,
        };
        let opts = PassOpts {
            now,
            act: false,
            write: false,
            recheck: false,
            ttl: 300,
            budget: 5,
            by: "test".into(),
        };
        pass(&graph, &state, world, &mut fx, &opts).unwrap()
    };
    let early = run(t0 + 60);
    let node = &early.status.nodes[0];
    assert!(!node.order.as_ref().unwrap().unacked);
    let late = run(t0 + 180);
    let node = &late.status.nodes[0];
    assert!(node.order.as_ref().unwrap().unacked);
    assert_eq!(
        node.surprise.as_ref().unwrap().class,
        foremain_workgraph::surprise::Class::OrderUnacked
    );
    assert_eq!(late.status.drift.as_ref().unwrap().top, ["fix"]);
}

#[test]
fn a_down_lead_raises_one_card_and_nothing_is_typed_into_its_pane() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    let asks = dir.path().join("asks");
    std::fs::create_dir_all(&asks).unwrap();
    let graph = dir.path().join("lead.yaml");
    std::fs::write(
        &graph,
        "schema_version: 1\nprogram: lead\nescalate_to: person:ana\nlead: \"session:boss\"\ngrants: [wake, reassign, raise]\nnodes:\n  - {id: fix, title: fix the bug, owner: \"session:w0\", done: {kind: manual, approver: \"person:ana\"}}\n",
    )
    .unwrap();
    let t0 = 1_800_000_000;
    let mut fx = Recorder {
        asks,
        now: t0,
        posts: vec![],
        typed: vec![],
        raised: vec![],
    };
    let mut reach = sessions();
    reach.push(Reach {
        names: vec!["boss".into()],
        state: WorkerState::Down,
        pane: Some("work:9".into()),
    });
    let run = |now: i64, reach: Vec<Reach>, fx: &mut Recorder| {
        let mut gh = FakeGh::default();
        let world = World {
            api: &mut gh,
            relay_root: None,
            bus: vec![],
            reach,
            sandbox: Sandbox::Missing,
        };
        let opts = PassOpts {
            now,
            act: true,
            write: true,
            recheck: false,
            ttl: 300,
            budget: 5,
            by: "test".into(),
        };
        pass(&graph, &state, world, fx, &opts).unwrap()
    };
    let first = run(t0, reach.clone(), &mut fx);
    assert_eq!(fx.raised.len(), 1, "{:?}", fx.raised);
    assert!(
        fx.typed.iter().all(|(pane, _)| pane != "work:9"),
        "{:?}",
        fx.typed
    );
    let d = first.status.drift.as_ref().unwrap();
    assert_eq!(d.ledger.lead, 1);
    assert_eq!(d.top[0], "lead:boss");
    let text = foremain_workgraph::surprise::explain(&first.status, "lead:boss").unwrap();
    assert!(text.contains("lead_down"), "{text}");
    // A second pass while it stays down raises nothing more.
    let _ = run(t0 + 600, reach.clone(), &mut fx);
    assert_eq!(fx.raised.len(), 1, "{:?}", fx.raised);
    // Live again: nothing counted, and a later fall raises a new card.
    reach.last_mut().unwrap().state = WorkerState::Working;
    let up = run(t0 + 1200, reach.clone(), &mut fx);
    assert_eq!(up.status.drift.as_ref().unwrap().ledger.lead, 0);
    reach.last_mut().unwrap().state = WorkerState::Down;
    let _ = run(t0 + 1800, reach, &mut fx);
    assert_eq!(fx.raised.len(), 2, "{:?}", fx.raised);
}

#[test]
fn a_green_pull_request_in_the_merge_queue_bears_out_a_queued_claim() {
    let t = tempfile::tempdir().unwrap();
    let state = t.path().join("state");
    let asks = t.path().join("asks");
    std::fs::create_dir_all(&asks).unwrap();
    let graph = t.path().join("rel.yaml");
    std::fs::write(
        &graph,
        "schema_version: 1\nprogram: rel\nescalate_to: person:ana\ngrants: []\nnodes:\n  - {id: fix, owner: \"session:w1\", done: {kind: pr_merged, pr: \"acme/app#7\"}}\n",
    )
    .unwrap();
    let head = "88209b2ea5a1aa039a4025e765faceb7c429006b";
    let mut gh = FakeGh::default();
    gh.answers.insert(
        PR_KEY.into(),
        Some(format!(
            r#"{{"state":"OPEN","mergedAt":null,"reviewDecision":"","createdAt":"2027-01-15T00:00:00Z","headRefOid":"{head}","baseRefName":"main",
              "statusCheckRollup":[{{"name":"ci","conclusion":"SUCCESS"}}],"commits":[],"reviews":[],"comments":[]}}"#
        )),
    );
    gh.answers.insert(
        "api repos/acme/app/rules/branches/main".into(),
        Some(r#"[{"type":"required_status_checks","parameters":{"required_status_checks":[{"context":"ci"}]}}]"#.into()),
    );
    gh.answers.insert(
        "api repos/acme/app/branches/main".into(),
        Some(r#"{"protected":false}"#.into()),
    );
    let queue_key = format!(
        "api graphql -f query={} -F owner=acme -F name=app -F n=7",
        foremain::dag::gh::QUEUE_QUERY
    );
    gh.answers.insert(
        queue_key.clone(),
        Some(r#"{"data":{"repository":{"pullRequest":{"mergeQueueEntry":null}}}}"#.into()),
    );
    let t0 = 1_800_000_000;
    let mut fx = Recorder {
        asks,
        now: t0,
        posts: vec![],
        typed: vec![],
        raised: vec![],
    };
    let mut run = |gh: &mut FakeGh, now: i64| {
        let w = World {
            api: gh,
            relay_root: None,
            bus: vec![],
            reach: sessions(),
            sandbox: Sandbox::Missing,
        };
        let o = PassOpts {
            now,
            act: true,
            write: true,
            recheck: false,
            ttl: 300,
            budget: 20,
            by: "foremain dag@host-a".into(),
        };
        pass(&graph, &state, w, &mut fx, &o).unwrap()
    };

    // The owner says it is queued; GitHub shows no entry.
    foremain::dag::claim(&graph, &state, "fix", "queued", "session:w1", t0).unwrap();
    let r = run(&mut gh, t0 + 1);
    let fix = &r.status.nodes[0];
    assert!(fix.pr.as_ref().unwrap().queue.is_none(), "{fix:?}");
    assert_eq!(fix.claim.as_ref().unwrap().verified, Some(false));
    assert_eq!(
        fix.surprise.as_ref().unwrap().class,
        foremain_workgraph::surprise::Class::ClaimedNotVerified
    );

    // Queued: the entry is in the facts and `dag drift --node` names it.
    gh.answers.insert(
        queue_key,
        Some(r#"{"data":{"repository":{"pullRequest":{"mergeQueueEntry":{"position":2,"state":"AWAITING_CHECKS","enqueuedAt":"2027-01-15T01:00:00Z"}}}}}"#.into()),
    );
    let r = run(&mut gh, t0 + 600);
    let fix = &r.status.nodes[0];
    let q = fix
        .pr
        .as_ref()
        .unwrap()
        .queue
        .clone()
        .expect("the queue entry");
    assert_eq!((q.position, q.state.as_str()), (2, "AWAITING_CHECKS"));
    assert_eq!(fix.claim.as_ref().unwrap().verified, Some(true));
    assert!(
        fix.surprise
            .as_ref()
            .is_none_or(|s| s.class != foremain_workgraph::surprise::Class::ClaimedNotVerified)
    );
    let text = foremain_workgraph::surprise::explain(&r.status, "fix").unwrap();
    assert!(
        text.contains("queue:  acme/app#7 at position 2 (AWAITING_CHECKS)"),
        "{text}"
    );
}

#[test]
fn a_ready_for_review_post_at_a_red_head_is_recorded_once_and_ready_but_red() {
    let t = tempfile::tempdir().unwrap();
    let state = t.path().join("state");
    let asks = t.path().join("asks");
    std::fs::create_dir_all(&asks).unwrap();
    let graph = t.path().join("rel.yaml");
    std::fs::write(
        &graph,
        "schema_version: 1\nprogram: rel\nescalate_to: person:ana\ngrants: []\nnodes:\n  - {id: fix, owner: \"session:w1\", done: {kind: pr_merged, pr: \"acme/app#7\"}}\n",
    )
    .unwrap();
    let head = "88209b2ea5a1aa039a4025e765faceb7c429006b";
    let mut gh = FakeGh::default();
    gh.answers.insert(
        PR_KEY.into(),
        Some(format!(
            r#"{{"state":"OPEN","mergedAt":null,"reviewDecision":"","createdAt":"2027-01-15T00:00:00Z","headRefOid":"{head}","baseRefName":"main",
              "statusCheckRollup":[{{"name":"ci","conclusion":"FAILURE"}}],"commits":[],"reviews":[],"comments":[]}}"#
        )),
    );
    gh.answers.insert(
        "api repos/acme/app/rules/branches/main".into(),
        Some(r#"[{"type":"required_status_checks","parameters":{"required_status_checks":[{"context":"ci"}]}}]"#.into()),
    );
    gh.answers.insert(
        "api repos/acme/app/branches/main".into(),
        Some(r#"{"protected":false}"#.into()),
    );
    let t0 = 1_800_000_000;
    let mut fx = Recorder {
        asks,
        now: t0,
        posts: vec![],
        typed: vec![],
        raised: vec![],
    };
    let post = foremain_core::bus::Event {
        id: "01JREADY".into(),
        ts: "2027-01-15T00:30:00Z".into(),
        agent: "w1".into(),
        msg: format!("READY FOR REVIEW #7 head {head}"),
        ..Default::default()
    };
    let mut run = |gh: &mut FakeGh, bus: Vec<foremain_core::bus::Event>, now: i64| {
        let w = World {
            api: gh,
            relay_root: None,
            bus,
            reach: sessions(),
            sandbox: Sandbox::Missing,
        };
        let o = PassOpts {
            now,
            act: true,
            write: true,
            recheck: false,
            ttl: 300,
            budget: 20,
            by: "foremain dag@host-a".into(),
        };
        pass(&graph, &state, w, &mut fx, &o).unwrap()
    };
    let claims = state_dir(&state, "rel").join("claims.jsonl");
    // The second pass reads the same bus message again, as it does when the
    // bus offset failed to advance: it is still recorded once.
    for (bus, now) in [(vec![post.clone()], t0), (vec![post], t0 + 600)] {
        let r = run(&mut gh, bus, now);
        let fix = &r.status.nodes[0];
        let c = fix.claim.as_ref().expect("the posted claim");
        assert_eq!(
            (c.claim.stage.as_str(), c.claim.head.as_str()),
            ("green", head)
        );
        assert_eq!(c.claim.read, "bus 01JREADY");
        assert_eq!(c.verified, Some(false));
        assert_eq!(
            fix.surprise.as_ref().unwrap().class,
            foremain_workgraph::surprise::Class::ReadyButRed
        );
        let lines = std::fs::read_to_string(&claims).unwrap();
        assert_eq!(lines.lines().count(), 1, "{lines}");
    }
}

#[test]
fn an_unacked_order_is_typed_again_once_then_raised_once() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    let asks = dir.path().join("asks");
    std::fs::create_dir_all(&asks).unwrap();
    let graph = dir.path().join("ord.yaml");
    std::fs::write(
        &graph,
        "schema_version: 1\nprogram: ord\nescalate_to: person:ana\ngrants: [wake, raise]\ndefaults: {ack_within: 2m, quiet: 3h}\nnodes:\n  - {id: fix, title: fix the bug, owner: \"session:w1\", done: {kind: manual, approver: \"person:ana\"}}\n",
    )
    .unwrap();
    let t0 = 1_800_000_000;
    let mut fx = Recorder {
        asks,
        now: t0,
        posts: vec![],
        typed: vec![],
        raised: vec![],
    };
    foremain::dag::order(
        &graph,
        &state,
        "fix",
        None,
        None,
        "person:ana",
        t0,
        &sessions(),
        &mut fx,
    )
    .unwrap();
    let run = |fx: &mut Recorder, now: i64| {
        let mut gh = FakeGh::default();
        let world = World {
            api: &mut gh,
            relay_root: None,
            bus: vec![],
            reach: sessions(),
            sandbox: Sandbox::Missing,
        };
        let opts = PassOpts {
            now,
            act: true,
            write: true,
            recheck: false,
            ttl: 300,
            budget: 5,
            by: "test".into(),
        };
        pass(&graph, &state, world, fx, &opts).unwrap()
    };
    let claims = state_dir(&state, "ord").join("claims.jsonl");
    let typed_again = |fx: &Recorder| {
        fx.typed
            .iter()
            .filter(|(pane, text)| pane == "work:2" && text.contains("delivered again"))
            .count()
    };

    run(&mut fx, t0 + 60);
    assert_eq!(typed_again(&fx), 0);
    // Past ack_within: typed again once, and recorded as a re-delivery.
    run(&mut fx, t0 + 180);
    run(&mut fx, t0 + 200);
    assert_eq!(typed_again(&fx), 1, "{:?}", fx.typed);
    let lines = std::fs::read_to_string(&claims).unwrap();
    assert_eq!(lines.lines().count(), 2, "{lines}");
    assert!(
        lines
            .lines()
            .nth(1)
            .unwrap()
            .contains(&format!("\"remedy\":\"redeliver@{t0}\"")),
        "{lines}"
    );
    // The re-delivery goes unacknowledged too: one ask, nothing typed.
    run(&mut fx, t0 + 400);
    run(&mut fx, t0 + 500);
    assert_eq!(typed_again(&fx), 1);
    assert_eq!(fx.raised.len(), 1, "{:?}", fx.raised);
}

#[test]
fn a_silent_node_whose_owner_is_down_goes_to_a_live_lane_member_without_a_wake() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    let asks = dir.path().join("asks");
    std::fs::create_dir_all(&asks).unwrap();
    let graph = dir.path().join("down.yaml");
    std::fs::write(
        &graph,
        "schema_version: 1\nprogram: down\nescalate_to: person:ana\ngrants: [wake, reassign, raise]\nlanes: {fixers: [\"session:w0\", \"session:w1\"]}\ndefaults: {quiet: 2m}\nnodes:\n  - {id: fix, title: fix the bug, owner: \"session:w0\", lane: fixers, reassign: true, done: {kind: manual, approver: \"person:ana\"}}\n",
    )
    .unwrap();
    let t0 = 1_800_000_000;
    let mut fx = Recorder {
        asks,
        now: t0,
        posts: vec![],
        typed: vec![],
        raised: vec![],
    };
    let mut reach = sessions();
    reach[0].state = WorkerState::Down;
    reach[0].pane = Some("work:1".into());
    let mut run = |now: i64| {
        let mut gh = FakeGh::default();
        let world = World {
            api: &mut gh,
            relay_root: None,
            bus: vec![],
            reach: reach.clone(),
            sandbox: Sandbox::Missing,
        };
        let opts = PassOpts {
            now,
            act: true,
            write: true,
            recheck: false,
            ttl: 300,
            budget: 5,
            by: "test".into(),
        };
        pass(&graph, &state, world, &mut fx, &opts).unwrap()
    };
    run(t0);
    let r = run(t0 + 180);
    assert_eq!(r.status.nodes[0].owner, "session:w1");
    assert!(
        fx.typed.iter().all(|(pane, _)| pane != "work:1"),
        "nothing typed into the down session: {:?}",
        fx.typed
    );
    assert!(
        fx.typed
            .iter()
            .any(|(pane, text)| pane == "work:2" && text.contains("It is yours now")),
        "{:?}",
        fx.typed
    );
    // The old owner is told on the bus it was handed over, for when it is
    // back; it is never woken.
    let to_w0: Vec<&String> = fx
        .posts
        .iter()
        .filter(|(to, _)| to == "session:w0")
        .map(|(_, t)| t)
        .collect();
    assert_eq!(to_w0.len(), 1, "{:?}", fx.posts);
    assert!(to_w0[0].contains("Handed to session:w1"), "{to_w0:?}");
}

#[test]
fn a_graph_that_grants_nothing_posts_nothing_when_an_outcome_changes() {
    for (grants, want) in [("[]", false), ("[wake]", true)] {
        let t = tempfile::tempdir().unwrap();
        let state = t.path().join("state");
        let asks = t.path().join("asks");
        std::fs::create_dir_all(&asks).unwrap();
        let graph = t.path().join("rel.yaml");
        std::fs::write(
            &graph,
            format!(
                "schema_version: 1\nprogram: rel\nescalate_to: person:ana\ngrants: {grants}\ndefaults: {{quiet: 30m}}\nnodes:\n  - {{id: fix, owner: \"session:w1\", done: {{kind: manual, approver: \"person:ana\"}}}}\n"
            ),
        )
        .unwrap();
        let t0 = 1_800_000_000;
        let mut fx = Recorder {
            asks,
            now: t0,
            posts: vec![],
            typed: vec![],
            raised: vec![],
        };
        for now in [t0, t0 + 31 * 60] {
            let mut gh = FakeGh::default();
            let w = World {
                api: &mut gh,
                relay_root: None,
                bus: vec![],
                reach: sessions(),
                sandbox: Sandbox::Missing,
            };
            let o = PassOpts {
                now,
                act: true,
                write: true,
                recheck: false,
                ttl: 300,
                budget: 20,
                by: "foremain dag@host-a".into(),
            };
            pass(&graph, &state, w, &mut fx, &o).unwrap();
        }
        let audit = std::fs::read_to_string(state.join("dag/rel/audit.jsonl")).unwrap();
        assert!(audit.contains("\"what\":\"outcome\""), "{audit}");
        let summary = fx
            .posts
            .iter()
            .any(|(to, text)| to.is_empty() && text.starts_with("[dag rel]"));
        assert_eq!(summary, want, "grants {grants}: {:?}", fx.posts);
    }
}
