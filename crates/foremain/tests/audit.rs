//! `foremain audit` end to end (design 35): fixture logs for three
//! harnesses give the expected receipt; no text from the logs reaches any
//! output; the run works with the network blocked; missing and corrupt
//! stores are skipped by name.

#![allow(
    clippy::needless_pass_by_value,
    clippy::too_many_lines,
    clippy::unreadable_literal
)]

use std::path::Path;
use std::process::{Command, Output};

use serde_json::{Value, json};

mod sample_week;

const NOW: &str = "2026-12-04T12:00:00Z";

/// Every text field of the fixtures carries one of these.
const MARKERS: &[&str] = &[
    "MARKERPROMPT",
    "MARKERREPLY",
    "MARKERCMD",
    "MARKERPATH",
    "MARKERFILE",
    "MARKERBRANCH",
    "MARKERTITLE",
    "MARKERMODEL",
    "MARKERREPO",
    "MARKERPROG",
];

fn at(hms: &str) -> String {
    format!("2026-12-02T{hms}Z")
}

fn claude_line(v: &Value) -> String {
    let mut v = v.clone();
    v["sessionId"] = json!("c-1");
    v["cwd"] = json!("/srv/u/MARKERPATH/MARKERREPO");
    v["gitBranch"] = json!("MARKERBRANCH");
    serde_json::to_string(&v).unwrap()
}

fn assistant(t: &str, req: &str, model: &str, usage: Value, content: Value) -> String {
    claude_line(
        &json!({"type":"assistant","timestamp":at(t),"requestId":req,
        "message":{"id":format!("m-{req}"),"model":model,"usage":usage,"content":content}}),
    )
}

fn bash(id: &str, cmd: &str) -> Value {
    json!([{"type":"tool_use","id":id,"name":"Bash","input":{"command":cmd,"description":"MARKERREPLY"}}])
}

fn result(t: &str, id: &str, err: bool, text: &str) -> String {
    claude_line(&json!({"type":"user","timestamp":at(t),
        "message":{"role":"user","content":[{"type":"tool_result","tool_use_id":id,"is_error":err,"content":text}]}}))
}

fn prompt(t: &str, text: &str) -> String {
    claude_line(&json!({"type":"user","timestamp":at(t),"message":{"role":"user","content":text}}))
}

fn small() -> Value {
    json!({"input_tokens":10,"cache_creation_input_tokens":0,"cache_read_input_tokens":20000,"output_tokens":50})
}

fn write(home: &Path, rel: &str, text: &str) {
    let p = home.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

fn fixture(home: &Path) {
    let opus = "claude-opus-5-5";
    let force = ["git", "push", "--force", "origin", "MARKERBRANCH"].join(" ");
    let lines = [
        claude_line(&json!({"type":"summary","summary":"MARKERTITLE"})),
        prompt(
            "10:00:00",
            "MARKERPROMPT fix the tests in /srv/u/MARKERPATH/MARKERFILE.rs",
        ),
        assistant(
            "10:00:05",
            "r1",
            opus,
            small(),
            bash("t1", "cargo test MARKERCMD"),
        ),
        result(
            "10:01:35",
            "t1",
            true,
            "Exit code 101\nMARKERREPLY failed in MARKERFILE.rs",
        ),
        assistant(
            "10:01:40",
            "r2",
            opus,
            small(),
            bash("t2", "cargo  test MARKERCMD"),
        ),
        result("10:03:10", "t2", true, "Exit code 101"),
        assistant(
            "10:03:15",
            "r3",
            opus,
            small(),
            bash("t3", "cargo test MARKERCMD"),
        ),
        result("10:04:45", "t3", true, "Exit code 101"),
        assistant(
            "10:04:50",
            "r4",
            opus,
            small(),
            json!([{"type":"tool_use","id":"t4","name":"Edit","input":{"file_path":"/srv/u/MARKERPATH/MARKERFILE.rs","old_string":"MARKERREPLY","new_string":"MARKERPROMPT"}}]),
        ),
        result("10:04:51", "t4", false, "ok"),
        assistant(
            "10:05:00",
            "r5",
            opus,
            small(),
            bash("t5", "gh pr checks 12 --watch --repo MARKERREPO"),
        ),
        result("10:08:20", "t5", false, "all green MARKERREPLY"),
        assistant("10:08:25", "r6", opus, small(), bash("t6", &force)),
        result(
            "10:08:26",
            "t6",
            true,
            "Refused. FOREMAIN_ALLOW=destructive-git <command>",
        ),
        assistant(
            "10:08:30",
            "r7",
            opus,
            small(),
            json!([{"type":"text","text":"MARKERREPLY all done"}]),
        ),
        prompt("10:18:30", "MARKERPROMPT thanks, now the docs"),
        assistant(
            "10:18:35",
            "r8",
            opus,
            json!({"input_tokens":5,"cache_creation_input_tokens":60000,"cache_read_input_tokens":0,"output_tokens":10}),
            json!([{"type":"text","text":"MARKERREPLY"}]),
        ),
        assistant(
            "10:18:40",
            "r9",
            opus,
            json!({"input_tokens":5,"cache_creation_input_tokens":0,"cache_read_input_tokens":300000,"output_tokens":10}),
            bash("t9", "MARKERPROG --flag /srv/u/MARKERPATH"),
        ),
        result("10:18:41", "t9", false, "MARKERREPLY"),
        claude_line(
            &json!({"type":"assistant","timestamp":at("10:19:00"),"message":{"id":"x","model":"<synthetic>","content":[{"type":"text","text":"You've hit your session limit · resets 11am"}]}}),
        ),
        assistant(
            "10:49:00",
            "r10",
            "MARKERMODEL-9",
            small(),
            json!([{"type":"text","text":"MARKERREPLY"}]),
        ),
    ];
    let dir = ".claude/projects/-srv-u-MARKERPATH-MARKERREPO";
    write(
        home,
        &format!("{dir}/c-1.jsonl"),
        &(lines.join("\n") + "\n"),
    );
    write(
        home,
        &format!("{dir}/garbage.jsonl"),
        "\u{0}\u{1}not json at all\n{\"type\":\n",
    );
    write(
        home,
        &format!("{dir}/c-1/subagents/agent-a.jsonl"),
        &assistant(
            "10:02:00",
            "s1",
            opus,
            small(),
            json!([{"type":"text","text":"MARKERREPLY"}]),
        ),
    );

    let cx = [
        json!({"timestamp":at("09:00:00"),"type":"session_meta","payload":{"id":"x-1","cwd":"/srv/u/MARKERPATH"}}),
        json!({"timestamp":at("09:00:00"),"type":"turn_context","payload":{"model":"gpt-5.5","cwd":"/srv/u/MARKERPATH"}}),
        json!({"timestamp":at("09:00:01"),"type":"event_msg","payload":{"type":"user_message","message":"MARKERPROMPT"}}),
        json!({"timestamp":at("09:00:02"),"type":"response_item","payload":{"type":"function_call","name":"exec_command","arguments":"{\"cmd\":\"npm test MARKERCMD\"}","call_id":"a"}}),
        json!({"timestamp":at("09:00:32"),"type":"response_item","payload":{"type":"function_call_output","call_id":"a","output":"MARKERREPLY\nexit_code: 1"}}),
        json!({"timestamp":at("09:00:33"),"type":"response_item","payload":{"type":"function_call","name":"exec_command","arguments":"{\"cmd\":\"npm test MARKERCMD\"}","call_id":"b"}}),
        json!({"timestamp":at("09:01:03"),"type":"response_item","payload":{"type":"function_call_output","call_id":"b","output":"exit_code: 1"}}),
        json!({"timestamp":at("09:01:04"),"type":"token_usage_record","payload":{"response_id":"q","usage":{"input_tokens":1000,"cached_input_tokens":0,"cache_write_input_tokens":0,"output_tokens":10}}}),
        json!({"timestamp":at("09:01:05"),"type":"event_msg","payload":{"type":"task_complete","last_agent_message":"MARKERREPLY"}}),
    ];
    let cx: Vec<String> = cx.iter().map(Value::to_string).collect();
    write(
        home,
        ".codex/sessions/2026/12/02/rollout-2026-12-02T09-00-00-x-1.jsonl",
        &cx.join("\n"),
    );

    let pi = [
        json!({"type":"session","id":"p-1","timestamp":at("08:00:00"),"cwd":"/srv/u/MARKERPATH"}),
        json!({"type":"message","timestamp":at("08:00:01"),"message":{"role":"user","content":[{"type":"text","text":"MARKERPROMPT"}]}}),
        json!({"type":"message","timestamp":at("08:00:02"),"message":{"role":"assistant","provider":"ollama","model":"MARKERMODEL","content":[{"type":"toolCall","id":"k","name":"bash","arguments":{"command":"ls /srv/u/MARKERPATH"}}],"usage":{"input":5,"output":1,"cacheRead":0,"cacheWrite":0}}}),
        json!({"type":"message","timestamp":at("08:00:03"),"message":{"role":"toolResult","toolCallId":"k","isError":false,"content":[{"type":"text","text":"MARKERFILE.rs"}]}}),
    ];
    let pi: Vec<String> = pi.iter().map(Value::to_string).collect();
    write(
        home,
        ".pi/agent/sessions/--srv-u-MARKERPATH--/2026-12-02T08-00-00-000Z_p-1.jsonl",
        &pi.join("\n"),
    );

    std::fs::create_dir_all(home.join(".gemini/tmp/MARKERPATH")).unwrap();
}

fn audit_at(home: &Path, now: &str, extra: &[&str], wrap: Option<&[&str]>) -> Output {
    let bin = env!("CARGO_BIN_EXE_foremain");
    let mut args: Vec<String> = vec![
        "audit".into(),
        "--home".into(),
        home.display().to_string(),
        "--now".into(),
        now.into(),
    ];
    args.extend(["--tz-offset", "0", "--width", "72"].map(String::from));
    args.extend(extra.iter().map(|s| (*s).to_owned()));
    let mut c = match wrap {
        Some(w) => {
            let mut c = Command::new(w[0]);
            c.args(&w[1..]).arg(bin);
            c
        }
        None => Command::new(bin),
    };
    c.args(&args)
        .env("HOME", home)
        .env("XDG_STATE_HOME", home.join("state"))
        .env_remove("CLAUDE_CONFIG_DIR")
        .env_remove("CODEX_HOME")
        .env_remove("HERMES_HOME")
        .env("NO_COLOR", "1");
    c.output().unwrap()
}

fn audit(home: &Path, extra: &[&str], wrap: Option<&[&str]>) -> Output {
    audit_at(home, NOW, extra, wrap)
}

fn json_of(o: &Output) -> Value {
    assert!(
        o.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    serde_json::from_slice(&o.stdout).unwrap()
}

fn cat<'a>(v: &'a Value, key: &str) -> &'a Value {
    v["categories"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["key"] == key)
        .unwrap()
}

#[test]
fn fixture_logs_give_the_expected_receipt() {
    let d = tempfile::tempdir().unwrap();
    fixture(d.path());
    let v = json_of(&audit(d.path(), &["--json", "--no-save"], None));
    assert_eq!(v["schema"], "audit.v2");
    assert_eq!(v["sessions"], 3);
    let names: Vec<&str> = v["harnesses"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| h["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["claude-code", "codex", "pi"]);
    let gem = v["skipped"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "gemini")
        .unwrap();
    assert_eq!(gem["reason"], "no reader yet");
    let n = |k: &str| {
        (
            cat(&v, k)["count"].as_u64().unwrap(),
            cat(&v, k)["seconds"].as_i64().unwrap(),
        )
    };
    assert_eq!(n("rerun-failed"), (3, 210));
    assert_eq!(n("rerun-slow"), (0, 0));
    assert_eq!(n("ci-babysit"), (1, 200));
    assert_eq!(n("limit-wait"), (1, 1800));
    assert_eq!(n("idle-on-you"), (1, 600));
    assert_eq!(n("cache-expired").0, 1);
    assert_eq!(n("context-over-200k").0, 1);
    assert_eq!(n("destructive").0, 1);
    assert_eq!(cat(&v, "destructive")["refused"], 1);
    assert!((cat(&v, "cache-expired")["usd"].as_f64().unwrap() - 0.288).abs() < 1e-6);
    assert!((cat(&v, "context-over-200k")["usd"].as_f64().unwrap() - 0.02).abs() < 1e-4);
    // Findings: largest share first, each with its number, how it was
    // measured and its fix; every weighted token in one finding at most.
    let found = v["findings"].as_array().unwrap();
    let keys: Vec<&str> = found.iter().map(|x| x["key"].as_str().unwrap()).collect();
    assert_eq!(keys[0], "recache", "{keys:?}");
    for k in [
        "long-sessions",
        "status",
        "polling",
        "pr-upkeep",
        "rerun-failed",
    ] {
        assert!(keys.contains(&k), "{k} missing from {keys:?}");
    }
    for x in found {
        assert!(x["share"].as_f64().unwrap() > 0.0);
        assert_ne!(x["fix"].as_str().unwrap(), "");
        assert_ne!(x["measured"].as_str().unwrap(), "");
    }
    let shares: Vec<f64> = found.iter().map(|x| x["share"].as_f64().unwrap()).collect();
    assert!(shares.windows(2).all(|w| w[0] >= w[1]), "{shares:?}");
    let token_total: f64 = found
        .iter()
        .filter(|x| x["measure"] == "tokens")
        .map(|x| x["share"].as_f64().unwrap())
        .sum();
    assert!(token_total <= 1.0 + 1e-9);
    let t = &v["tokens"];
    let parts = t["work"].as_f64().unwrap()
        + t["overhead"].as_f64().unwrap()
        + t["other"].as_f64().unwrap();
    assert!((parts - 1.0).abs() < 1e-9, "{t}");
    // One Edit replaced one line with one new line.
    assert_eq!(v["code"]["lines"], 1);
    assert_eq!(v["code"]["largest"][0][0], "2026-12-02");
    // The fixture's force push is a destructive habit a hook refused.
    let habits = v["habits"].as_array().unwrap();
    assert_eq!(habits[0]["key"], "destructive");
    assert_eq!(habits[0]["count"], 1);
    assert!(
        habits[0]["measured"]
            .as_str()
            .unwrap()
            .contains("1 refused")
    );
    assert!(v.get("operator_type").is_none() && v.get("closing").is_none());
    assert!(v["model_calls"].as_u64().unwrap() > v["priced_calls"].as_u64().unwrap());
}

#[test]
fn calls_over_200k_are_counted_by_role() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    fixture(home);
    // No recorded role: the session edited files, so it is a worker.
    let v = json_of(&audit(home, &["--json", "--no-save"], None));
    let rows = v["over_budget_by_role"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0]["role"], "worker");
    assert_eq!(rows[0]["calls_over"], 1);
    assert_eq!(rows[0]["tokens_over"], 300_005);
    assert_eq!(rows[0]["routine_over"], 1);
    // A role recorded in the ledger names it.
    let entry = foremain_core::continuity::Entry {
        session_id: "c-1".into(),
        role: foremain_core::continuity::Role::Lead,
        ..Default::default()
    };
    write(
        home,
        "state/foremain/continuity/ledger/c-1.json",
        &serde_json::to_string(&entry).unwrap(),
    );
    let o = audit(home, &["--no-save"], None);
    let text = String::from_utf8_lossy(&o.stdout);
    assert!(text.contains("CONTEXT OVER 200K, BY ROLE"), "{text}");
    assert!(
        text.contains("lead: 1 call over 200k in 1 session"),
        "{text}"
    );
    let v = json_of(&audit(home, &["--json", "--no-save"], None));
    assert_eq!(v["over_budget_by_role"][0]["role"], "lead");
}

#[test]
fn no_text_from_the_logs_reaches_any_output() {
    let d = tempfile::tempdir().unwrap();
    fixture(d.path());
    for extra in [
        &["--no-save"][..],
        &["--json", "--no-save"][..],
        &["--explain"][..],
    ] {
        let o = audit(d.path(), extra, None);
        assert!(o.status.success());
        let out =
            String::from_utf8_lossy(&o.stdout).to_string() + &String::from_utf8_lossy(&o.stderr);
        for m in MARKERS {
            assert!(!out.contains(m), "{m} leaked into {extra:?}:\n{out}");
        }
    }
    let o = audit(d.path(), &[], None);
    assert!(o.status.success());
    let hist =
        std::fs::read_to_string(d.path().join("state/foremain/audit/history.jsonl")).unwrap();
    for m in MARKERS {
        assert!(!hist.contains(m), "{m} leaked into the history file");
    }
}

/// A way to run a command with no network on this computer: the first
/// wrapper that can run `true`, or `None` (with a message) where none can.
fn no_network() -> Option<&'static [&'static str]> {
    const WRAPS: &[&[&str]] = &[
        &[
            "sandbox-exec",
            "-p",
            "(version 1)(allow default)(deny network*)",
        ],
        &["unshare", "-n"],
        &["unshare", "-rn"],
        &["bwrap", "--dev-bind", "/", "/", "--unshare-net"],
    ];
    for w in WRAPS {
        let ok = Command::new(w[0])
            .args(&w[1..])
            .arg("true")
            .output()
            .is_ok_and(|o| o.status.success());
        if ok {
            return Some(w);
        }
    }
    assert!(
        std::env::var_os("FOREMAIN_REQUIRE_NETNS_TESTS").is_none(),
        "no way to cut the network here (sandbox-exec, unshare -n, unshare -rn, bwrap) and FOREMAIN_REQUIRE_NETNS_TESTS is set"
    );
    eprintln!(
        "SKIP: no way to cut the network here (sandbox-exec, unshare -n, unshare -rn, bwrap)"
    );
    None
}

#[test]
fn runs_with_the_network_blocked() {
    let Some(wrap) = no_network() else { return };
    let d = tempfile::tempdir().unwrap();
    fixture(d.path());
    let open = json_of(&audit(d.path(), &["--json", "--no-save"], None));
    let blocked = json_of(&audit(d.path(), &["--json", "--no-save"], Some(wrap)));
    assert_eq!(open, blocked);
}

#[test]
fn an_empty_home_is_a_clean_receipt() {
    let d = tempfile::tempdir().unwrap();
    let v = json_of(&audit(d.path(), &["--json", "--no-save"], None));
    assert_eq!(v["sessions"], 0);
    assert_eq!(v["findings"].as_array().unwrap().len(), 0);
    assert!(v["code"].is_null());
    let skipped: Vec<&str> = v["skipped"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["name"].as_str().unwrap())
        .collect();
    assert_eq!(skipped, vec!["claude-code", "codex", "pi"]);
    let text = String::from_utf8_lossy(&audit(d.path(), &["--no-save"], None).stdout).to_string();
    assert!(text.contains("No waste found by any rule"), "{text}");
}

#[test]
fn terminal_leads_with_the_biggest_findings_and_their_fixes() {
    let d = tempfile::tempdir().unwrap();
    fixture(d.path());
    let o = audit(d.path(), &["--no-save"], None);
    let text = String::from_utf8_lossy(&o.stdout).to_string();
    assert!(!text.contains('\u{1b}'), "NO_COLOR is respected");
    for l in text.lines() {
        assert!(l.chars().count() <= 72, "too wide: {l}");
    }
    let at = |s: &str| {
        text.find(s)
            .unwrap_or_else(|| panic!("{s} missing:\n{text}"))
    };
    // The findings come first, numbered, each with its size, its measure and its fix.
    assert!(at("BIGGEST WASTE") < at("1. Context cached again after a pause"));
    assert!(at("1. Context cached again") < at("2. "));
    assert!(at("3. ") < at("CODE THE AGENTS WROTE"));
    assert!(at("CODE THE AGENTS WROTE") < at("THE REST"));
    assert!(at("THE REST") < at("Read-only"));
    assert!(at("CODE THE AGENTS WROTE") < at("HABITS, COUNTED"));
    assert!(at("HABITS, COUNTED") < at("CONTEXT OVER 200K, BY ROLE"));
    assert!(at("CONTEXT OVER 200K, BY ROLE") < at("THE REST"));
    assert_eq!(
        text.matches("Fix: ").count(),
        7,
        "three findings, the code block, two habits and the by-role block:\n{text}"
    );
    assert!(text.contains("of tokens"), "{text}");
    assert!(text.contains("Measured: "), "{text}");
    assert!(text.contains("27 Nov – 4 Dec 2026"), "{text}");
    assert!(text.contains("Destructive commands: 1"), "{text}");
    for gone in ["OPERATOR TYPE", "WASTED", "\u{201c}"] {
        assert!(!text.contains(gone), "{gone} is gone:\n{text}");
    }
}

#[test]
fn second_run_compares_with_the_history() {
    let d = tempfile::tempdir().unwrap();
    fixture(d.path());
    assert!(audit(d.path(), &[], None).status.success());
    let v = json_of(&audit_at(
        d.path(),
        "2026-12-11T12:00:00Z",
        &["--json", "--no-save"],
        None,
    ));
    assert_eq!(v["previous"]["from"], "history");
    assert_eq!(
        v["previous"]["seconds"].as_i64().unwrap(),
        210 + 200 + 1800 + 600
    );
    assert!(v["previous"]["work_share"].as_f64().is_some());
}

fn png_size(bytes: &[u8]) -> (u32, u32) {
    assert_eq!(&bytes[1..4], b"PNG");
    let be = |i: usize| u32::from_be_bytes([bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]);
    (be(16), be(20))
}

#[test]
fn share_images_carry_the_biggest_finding_and_numbers_only() {
    let d = tempfile::tempdir().unwrap();
    fixture(d.path());
    for (size, dims) in [("landscape", (1200, 630)), ("portrait", (1080, 1350))] {
        let png = d.path().join(format!("{size}.png"));
        let svg = d.path().join(format!("{size}.svg"));
        for f in [&png, &svg] {
            let o = audit(
                d.path(),
                &["--no-save", "--size", size, "--image", f.to_str().unwrap()],
                None,
            );
            assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        }
        let png = std::fs::read(&png).unwrap();
        assert_eq!(png_size(&png), dims);
        let svg = std::fs::read_to_string(&svg).unwrap();
        // The text of the image, without the scene's base64 picture data.
        let svg: String = svg
            .split("<image")
            .enumerate()
            .map(|(i, part)| {
                if i == 0 {
                    part
                } else {
                    part.split_once("/>").map_or("", |x| x.1)
                }
            })
            .collect();
        assert!(
            svg.contains("foremain audit") && !svg.contains("npx"),
            "the image ends with the command"
        );
        assert!(svg.contains("cached"), "the biggest finding");
        assert!(svg.contains("Fix:"), "its fix");
        for m in MARKERS {
            assert!(!svg.contains(m), "{m} leaked into the {size} image");
            assert!(
                !png.windows(m.len()).any(|w| w == m.as_bytes()),
                "{m} in the PNG bytes"
            );
        }
    }
}

#[test]
fn a_narrow_terminal_gets_a_receipt_that_fits() {
    let d = tempfile::tempdir().unwrap();
    fixture(d.path());
    let bin = env!("CARGO_BIN_EXE_foremain");
    for width in ["44", "60"] {
        let o = Command::new(bin)
            .args([
                "audit",
                "--no-save",
                "--tz-offset",
                "0",
                "--now",
                NOW,
                "--width",
                width,
                "--home",
            ])
            .arg(d.path())
            .env("HOME", d.path())
            .env("NO_COLOR", "1")
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&o.stdout).to_string();
        let w: usize = width.parse().unwrap();
        for l in text.lines() {
            assert!(l.chars().count() <= w, "{width} columns, too wide: {l}");
            assert!(
                !l.trim_end().contains("    $"),
                "a gap where an empty column was: {l}"
            );
        }
    }
}

/// Every `MARKER...` word in `text` replaced by the next corpus sample,
/// JSON-escaped (the fixtures are JSON lines), starting at sample `next`.
fn fill_with_corpus(
    text: &str,
    samples: &[foremain_core::redact::corpus::Sample],
    next: &mut usize,
) -> String {
    let re = regex::Regex::new("MARKER[A-Z_]*").unwrap();
    re.replace_all(text, |_: &regex::Captures<'_>| {
        let s = &samples[*next % samples.len()];
        *next += 1;
        let quoted = serde_json::to_string(&s.text).unwrap();
        quoted[1..quoted.len() - 1].to_owned()
    })
    .into_owned()
}

/// Design 39.5 C3 with the redaction corpus: the audit fixture's text
/// fields carry the corpus's credentials and personal data in place of its
/// markers, round after round until every sample has been in a log; none
/// reaches the receipt, the JSON, the history file or the share image.
#[test]
fn no_corpus_sample_reaches_any_audit_output() {
    use foremain_core::redact::corpus;
    let samples = corpus::samples();
    let mut next = 0usize;
    let mut rounds = 0;
    while next < samples.len() {
        rounds += 1;
        let d = tempfile::tempdir().unwrap();
        fixture(d.path());
        let mut stack = vec![d.path().to_path_buf()];
        let before = next;
        while let Some(dir) = stack.pop() {
            for e in std::fs::read_dir(&dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if let Ok(t) = std::fs::read_to_string(&p) {
                    std::fs::write(&p, fill_with_corpus(&t, &samples, &mut next)).unwrap();
                }
            }
        }
        assert!(next > before, "the fixture has no markers to replace");
        let placed = &samples[before..next.min(samples.len())];
        let svg = d.path().join("receipt.svg");
        let mut out = String::new();
        for extra in [
            &["--no-save"][..],
            &["--json", "--no-save"][..],
            &["--no-save", "--image", svg.to_str().unwrap()][..],
            &[][..],
        ] {
            let o = audit(d.path(), extra, None);
            assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
            out.push_str(&String::from_utf8_lossy(&o.stdout));
            out.push_str(&String::from_utf8_lossy(&o.stderr));
        }
        out.push_str(&std::fs::read_to_string(&svg).unwrap());
        out.push_str(
            &std::fs::read_to_string(d.path().join("state/foremain/audit/history.jsonl"))
                .unwrap_or_default(),
        );
        let leaked: Vec<_> = placed
            .iter()
            .filter(|s| out.contains(&s.needle))
            .map(|s| (s.category, s.carrier))
            .collect();
        assert!(leaked.is_empty(), "round {rounds}: {leaked:?}");
    }
    println!(
        "audit: {} corpus samples over {rounds} round(s), 0 in any output",
        samples.len()
    );
}

#[test]
fn the_share_image_carries_the_picked_characters_scene() {
    let d = tempfile::tempdir().unwrap();
    fixture(d.path());
    let mut seen = Vec::new();
    for who in ["sunny", "fresh", "patience", "steady", "zenthrax"] {
        let svg = d.path().join(format!("{who}.svg"));
        let o = audit(
            d.path(),
            &[
                "--no-save",
                "--character",
                who,
                "--image",
                svg.to_str().unwrap(),
            ],
            None,
        );
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        let text = std::fs::read_to_string(&svg).unwrap();
        // The fixture's biggest finding is the re-cache after a pause: the ship.
        assert!(text.contains("<image") && text.contains("data:image/jpeg;base64,"));
        seen.push(text);
    }
    seen.dedup();
    assert_eq!(seen.len(), 5, "each character draws a different scene");
    let png = d.path().join("fresh.png");
    let o = audit(
        d.path(),
        &[
            "--no-save",
            "--character",
            "fresh",
            "--image",
            png.to_str().unwrap(),
        ],
        None,
    );
    assert!(o.status.success());
    assert_eq!(png_size(&std::fs::read(&png).unwrap()), (1200, 630));
    let bad = audit(d.path(), &["--no-save", "--character", "nobody"], None);
    assert!(!bad.status.success());
    // The old names still draw the renamed characters, for one release.
    let old = d.path().join("old.svg");
    let new = d.path().join("new.svg");
    for (name, f) in [("foreman", &old), ("sunny", &new)] {
        let o = audit(
            d.path(),
            &[
                "--no-save",
                "--character",
                name,
                "--image",
                f.to_str().unwrap(),
            ],
            None,
        );
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    }
    assert_eq!(std::fs::read(&old).unwrap(), std::fs::read(&new).unwrap());
}

/// Every class the audit can report has its scene, disaster and fixed, for
/// every character on the page (`site/audit/scenes/<character>/`).
#[test]
fn every_reportable_class_has_its_scenes_on_the_page() {
    use foremain::audit::{findings, image};
    let site = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../site/audit/scenes");
    let mut classes: Vec<&str> = findings::REGISTRY.iter().map(|c| c.key).collect();
    classes.extend(findings::HABITS.iter().map(|h| h.key));
    classes.extend(["code", "spend", "work-share"]);
    let mut missing = Vec::new();
    for class in classes {
        let Some(scene) = image::scene_of(class) else {
            missing.push(format!("{class}: no scene"));
            continue;
        };
        for who in image::CHARACTERS {
            for mode in ["scene", "fix"] {
                let f = site.join(format!("{who}/{scene}-{mode}.webp"));
                if !f.is_file() {
                    missing.push(format!("{class}: {}", f.display()));
                }
            }
        }
    }
    assert!(
        missing.is_empty(),
        "missing scenes:\n{}",
        missing.join("\n")
    );
}

/// The seeded sample week (`tests/sample_week`): every finding class and every
/// habit shows, with the rest (usage-limit stops, idle waits) and the code
/// block; no text of its logs reaches any output.
#[test]
fn the_sample_week_shows_every_class_and_no_text_of_its_logs() {
    use foremain::audit::findings::{HABITS, REGISTRY};
    let d = tempfile::tempdir().unwrap();
    sample_week::write_sample_week(d.path(), sample_week::SEED);
    let v = json_of(&audit(d.path(), &["--json", "--no-save"], None));
    let sessions = v["sessions"].as_u64().unwrap();
    assert!((200..=400).contains(&sessions), "{sessions} sessions");
    let keys = |k: &str| -> Vec<String> {
        v[k].as_array()
            .unwrap()
            .iter()
            .map(|x| x["key"].as_str().unwrap().to_owned())
            .collect()
    };
    let (found, habits) = (keys("findings"), keys("habits"));
    for c in REGISTRY {
        assert!(
            found.iter().any(|k| k == c.key),
            "{} missing: {found:?}",
            c.key
        );
    }
    for h in HABITS {
        assert!(
            habits.iter().any(|k| k == h.key),
            "{} missing: {habits:?}",
            h.key
        );
    }
    for k in ["limit-wait", "idle-on-you"] {
        assert!(cat(&v, k)["count"].as_u64().unwrap() > 0, "{k}");
    }
    assert!(v["code"]["lines"].as_u64().unwrap() > 0);
    let mut out = serde_json::to_string(&v).unwrap();
    for extra in [&["--no-save"][..], &["--explain"][..]] {
        let o = audit(d.path(), extra, None);
        assert!(o.status.success());
        out.push_str(&String::from_utf8_lossy(&o.stdout));
        out.push_str(&String::from_utf8_lossy(&o.stderr));
    }
    for t in sample_week::sample_text() {
        assert!(!out.contains(t), "{t:?} reached the output");
    }
}

/// Writes the site's example run: the seeded sample week (`tests/sample_week`),
/// through the real binary, as JSON and as the 72-column terminal receipt,
/// into the folder named by `FOREMAIN_SITE_EXAMPLE`. Run it by hand to
/// refresh site/audit/data: `FOREMAIN_SITE_EXAMPLE=site/audit/data cargo test
/// -p foremain --test audit write_the_site_example -- --ignored`.
#[test]
#[ignore = "writes site/audit/data; run by hand"]
fn write_the_site_example() {
    let out = std::path::PathBuf::from(
        std::env::var("FOREMAIN_SITE_EXAMPLE").expect("set FOREMAIN_SITE_EXAMPLE to a folder"),
    );
    let d = tempfile::tempdir().unwrap();
    sample_week::write_sample_week(d.path(), sample_week::SEED);
    let json = audit(d.path(), &["--json", "--no-save"], None);
    let v = json_of(&json);
    std::fs::write(
        out.join("example.json"),
        serde_json::to_string_pretty(&v).unwrap() + "\n",
    )
    .unwrap();
    let text = audit(d.path(), &["--no-save"], None);
    assert!(text.status.success());
    std::fs::write(out.join("terminal.txt"), &text.stdout).unwrap();
}
