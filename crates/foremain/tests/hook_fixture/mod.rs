//! Hermetic fixture for the hook tests: temp HOME, state and config
//! directories, the caller's git config kept out, and two repos, one carrying
//! a version 1 marker and one without.

#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};

pub const BIN: &str = env!("CARGO_BIN_EXE_foremain");

pub fn git(dir: &Path, args: &[&str]) {
    let o = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("run git");
    assert!(
        o.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
}

pub fn init_repo(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    git(dir, &["init", "-q", "-b", "main"]);
    git(
        dir,
        &[
            "-c",
            "user.email=t@example.com",
            "-c",
            "user.name=t",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "init",
        ],
    );
}

pub const V1_MARKER: &str = "version: 1\nworktrees_dir: .claude/worktrees\n";

#[derive(Debug)]
pub struct Fixture {
    pub tmp: tempfile::TempDir,
    pub root: PathBuf,
    /// A repo carrying `.claude/agent-workflow.yaml`.
    pub repo: PathBuf,
    /// A repo without a marker.
    pub plain: PathBuf,
    pub home: PathBuf,
    pub state: PathBuf,
}

/// One hook run's environment beyond the fixture's base.
#[derive(Debug, Default, Clone)]
pub struct Env {
    pub vars: Vec<(String, String)>,
    /// `HOME` for this run (default: the fixture's home).
    pub home: Option<PathBuf>,
    /// Leave `XDG_CONFIG_HOME` unset, so the config directory is `HOME/.config`.
    pub no_xdg_config: bool,
    /// Pass `--from-plugin`.
    pub from_plugin: bool,
}

impl Env {
    pub fn var(mut self, k: &str, v: &str) -> Self {
        self.vars.push((k.to_owned(), v.to_owned()));
        self
    }
}

impl Fixture {
    pub fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let repo = root.join("repo");
        let plain = root.join("plain");
        init_repo(&repo);
        init_repo(&plain);
        std::fs::create_dir_all(repo.join(".claude")).unwrap();
        std::fs::write(repo.join(".claude/agent-workflow.yaml"), V1_MARKER).unwrap();
        let home = root.join("home");
        let state = root.join("state");
        std::fs::create_dir_all(&home).unwrap();
        Fixture {
            tmp,
            root,
            repo,
            plain,
            home,
            state,
        }
    }

    pub fn set_marker(&self, text: &str) {
        std::fs::write(self.repo.join(".claude/agent-workflow.yaml"), text).unwrap();
    }

    /// Run `foremain hook --harness claude-code <event>` with `input` on
    /// stdin, from `cwd`.
    pub fn hook(&self, event: &str, cwd: &Path, input: &Value, env: &Env) -> Output {
        let mut c = Command::new(BIN);
        c.arg("hook").arg("--harness").arg("claude-code");
        if env.from_plugin {
            c.arg("--from-plugin");
        }
        c.arg(event)
            .current_dir(cwd)
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("HOME", env.home.as_ref().unwrap_or(&self.home))
            .env("XDG_STATE_HOME", &self.state)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if !env.no_xdg_config {
            c.env("XDG_CONFIG_HOME", self.root.join("config"));
        }
        for (k, v) in &env.vars {
            c.env(k, v);
        }
        let mut child = c.spawn().expect("spawn foremain");
        {
            use std::io::Write;
            let mut stdin = child.stdin.take().unwrap();
            stdin.write_all(input.to_string().as_bytes()).unwrap();
        }
        child.wait_with_output().unwrap()
    }

    /// A `PreToolUse` hook's decision: `deny` (exit 2), `allow` (exit 0 with
    /// no refusal), panicking on anything else.
    pub fn decide(&self, cwd: &Path, input: &Value, env: &Env) -> &'static str {
        let o = self.hook("tool.before", cwd, input, env);
        match o.status.code() {
            Some(2) => {
                let err = String::from_utf8_lossy(&o.stderr);
                assert!(
                    err.contains("FOREMAIN_ALLOW=") || err.contains("Refused"),
                    "{err}"
                );
                "deny"
            }
            Some(0) => "allow",
            other => panic!(
                "unexpected exit {other:?}: {}",
                String::from_utf8_lossy(&o.stderr)
            ),
        }
    }

    pub fn bash(&self, cwd: &Path, cmd: &str, env: &Env) -> &'static str {
        let input = json!({
            "session_id": "parity",
            "cwd": cwd,
            "hook_event_name": "PreToolUse",
            "tool_name": "Bash",
            "tool_input": {"command": cmd},
        });
        self.decide(cwd, &input, env)
    }
}

/// Collects case results and fails once at the end with every mismatch.
#[derive(Debug, Default)]
pub struct Tally {
    pub pass: usize,
    pub fail: Vec<String>,
}

impl Tally {
    pub fn check(&mut self, label: &str, want: &str, got: &str, detail: &str) {
        if want == got {
            self.pass += 1;
        } else {
            self.fail
                .push(format!("{label}: want {want}, got {got} | {detail}"));
        }
    }

    pub fn finish(self, suite: &str, min_cases: usize) {
        assert!(
            self.fail.is_empty(),
            "{suite}: {} of {} cases differ:\n{}",
            self.fail.len(),
            self.pass + self.fail.len(),
            self.fail.join("\n")
        );
        assert!(
            self.pass >= min_cases,
            "{suite}: only {} cases ran, expected at least {min_cases}",
            self.pass
        );
        eprintln!("{suite}: {} cases match", self.pass);
    }
}
