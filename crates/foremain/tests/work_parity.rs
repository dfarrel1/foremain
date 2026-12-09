//! Parity with today's `work` tool (design 17, phase 1).
//!
//! `fixtures/work-parity/scenarios.json` holds scenarios run against the real
//! `work` binary in fixture repos: the setup, the command, and what `work`
//! left behind (every file under the watched paths, byte for byte; paths it
//! removed; its exit status; and, where marked, its standard output, the
//! commit message it wrote and `git status`). Each test here builds the same
//! repo, runs `foremain track` with the same time, owner and host, and
//! requires the same result.
//!
//! The one deliberate difference these scenarios cross: foremAIn stages the
//! `_schema_version` sentinel when it creates it (`work` leaves it
//! untracked, which makes a later `git pull` that brings the same file
//! stop). The status comparison accounts for exactly that.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use foremain::repo::{Ctx, Io};
use foremain_core::marker::MARKER_V1;
use foremain_core::time::Timestamp;
use serde_json::Value;

fn scenarios() -> Vec<Value> {
    let path = format!(
        "{}/tests/fixtures/work-parity/scenarios.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let v: Value = serde_json::from_str(&fs::read_to_string(&path).expect(&path)).unwrap();
    v.as_array().unwrap().clone()
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", format!("t@{}", "example.com"))
        .env("GIT_COMMITTER_EMAIL", format!("t@{}", "example.com"))
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn git_out(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    String::from_utf8(out.stdout).unwrap()
}

fn snapshot(repo: &Path, watch: &[String]) -> BTreeMap<String, String> {
    fn walk(repo: &Path, p: &Path, out: &mut BTreeMap<String, String>) {
        if p.is_file() {
            let rel = p.strip_prefix(repo).unwrap().display().to_string();
            out.insert(rel, fs::read_to_string(p).unwrap());
        } else if let Ok(entries) = fs::read_dir(p) {
            for e in entries.flatten() {
                walk(repo, &e.path(), out);
            }
        }
    }
    let mut out = BTreeMap::new();
    for w in watch {
        walk(repo, &repo.join(w), &mut out);
    }
    out
}

fn strings(v: &Value, k: &str) -> Vec<String> {
    v.get(k)
        .and_then(Value::as_array)
        .map_or_else(Vec::new, |a| {
            a.iter().map(|x| x.as_str().unwrap().to_owned()).collect()
        })
}

struct Outcome {
    code: u8,
    stdout: String,
    stderr: String,
    repo: PathBuf,
    _tmp: tempfile::TempDir,
}

/// Build the scenario's repo and run `foremain track <cmd>` in it.
fn replay(sc: &Value) -> Outcome {
    let tmp = tempfile::tempdir().unwrap();
    let base = fs::canonicalize(tmp.path()).unwrap();
    let repo = base.join("repo");
    fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    if let Some(local) = sc.get("git_email").and_then(Value::as_str) {
        git(
            &repo,
            &[
                "config",
                "user.email",
                &format!("{local}@{}", "example.com"),
            ],
        );
    } else {
        git(
            &repo,
            &["config", "user.email", &format!("t@{}", "example.com")],
        );
    }
    git(&repo, &["config", "user.name", "t"]);
    let tmp_text = base.display().to_string();
    for step in sc["setup"].as_array().unwrap() {
        let step: Vec<String> = step
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s.as_str().unwrap().replace("{tmp}", &tmp_text))
            .collect();
        match step[0].as_str() {
            "write" => {
                let p = repo.join(&step[1]);
                fs::create_dir_all(p.parent().unwrap()).unwrap();
                fs::write(p, &step[2]).unwrap();
            }
            "git" => {
                let args: Vec<&str> = step[1..].iter().map(String::as_str).collect();
                git(&repo, &args);
            }
            other => panic!("unknown step {other}"),
        }
    }
    let cwd = repo.join(sc.get("cwd").and_then(Value::as_str).unwrap_or(""));
    let vars: BTreeMap<String, String> =
        sc.get("env")
            .and_then(Value::as_object)
            .map_or_else(BTreeMap::new, |m| {
                // `work` read its owner from WORK_OWNER; foremAIn reads
                // FOREMAIN_OWNER.
                m.iter()
                    .map(|(k, v)| {
                        let k = if k == "WORK_OWNER" {
                            "FOREMAIN_OWNER"
                        } else {
                            k
                        };
                        (k.to_owned(), v.as_str().unwrap().to_owned())
                    })
                    .collect()
            });
    // A repo with no marker of its own gets an empty version 1 marker, kept
    // out of `git status`, so foremAIn uses `work`'s layout as `work` did.
    if !repo.join(".foremain.yaml").exists() && !repo.join(MARKER_V1).exists() {
        fs::create_dir_all(repo.join(".claude")).unwrap();
        fs::write(repo.join(MARKER_V1), "").unwrap();
        let exclude = repo.join(".git/info/exclude");
        let mut text = fs::read_to_string(&exclude).unwrap_or_default();
        text.push_str(&format!("/{MARKER_V1}\n"));
        fs::write(&exclude, text).unwrap();
    }
    let ctx = Ctx {
        cwd,
        now: Timestamp::parse(sc["now"].as_str().unwrap()).unwrap(),
        host: "host-a".into(),
        vars: foremain_sys::ctx::Vars::from_pairs(vars),
        user_config: std::sync::OnceLock::new(),
    };
    let mut args: Vec<OsString> = vec!["foremain".into(), "track".into()];
    args.extend(strings(sc, "cmd").into_iter().map(OsString::from));
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = {
        let mut io = Io {
            out: &mut out,
            err: &mut err,
        };
        foremain::run_with(args, &ctx, &mut io)
    };
    Outcome {
        code,
        stdout: String::from_utf8(out).unwrap(),
        stderr: String::from_utf8(err).unwrap(),
        repo,
        _tmp: tmp,
    }
}

/// `work`'s status with foremAIn's one deliberate difference applied: the
/// sentinel it creates is staged.
fn expected_status(work_status: &str) -> String {
    let mut lines: Vec<String> = work_status
        .lines()
        .map(|l| match l.strip_prefix("?? ") {
            Some(p) if p.ends_with("/_schema_version") => format!("A  {p}"),
            _ => l.to_owned(),
        })
        .collect();
    lines.sort_by(|a, b| a[3..].cmp(&b[3..]));
    lines.join("\n")
}

fn sorted_status(s: &str) -> String {
    let mut lines: Vec<&str> = s.lines().collect();
    lines.sort_by(|a, b| a[3..].cmp(&b[3..]));
    lines.join("\n")
}

fn check(sc: &Value) -> Result<(), String> {
    let name = sc["name"].as_str().unwrap();
    let o = replay(sc);
    let mut problems = Vec::new();
    let want_exit = u8::try_from(sc["exit"].as_i64().unwrap()).unwrap();
    if o.code != want_exit {
        problems.push(format!("exit {} (work: {want_exit})", o.code));
    }
    let want: BTreeMap<String, String> = sc["after"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(k, v)| (k.clone(), v.as_str().unwrap().to_owned()))
        .collect();
    let got = snapshot(&o.repo, &strings(sc, "watch"));
    for (path, text) in &want {
        match got.get(path) {
            None => problems.push(format!("{path}: missing (work wrote it)")),
            Some(g) if g != text => {
                problems.push(format!(
                    "{path}: differs\n  work:     {text:?}\n  foremain: {g:?}"
                ));
            }
            Some(_) => {}
        }
    }
    for path in got.keys().filter(|p| !want.contains_key(*p)) {
        problems.push(format!("{path}: written by foremain, not by work"));
    }
    for path in got.keys().filter(|p| p.contains(".tmp-")) {
        problems.push(format!("{path}: temporary file left behind"));
    }
    let gone = strings(sc, "gone_after");
    for path in strings(sc, "absent") {
        let exists = o.repo.join(&path).exists();
        if exists == gone.contains(&path) {
            problems.push(format!(
                "{path}: {} (work: {})",
                if exists { "present" } else { "gone" },
                if gone.contains(&path) {
                    "gone"
                } else {
                    "present"
                }
            ));
        }
    }
    if sc.get("compare_stdout").and_then(Value::as_bool) == Some(true) {
        let w = sc.get("stdout").and_then(Value::as_str).unwrap_or("");
        if o.stdout != w {
            problems.push(format!(
                "stdout\n  work:     {w:?}\n  foremain: {:?}",
                o.stdout
            ));
        }
    }
    if sc.get("compare_commit_message").and_then(Value::as_bool) == Some(true) {
        let w = sc["commit_message"].as_str().unwrap();
        let g = git_out(&o.repo, &["log", "-1", "--format=%B"]);
        if g != w {
            problems.push(format!(
                "commit message\n  work:     {w:?}\n  foremain: {g:?}"
            ));
        }
    }
    if sc.get("compare_status").and_then(Value::as_bool) == Some(true) {
        let cwd = o
            .repo
            .join(sc.get("cwd").and_then(Value::as_str).unwrap_or(""));
        let w = expected_status(sc.get("status").and_then(Value::as_str).unwrap_or(""));
        let g = sorted_status(&git_out(
            &cwd,
            &["status", "--porcelain=v1", "--untracked-files=all"],
        ));
        if g != w {
            problems.push(format!(
                "git status\n  work (adjusted): {w:?}\n  foremain:        {g:?}"
            ));
        }
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "{name}: {}\n  stderr: {}",
            problems.join("\n  "),
            o.stderr.replace('\n', "\n          ")
        ))
    }
}

#[test]
fn every_recorded_work_scenario_replays_identically() {
    let all = scenarios();
    assert!(all.len() >= 37, "scenarios shrank: {}", all.len());
    let failures: Vec<String> = all.iter().filter_map(|sc| check(sc).err()).collect();
    assert!(
        failures.is_empty(),
        "{} of {} scenarios differ from work:\n\n{}",
        failures.len(),
        all.len(),
        failures.join("\n\n")
    );
}

fn scenario(name: &str) -> Value {
    scenarios()
        .into_iter()
        .find(|s| s["name"] == name)
        .unwrap_or_else(|| panic!("no scenario {name}"))
}

/// The refusals print what, why and how to fix, naming each file.
#[test]
fn refusals_name_the_files_and_the_fix() {
    let o = replay(&scenario("pickup-refused-duplicate-key"));
    assert_eq!(o.code, 1);
    for want in [
        "budget-reconciliation.yaml",
        "duplicate entry with key \"notes\"",
        "why:",
        "fix:",
        "DUPLICATE KEY",
        "merge the values into one key",
        "foremain track lint",
    ] {
        assert!(
            o.stderr.contains(want),
            "missing {want:?} in:\n{}",
            o.stderr
        );
    }
    assert!(!o.stderr.contains("healthy-track"), "{}", o.stderr);

    let o = replay(&scenario("pickup-refused-mismatched-names"));
    assert_eq!(o.code, 1);
    for want in [
        "handwritten.yaml",
        "copy-of-original.yaml",
        "does not match",
        "no name",
        "set name: to the file name",
    ] {
        assert!(
            o.stderr.contains(want),
            "missing {want:?} in:\n{}",
            o.stderr
        );
    }

    let o = replay(&scenario("release-refused-unmerged"));
    assert_eq!(o.code, 1);
    for want in [
        "1 commit(s)",
        "the work",
        "--allow-unmerged",
        "why:",
        "fix:",
    ] {
        assert!(
            o.stderr.contains(want),
            "missing {want:?} in:\n{}",
            o.stderr
        );
    }
}
