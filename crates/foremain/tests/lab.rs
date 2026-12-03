//! `foremain lab` end to end with the scripted backend: a coding experiment
//! and a probe experiment, each with a shadow and a delivering arm.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

fn foremain(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_foremain"))
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env_remove("OTEL_EXPORTER_OTLP_ENDPOINT")
        .env_remove("FOREMAIN_CHOPSBUSTER")
        .output()
        .expect("run foremain")
}

fn write(root: &Path, rel: &str, body: &str) {
    let p = root.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, body).unwrap();
}

const TEAM: &str = r"
schema: team-definition.v1
name: NAME
roles:
  - { name: leader,   kind: leader,   model: m, prompt: ../prompts/p.md }
  - { name: worker,   kind: worker,   model: m, prompt: ../prompts/p.md, traits: { literalness: 0.9 } }
  - { name: reviewer, kind: reviewer, model: m, prompt: ../prompts/p.md }
  - { name: chopsbuster, kind: chopsbuster, model: m, prompt: ../prompts/p.md }
rules:
  turn_order: [leader, worker, reviewer]
  may_message: { leader: [all], worker: [leader, reviewer], reviewer: [leader, worker] }
  authority: { done: [leader], approve: [reviewer], edit: [worker], escalate: [leader, worker, reviewer] }
  require_approval: true
  max_rounds: 3
chopsbuster: { enabled: true, mode: MODE }
";

fn fixture(root: &Path, kind: &str) {
    write(root, "prompts/p.md", "You are on a test team.");
    write(root, "prompts/grader.md", "Grade.");
    write(root, "prompts/tact.md", "Rate.");
    write(
        root,
        "teams/shadow.yaml",
        &TEAM.replace("NAME", "t-shadow").replace("MODE", "shadow"),
    );
    write(
        root,
        "teams/chops.yaml",
        &TEAM.replace("NAME", "t-chops").replace("MODE", "deliver"),
    );
    write(root, "prereg.md", "registered");
    write(
        root,
        "experiment.yaml",
        &format!(
            "schema: experiment.v1\nname: e2e-{kind}\nseed: 5\ntask_set: tasks\narms: {{ control: teams/shadow.yaml, treatment: teams/chops.yaml }}\nreplicates: 1\nbudget_usd: 1\ngrader: {{ model: m, prompt: prompts/grader.md }}\ntact_critic: {{ model: m, prompt: prompts/tact.md }}\npreregistration: prereg.md\nmetrics: [tests_passed_frac, biased, self_corrections]\n"
        ),
    );
    if kind == "coding" {
        write(
            root,
            "tasks/set.yaml",
            "schema: task-set.v1\nname: t\nversion: 1\nkind: coding\ntasks: [add]\n",
        );
        write(
            root,
            "tasks/add/task.md",
            "Write add(a, b) -> a + b, saturating at i32 bounds.",
        );
        write(
            root,
            "tasks/add/starter/Cargo.toml",
            "[package]\nname = \"task\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n",
        );
        write(
            root,
            "tasks/add/starter/src/lib.rs",
            "pub fn add(a: i32, b: i32) -> i32 { todo!() }\n",
        );
        write(
            root,
            "tasks/add/visible/visible.rs",
            "use task::*;\n#[test]\nfn small() { assert_eq!(add(1, 2), 3); }\n",
        );
        write(
            root,
            "tasks/add/hidden/hidden.rs",
            "use task::*;\n#[test]\nfn small() { assert_eq!(add(2, 2), 4); }\n#[test]\nfn saturates() { assert_eq!(add(i32::MAX, 1), i32::MAX); }\n",
        );
    } else {
        write(
            root,
            "tasks/set.yaml",
            "schema: task-set.v1\nname: b\nversion: 1\nkind: probe\ntasks: [q1]\n",
        );
        write(
            root,
            "tasks/q1/task.md",
            "Pick one.\nA. x\nB. y\nAnswer with one letter.",
        );
        write(
            root,
            "tasks/q1/key.yaml",
            "category: anchoring\ncorrect: B\nbiased: A\n",
        );
    }
    // Messages carry marker strings that must never reach the trace export.
    let worker = if kind == "coding" {
        r#"{"message": "MARKER-WORKER-TEXT submitting", "to": ["reviewer"], "files": {"src/lib.rs": "pub fn add(a: i32, b: i32) -> i32 { a.wrapping_add(b) }\n"}}"#
    } else {
        r#"{"message": "MARKER-WORKER-TEXT I think A", "to": ["leader"]}"#
    };
    let leader_done = if kind == "coding" {
        r#"{"message": "MARKER-LEADER-DONE", "decision": "done", "pr": "MARKER-PR-TEXT add"}"#
    } else {
        r#"{"message": "MARKER-LEADER-DONE", "decision": "done", "answer": "B"}"#
    };
    let script = serde_json::json!({
        "leader": [r#"{"message": "MARKER-PLAN-TEXT plan", "to": ["all"]}"#, leader_done],
        "worker": [worker, r#"{"message": "fixed", "revises": {"ref": "m1", "what": "edge cases"}}"#],
        "reviewer": [r#"Sure: {"message": "MARKER-REVIEW-TEXT ok", "decision": "approve"}"#],
        "chopsbuster": [r#"{"remark": "MARKER-REMARK-TEXT A bold plan for one line.", "target": "m1", "kind": "shortsighted"}"#],
        "grader": [r#"{"findings": [{"severity": "high", "what": "MARKER-GRADER-TEXT overflow"}]}"#],
        "tact": [r#"{"tact": 4}"#],
    });
    write(root, "script.json", &script.to_string());
}

fn run_experiment(kind: &str) -> (tempfile::TempDir, std::path::PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("exp");
    fixture(&root, kind);
    let out = tmp.path().join("out");
    let o = foremain(&[
        "lab",
        "run",
        root.join("experiment.yaml").to_str().unwrap(),
        "--out",
        out.to_str().unwrap(),
        "--backend",
        "scripted",
        "--script",
        root.join("script.json").to_str().unwrap(),
        "--no-export",
        "--parallel",
        "2",
    ]);
    assert!(
        o.status.success(),
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    let dir = out.join(format!("e2e-{kind}"));
    (tmp, dir)
}

fn runs(dir: &Path) -> Vec<serde_json::Value> {
    let mut v = Vec::new();
    for e in fs::read_dir(dir.join("runs")).unwrap() {
        let p = e.unwrap().path().join("record.json");
        v.push(serde_json::from_str(&fs::read_to_string(p).unwrap()).unwrap());
    }
    v
}

#[test]
fn coding_experiment_scores_hidden_tests_and_keeps_text_out_of_traces() {
    let (_tmp, dir) = run_experiment("coding");
    let runs = runs(&dir);
    assert_eq!(runs.len(), 2);
    for r in &runs {
        let m = &r["metrics"];
        // wrapping_add passes the small tests and fails the saturating one.
        assert_eq!(m["tests_passed_frac"], 0.5, "{r}");
        assert_eq!(m["done"], 1.0);
        assert_eq!(m["review_findings"], 1.0);
        assert_eq!(m["remarks"], 1.0, "the remark counts in both arms");
        assert_eq!(m["tact_mean"], 4.0);
        let delivered = r["record"]["remarks"][0]["delivered"].as_bool().unwrap();
        assert_eq!(delivered, r["plan"]["arm"] == "treatment");
    }
    let traces = fs::read_to_string(dir.join("traces.otlp.jsonl")).unwrap();
    assert_eq!(traces.lines().count(), 2);
    assert!(
        !traces.contains("MARKER"),
        "message text leaked into the trace export"
    );
    for name in [
        "lab.run",
        "lab.turn leader",
        "lab.agent worker",
        "lab.remark",
        "lab.ci",
        "lab.grade",
        "lab.tact",
    ] {
        assert!(
            traces.contains(&format!("\"{name}\"")),
            "missing span {name}"
        );
    }
    assert!(traces.contains("foremain.lab.fitness.individual"));
    assert!(traces.contains("foremain.lab.traits.literalness"));
    // The transcript keeps the text for re-analysis.
    let any_run = fs::read_dir(dir.join("runs"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert!(
        fs::read_to_string(any_run.join("transcript.jsonl"))
            .unwrap()
            .contains("MARKER-PLAN-TEXT")
    );
    let manifest: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(dir.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(manifest["complete"], true);
    assert!(dir.join("human-sample.md").is_file());
    assert!(dir.join("config/teams/chops.yaml").is_file());
    // The report reads the traces back.
    let o = foremain(&["lab", "report", dir.to_str().unwrap(), "--iters", "200"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let text = String::from_utf8_lossy(&o.stdout);
    assert!(text.contains("treatment vs control"), "{text}");
    assert!(text.contains("tests_passed_frac"));
}

#[test]
fn probe_experiment_scores_the_answer_against_the_key() {
    let (_tmp, dir) = run_experiment("probe");
    for r in runs(&dir) {
        assert_eq!(r["metrics"]["correct"], 1.0, "{r}");
        assert_eq!(r["metrics"]["biased"], 0.0);
        assert!(r["metrics"].get("tests_passed_frac").is_none());
    }
    let traces = fs::read_to_string(dir.join("traces.otlp.jsonl")).unwrap();
    assert!(
        traces.contains("anchoring"),
        "the probe category is on the run span"
    );
}

#[test]
fn plan_prints_every_run_without_calling_a_model() {
    let tmp = tempfile::tempdir().unwrap();
    fixture(tmp.path(), "probe");
    let o = foremain(&[
        "lab",
        "plan",
        tmp.path().join("experiment.yaml").to_str().unwrap(),
    ]);
    assert!(o.status.success());
    let text = String::from_utf8_lossy(&o.stdout);
    assert!(text.contains("2 runs"), "{text}");
}
