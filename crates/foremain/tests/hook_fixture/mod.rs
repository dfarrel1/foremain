//! Hermetic fixture for the hook tests: temp HOME, state and config
//! directories, the caller's git config kept out, and two repos, one carrying
//! a version 1 marker and one without.

#![allow(dead_code)]

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use foremain_adapters::Harness;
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
    /// The harness whose hook input the fixture sends (`claude-code`,
    /// `codex`, `pi` or `hermes`).
    pub harness: &'static str,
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
        Self::for_harness("claude-code")
    }

    /// A fixture whose hook calls carry `harness`'s input shape.
    pub fn for_harness(harness: &'static str) -> Self {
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
            harness,
        }
    }

    fn gemini_input(input: &Value) -> Value {
        let mut v = input.clone();
        let Some(obj) = v.as_object_mut() else {
            return v;
        };
        let tool = obj
            .get("tool_name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        if tool == "Bash" {
            obj.insert("tool_name".into(), json!("run_shell_command"));
        } else if matches!(
            tool.as_str(),
            "Edit" | "Write" | "MultiEdit" | "NotebookEdit"
        ) {
            let path = obj["tool_input"]
                .get("file_path")
                .or_else(|| obj["tool_input"].get("notebook_path"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            obj.insert("tool_name".into(), json!("write_file"));
            obj.insert("tool_input".into(), json!({ "file_path": path }));
        }
        if obj.get("hook_event_name").and_then(Value::as_str) == Some("PreToolUse") {
            obj.insert("hook_event_name".into(), json!("BeforeTool"));
        }
        v
    }

    fn antigravity_input(input: &Value) -> Value {
        let Some(obj) = input.as_object() else {
            return input.clone();
        };
        if obj.contains_key("conversationId") || obj.contains_key("toolCall") {
            return input.clone();
        }
        let mut out = serde_json::Map::new();
        if let Some(s) = obj.get("session_id") {
            out.insert("conversationId".into(), s.clone());
        }
        if let Some(c) = obj.get("cwd") {
            out.insert("cwd".into(), c.clone());
        }
        if let Some(tool) = obj.get("tool_name").and_then(Value::as_str) {
            let ti = obj.get("tool_input").unwrap_or(&Value::Null);
            let (name, args) = if tool == "Bash" {
                (
                    "run_command",
                    json!({ "CommandLine": ti.get("command").and_then(Value::as_str).unwrap_or("") }),
                )
            } else if matches!(tool, "Edit" | "Write" | "MultiEdit" | "NotebookEdit") {
                let path = ti
                    .get("file_path")
                    .or_else(|| ti.get("notebook_path"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                ("write_file", json!({ "Path": path }))
            } else {
                (tool, ti.clone())
            };
            out.insert(
                "toolCall".into(),
                json!({ "id": "toolu_01", "name": name, "args": args }),
            );
        }
        Value::Object(out)
    }

    /// The same tool call in this fixture's harness's input shape. Claude
    /// Code input passes unchanged. For Codex, an edit tool's file write
    /// becomes an `apply_patch` call updating that file (Codex's only file
    /// writing tool). For Gemini CLI, `Bash` becomes `run_shell_command` and
    /// edit tools become `write_file`. For Antigravity, fields become
    /// camelCase protojson (`conversationId`, `toolCall.name`, `toolCall.args`).
    pub fn harness_input(&self, input: &Value) -> Value {
        match self.harness {
            "pi" => return pi_input(input),
            "hermes" => return hermes_input(input),
            "gemini" => return Self::gemini_input(input),
            "antigravity" => return Self::antigravity_input(input),
            "codex" => {}
            _ => return input.clone(),
        }
        let mut v = input.clone();
        let Some(obj) = v.as_object_mut() else {
            return v;
        };
        obj.entry("model").or_insert(json!("test-model"));
        obj.entry("turn_id").or_insert(json!("turn-1"));
        obj.entry("transcript_path").or_insert(Value::Null);
        obj.entry("permission_mode").or_insert(json!("default"));
        let tool = obj
            .get("tool_name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        if matches!(
            tool.as_str(),
            "Edit" | "Write" | "MultiEdit" | "NotebookEdit"
        ) {
            let path = obj["tool_input"]
                .get("file_path")
                .or_else(|| obj["tool_input"].get("notebook_path"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let envelope =
                format!("*** Begin Patch\n*** Update File: {path}\n@@\n-a\n+b\n*** End Patch\n");
            obj.insert("tool_name".into(), json!("apply_patch"));
            obj.insert("tool_input".into(), json!({ "command": envelope }));
        }
        if obj.contains_key("tool_name") {
            obj.entry("tool_use_id").or_insert(json!("call-1"));
        }
        v
    }

    pub fn set_marker(&self, text: &str) {
        std::fs::write(self.repo.join(".claude/agent-workflow.yaml"), text).unwrap();
    }

    /// Run `foremain hook --harness <harness> <event>` with `input` (in
    /// the harness's shape, see [`Fixture::harness_input`]) on stdin, from
    /// `cwd`.
    pub fn hook(&self, event: &str, cwd: &Path, input: &Value, env: &Env) -> Output {
        let input = self.harness_input(input);
        let mut c = Command::new(BIN);
        c.arg("hook").arg("--harness").arg(self.harness);
        if env.from_plugin {
            c.arg("--from-plugin");
        }
        c.arg(event)
            .current_dir(cwd)
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("HOME", env.home.as_ref().unwrap_or(&self.home))
            .env("XDG_STATE_HOME", &self.state)
            // Session temp space under the fixture, never the host's
            // /tmp/claude-<uid>, whose leftovers would show in the output.
            .env("CLAUDE_CODE_TMPDIR", self.root.join("tmp"))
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

    /// A `PreToolUse` hook's decision: `deny` or `allow`, panicking on
    /// anything unexpected.
    pub fn decide(&self, cwd: &Path, input: &Value, env: &Env) -> &'static str {
        let o = self.hook("tool.before", cwd, input, env);
        if self.harness == "antigravity" {
            assert_eq!(
                o.status.code(),
                Some(0),
                "antigravity hook exited {:?}: {}",
                o.status.code(),
                String::from_utf8_lossy(&o.stderr)
            );
            let out = String::from_utf8_lossy(&o.stdout);
            // Empty output is "no opinion": agy's own permission system
            // decides. `{}` must never appear: agy 1.5.21 reads it as a
            // refusal. "allow" must never appear: it approves the call past
            // the person's prompt.
            if out.trim().is_empty() {
                return "allow";
            }
            let v: Value = serde_json::from_str(&out)
                .unwrap_or_else(|e| panic!("invalid antigravity JSON ({e}): {out}"));
            return match v["decision"].as_str() {
                Some("deny") => {
                    let reason = v["reason"].as_str().unwrap_or("");
                    assert!(
                        reason.contains("FOREMAIN_ALLOW=") || reason.contains("Refused"),
                        "{reason}"
                    );
                    assert_fix_instructions(reason);
                    "deny"
                }
                other => panic!("unexpected antigravity decision {other:?}: {out}"),
            };
        }
        match o.status.code() {
            Some(2) => {
                let err = String::from_utf8_lossy(&o.stderr);
                assert!(
                    err.contains("FOREMAIN_ALLOW=") || err.contains("Refused"),
                    "{err}"
                );
                assert_fix_instructions(&err);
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

/// A refusal is a fix instruction (design 15.9): it says why, and what to do
/// instead, so an agent can act on it without a person.
pub fn assert_fix_instructions(text: &str) {
    let lower = text.to_ascii_lowercase();
    assert!(
        lower.contains("why:"),
        "a refusal must say why (`Why:`):\n{text}"
    );
    assert!(
        lower.contains("instead") || lower.contains("fix:"),
        "a refusal must say what to do instead (`Instead:` or `fix:`):\n{text}"
    );
}

/// The file a Claude Code edit tool call writes, if it is one.
fn edit_target(obj: &serde_json::Map<String, Value>) -> Option<(String, String)> {
    let tool = obj.get("tool_name").and_then(Value::as_str)?;
    if !matches!(tool, "Edit" | "Write" | "MultiEdit" | "NotebookEdit") {
        return None;
    }
    let path = obj["tool_input"]
        .get("file_path")
        .or_else(|| obj["tool_input"].get("notebook_path"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    Some((tool.to_owned(), path))
}

/// A Claude Code tool call as the pi extension forwards pi's own call:
/// `bash` with `command`; `write` (for Write) or `edit` (for the other edit
/// tools) with `path`.
fn pi_input(input: &Value) -> Value {
    let mut v = input.clone();
    let Some(obj) = v.as_object_mut() else {
        return v;
    };
    if let Some((tool, path)) = edit_target(obj) {
        let name = if tool == "Write" { "write" } else { "edit" };
        obj.insert("tool_name".into(), json!(name));
        obj.insert(
            "tool_input".into(),
            json!({"path": path, "edits": [{"oldText": "a", "newText": "b"}]}),
        );
    } else if obj.get("tool_name").and_then(Value::as_str) == Some("Bash") {
        let cmd = obj["tool_input"]["command"].clone();
        obj.insert("tool_name".into(), json!("bash"));
        obj.insert("tool_input".into(), json!({ "command": cmd }));
    }
    if obj.contains_key("tool_name") {
        obj.insert("hook_event_name".into(), json!("tool_call"));
    }
    v
}

/// A Claude Code tool call as Hermes sends it to a `pre_tool_call` shell
/// hook: `terminal` with `command`; `write_file` (for Write) with `path` and
/// `content`; `patch` in replace mode (for the other edit tools) with `path`.
fn hermes_input(input: &Value) -> Value {
    let mut v = input.clone();
    let Some(obj) = v.as_object_mut() else {
        return v;
    };
    if let Some((tool, path)) = edit_target(obj) {
        if tool == "Write" {
            obj.insert("tool_name".into(), json!("write_file"));
            obj.insert("tool_input".into(), json!({"path": path, "content": "b"}));
        } else {
            obj.insert("tool_name".into(), json!("patch"));
            obj.insert(
                "tool_input".into(),
                json!({"mode": "replace", "path": path, "old_string": "a", "new_string": "b"}),
            );
        }
    } else if obj.get("tool_name").and_then(Value::as_str) == Some("Bash") {
        let cmd = obj["tool_input"]["command"].clone();
        obj.insert("tool_name".into(), json!("terminal"));
        obj.insert("tool_input".into(), json!({ "command": cmd }));
    }
    if obj.contains_key("tool_name") {
        obj.insert("hook_event_name".into(), json!("pre_tool_call"));
    }
    obj.entry("profile").or_insert(json!("default"));
    obj.entry("extra").or_insert(json!({}));
    v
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

/// Fails naming each harness in `Harness::ALL` that `covered` leaves out,
/// and each name in `covered` that is not a harness.
pub fn assert_covers_every_harness(covered: &[&str]) {
    let all: BTreeSet<&str> = Harness::ALL.map(Harness::name).into_iter().collect();
    let covered: BTreeSet<&str> = covered.iter().copied().collect();
    let missing: Vec<&str> = all.difference(&covered).copied().collect();
    let unknown: Vec<&str> = covered.difference(&all).copied().collect();
    assert_eq!(
        missing,
        Vec::<&str>::new(),
        "harnesses with no per_harness! mod: add one for each"
    );
    assert_eq!(unknown, Vec::<&str>::new(), "per_harness! names no harness");
}
