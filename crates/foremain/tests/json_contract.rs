//! Every command that takes `--json` prints JSON (refactor plan step 1.2).
//!
//! The test walks the command tree. Each visible command with a `--json` flag
//! and no required argument runs with `--json` in a hermetic world (a
//! repository with a pushed `main`, an empty home, no `gh`), under a time
//! limit. `tests/fixtures/json-contract.txt` records, per command, its exit
//! code, whether standard output is one JSON value, JSON lines or not JSON,
//! and whether the value carries `schema_version`; a command that needs an
//! argument is listed with the arguments it needs. Step C5 gives every
//! output one emitter and C5a adds `schema_version` where it is missing; each
//! edits this file in the same pull request. `FOREMAIN_UPDATE_GOLDEN=1`
//! accepts a deliberate change.

mod common;

use std::io::Read as _;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use common::Fx;

const LIMIT: Duration = Duration::from_secs(20);

/// Visible commands with `--json`: the path and the required arguments.
fn json_commands(c: &clap::Command, path: &[String], out: &mut Vec<(Vec<String>, Vec<String>)>) {
    let has_json = c
        .get_arguments()
        .any(|a| a.get_long() == Some("json") && !a.is_hide_set());
    if has_json && !c.is_subcommand_required_set() {
        let needs = c
            .get_arguments()
            .filter(|a| a.is_required_set())
            .map(|a| {
                a.get_long()
                    .map_or_else(|| format!("<{}>", a.get_id()), |l| format!("--{l}"))
            })
            .collect();
        out.push((path.to_vec(), needs));
    }
    for s in c.get_subcommands().filter(|s| !s.is_hide_set()) {
        let mut p = path.to_vec();
        p.push(s.get_name().to_owned());
        json_commands(s, &p, out);
    }
}

/// Run foremain in `fx`'s environment, killed after [`LIMIT`].
fn run(fx: &Fx, dir: &Path, args: &[String]) -> (Option<i32>, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_foremain"))
        .env_clear()
        .env("PATH", &fx.bin)
        .env("HOME", &fx.home)
        .env("GIT_CONFIG_GLOBAL", &fx.gitconfig)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("XDG_STATE_HOME", &fx.state)
        .env("XDG_CONFIG_HOME", &fx.config)
        .env("TMPDIR", &fx.tmp)
        .env("LANG", "C")
        .env("FOREMAIN_NET_TIMEOUT", "5")
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("run foremain");
    let start = Instant::now();
    let status = loop {
        if let Some(s) = child.try_wait().expect("wait") {
            break Some(s);
        }
        if start.elapsed() > LIMIT {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let mut out = String::new();
    let _ = child
        .stdout
        .take()
        .expect("stdout")
        .read_to_string(&mut out);
    (status.and_then(|s| s.code()), out)
}

/// How standard output reads: `json`, `jsonl`, `empty` or `not-json`, and
/// whether the (first) value carries `schema_version` at its top level.
fn shape(out: &str) -> (&'static str, bool) {
    let has = |v: &serde_json::Value| v.get("schema_version").is_some();
    if out.trim().is_empty() {
        return ("empty", false);
    }
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(out) {
        return ("json", has(&v));
    }
    let lines: Vec<serde_json::Value> = out
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map_while(|l| serde_json::from_str(l).ok())
        .collect();
    if lines.len() == out.lines().filter(|l| !l.trim().is_empty()).count() {
        return ("jsonl", lines.first().is_some_and(has));
    }
    ("not-json", false)
}

#[test]
fn every_json_output_is_recorded_in_the_golden_file() {
    let path = format!(
        "{}/tests/fixtures/json-contract.txt",
        env!("CARGO_MANIFEST_DIR")
    );
    let mut cmds = Vec::new();
    json_commands(&foremain::command(), &[], &mut cmds);
    let fx = Fx::new();
    let repo = fx.newrepo("r");
    let mut lines = Vec::new();
    for (p, needs) in &cmds {
        let name = format!("foremain {}", p.join(" "));
        if !needs.is_empty() {
            lines.push(format!("{name}  needs {}", needs.join(" ")));
            continue;
        }
        let mut args = p.clone();
        args.push("--json".into());
        let (code, out) = run(&fx, &repo, &args);
        let (kind, version) = shape(&out);
        let code = code.map_or_else(|| "killed".to_owned(), |c| c.to_string());
        lines.push(format!(
            "{name}  exit:{code}  {kind}  schema_version:{}",
            if version { "yes" } else { "no" }
        ));
    }
    let got = lines.join("\n") + "\n";
    if std::env::var_os("FOREMAIN_UPDATE_GOLDEN").is_some() {
        std::fs::write(&path, &got).unwrap();
    }
    let want = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("{path}: {e}; run with FOREMAIN_UPDATE_GOLDEN=1"));
    assert_eq!(
        got, want,
        "a --json output changed shape; run with FOREMAIN_UPDATE_GOLDEN=1 to accept a deliberate change"
    );
    assert!(cmds.len() > 40, "found {} --json commands", cmds.len());
}
