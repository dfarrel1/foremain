//! foreleaf stage L1's exit test (docs/foreleaf.md 2.7), with no browser
//! and no person: `build`, `check`, `open` in the background, then `answer
//! plan.html approve=yes send`, after which `open` prints the event and
//! exits 0. A second build gives the same digest. Then each command's
//! refusal and exit code.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

struct Home {
    _dir: tempfile::TempDir,
    root: PathBuf,
}

impl Home {
    fn new() -> Home {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        fs::write(
            root.join("plan.json"),
            r#"{"version": "0.4", "steps": [{"name": "migrate the event store", "risk": "medium"}]}"#,
        )
        .unwrap();
        Home { _dir: dir, root }
    }

    fn cmd(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_foremain"));
        c.args(args)
            .current_dir(&self.root)
            .env_clear()
            .env("HOME", &self.root)
            .env("XDG_CONFIG_HOME", self.root.join("config"))
            .env("XDG_STATE_HOME", self.root.join("state"))
            .env("PATH", std::env::var("PATH").unwrap_or_default());
        c
    }

    fn run(&self, args: &[&str]) -> Output {
        self.cmd(args).output().unwrap()
    }

    fn ok(&self, args: &[&str]) -> String {
        let o = self.run(args);
        assert!(
            o.status.success(),
            "foremain {} exited {:?}\n{}{}",
            args.join(" "),
            o.status.code(),
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8_lossy(&o.stdout).into_owned()
    }

    fn build(&self, out: &str) -> String {
        self.ok(&[
            "leaf",
            "build",
            "--data",
            "plan.json",
            "--template",
            "approve",
            "-o",
            out,
        ])
    }
}

fn digest_of(p: &Path) -> String {
    use sha2::Digest as _;
    format!(
        "sha256:{}",
        hex::encode(sha2::Sha256::digest(fs::read(p).unwrap()))
    )
}

#[test]
fn the_scripted_loop_answers_within_ten_seconds() {
    let start = Instant::now();
    let h = Home::new();
    let built = h.build("plan.html");
    assert!(built.starts_with("plan.html  sha256:"), "{built}");
    assert!(built.contains("3 controls"), "{built}");
    let checked = h.ok(&["leaf", "check", "plan.html"]);
    assert!(checked.contains("3 of 3 data values bound"), "{checked}");

    let open = h
        .cmd(&[
            "leaf",
            "open",
            "plan.html",
            "--port",
            "0",
            "--timeout",
            "20s",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_millis(300));
    h.ok(&["leaf", "answer", "plan.html", "approve=yes", "send"]);
    let out = open.wait_with_output().unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let e: Value = serde_json::from_slice(&out.stdout).unwrap();
    let digest = digest_of(&h.root.join("plan.html"));
    assert_eq!(e["schema"], "leaf.event.v1");
    assert_eq!(e["page"], digest.as_str());
    assert_eq!(e["control"], "send");
    assert_eq!(e["kind"], "submit");
    assert_eq!(e["value"], serde_json::json!({"approve": "yes"}));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("open: http://127.0.0.1:"), "{err}");

    // The same input gives the same bytes.
    h.build("again.html");
    assert_eq!(digest_of(&h.root.join("again.html")), digest);
    // The answer is in the inbox, and a later wait reads it by digest.
    let waited = h.ok(&["leaf", "wait", &digest[..19], "--timeout", "1s"]);
    assert_eq!(
        serde_json::from_str::<Value>(&waited).unwrap()["id"],
        e["id"]
    );
    assert!(
        start.elapsed() < Duration::from_secs(10),
        "{:?}",
        start.elapsed()
    );
}

#[test]
fn refusals_name_their_code_and_fix() {
    let h = Home::new();
    h.build("plan.html");
    let page = fs::read_to_string(h.root.join("plan.html")).unwrap();

    // Bound text that differs from the data.
    let edited = page.replacen(">0.4<", ">0.5<", 1);
    fs::write(h.root.join("edited.html"), &edited).unwrap();
    let o = h.run(&["leaf", "check", "edited.html"]);
    assert_eq!(o.status.code(), Some(1));
    let s = String::from_utf8_lossy(&o.stdout);
    assert!(s.contains("LEAF-012  bound text differs from data"), "{s}");
    assert!(
        s.contains("fix:  foremain leaf build edited.html --rebind"),
        "{s}"
    );
    // --rebind repairs it, and the result checks clean again.
    h.ok(&[
        "leaf",
        "build",
        "edited.html",
        "--rebind",
        "-o",
        "fixed.html",
    ]);
    h.ok(&["leaf", "check", "fixed.html"]);
    assert_eq!(fs::read_to_string(h.root.join("fixed.html")).unwrap(), page);

    // An author's script and an external image.
    let hostile = page.replacen(
        "<body>",
        "<body><script>alert(1)</script><img src=\"https://x.example/a.png\">",
        1,
    );
    fs::write(h.root.join("hostile.html"), hostile).unwrap();
    let s = String::from_utf8_lossy(&h.run(&["leaf", "check", "hostile.html"]).stdout).into_owned();
    assert!(s.contains("LEAF-031") && s.contains("LEAF-032"), "{s}");

    // Not a page.
    fs::write(h.root.join("plain.html"), "<html><body>hi</body></html>").unwrap();
    assert_eq!(h.run(&["leaf", "get", "plain.html"]).status.code(), Some(2));

    // An answer the control does not take.
    let o = h.run(&["leaf", "answer", "plan.html", "approve=maybe"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains("LEAF-050"));

    // A wait with no answer times out with 4 and loses nothing.
    assert_eq!(
        h.run(&["leaf", "wait", "plan.html", "--timeout", "1s"])
            .status
            .code(),
        Some(4)
    );

    // explain works offline.
    let x = h.ok(&["leaf", "explain", "012"]);
    assert!(x.starts_with("LEAF-012"), "{x}");
}

#[test]
fn get_reads_the_page_as_data() {
    let h = Home::new();
    h.build("plan.html");
    let data: Value = serde_json::from_str(&h.ok(&["leaf", "get", "plan.html", "--data"])).unwrap();
    assert_eq!(data["steps"][0]["name"], "migrate the event store");
    let m: Value =
        serde_json::from_str(&h.ok(&["leaf", "get", "plan.html", "--manifest"])).unwrap();
    assert_eq!(m["schema"], "leaf.manifest.v1");
    assert_eq!(
        m["controls"][0]["options"],
        serde_json::json!(["yes", "no", "change"])
    );
    let d = h.ok(&["leaf", "get", "plan.html", "--digest"]);
    assert_eq!(d.trim(), digest_of(&h.root.join("plan.html")));
}

#[test]
fn copied_answers_append_once_and_events_follow_the_inbox() {
    let h = Home::new();
    h.build("plan.html");
    let line = r#"{"control":"approve","kind":"choice","value":"no","viewer":"v:abc","id":"0b5d0f1c-4c1e-4d0e-9a5b-1f2e3d4c5b6a","at":"2026-12-09T10:00:00Z"}"#;
    for _ in 0..2 {
        let mut c = h
            .cmd(&["leaf", "answer", "plan.html", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        std::io::Write::write_all(c.stdin.as_mut().unwrap(), line.as_bytes()).unwrap();
        assert!(c.wait_with_output().unwrap().status.success());
    }
    let ev = h.ok(&["leaf", "events", "plan.html", "--json"]);
    assert_eq!(
        ev.lines().count(),
        1,
        "a retried answer is stored once: {ev}"
    );
    let st = h.ok(&[
        "leaf",
        "events",
        "plan.html",
        "--state",
        "--match",
        "*/approve",
    ]);
    let s: Value = serde_json::from_str(st.trim()).unwrap();
    assert_eq!(s["value"], "no");
    assert_eq!(s["viewer"], "v:abc");
}

/// `-` names stdin, which is read once: `open -` serves the page it read,
/// and `answer` refuses page and answers both on stdin.
#[test]
fn a_page_on_stdin_is_read_once() {
    let h = Home::new();
    h.build("plan.html");
    let page = fs::read(h.root.join("plan.html")).unwrap();
    let mut c = h
        .cmd(&["leaf", "open", "-", "--port", "0", "--timeout", "1s"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    std::io::Write::write_all(c.stdin.as_mut().unwrap(), &page).unwrap();
    drop(c.stdin.take());
    let o = c.wait_with_output().unwrap();
    let err = String::from_utf8_lossy(&o.stderr);
    assert_eq!(o.status.code(), Some(4), "served, then timed out: {err}");
    assert!(err.contains("open: http://127.0.0.1:"), "{err}");

    let o = h.run(&["leaf", "answer", "-", "-"]);
    assert_eq!(o.status.code(), Some(2));
}

/// Every `--json` line a verb prints names a schema its entry in
/// `foremain_leaf::verbs` declares.
#[test]
fn every_json_output_names_a_schema_its_verb_declares() {
    let h = Home::new();
    h.build("plan.html");
    let runs: &[&[&str]] = &[
        &[
            "leaf",
            "build",
            "--data",
            "plan.json",
            "--template",
            "approve",
            "-o",
            "p2.html",
            "--json",
        ],
        &["leaf", "check", "plan.html", "--json"],
        &["leaf", "get", "plan.html", "--json"],
        &[
            "leaf",
            "answer",
            "plan.html",
            "approve=yes",
            "send",
            "--json",
        ],
        &[
            "leaf",
            "wait",
            "plan.html",
            "--since",
            "0",
            "--timeout",
            "1s",
            "--json",
        ],
        &["leaf", "events", "plan.html", "--json"],
        &["leaf", "events", "plan.html", "--state", "--json"],
        &["leaf", "explain", "LEAF-012", "--json"],
    ];
    let mut seen = std::collections::BTreeSet::new();
    for args in runs {
        let verb = foremain_leaf::verbs::verb(args[1]).unwrap();
        let out = h.ok(args);
        assert!(!out.trim().is_empty(), "{args:?} printed nothing");
        for line in out.lines() {
            let v: Value =
                serde_json::from_str(line).unwrap_or_else(|e| panic!("{args:?}: {e}: {line}"));
            let schema = v["schema"].as_str().unwrap_or_default();
            assert!(
                verb.output.contains(&schema),
                "{args:?}: {schema:?} not in {:?}",
                verb.output
            );
        }
        seen.insert(verb.name);
    }
    // open prints leaf.event.v1 as wait does; the scripted loop above runs it.
    seen.insert("open");
    let all: std::collections::BTreeSet<&str> =
        foremain_leaf::verbs::VERBS.iter().map(|v| v.name).collect();
    assert_eq!(seen, all);
}

/// The verbs `foremain --help` lists are the verbs in the list.
#[test]
fn the_built_verbs_are_the_verb_list() {
    let names: Vec<&str> = foremain_leaf::verbs::VERBS.iter().map(|v| v.name).collect();
    assert_eq!(foremain::leaf_cmd::BUILT, names.as_slice());
}
