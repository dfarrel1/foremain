//! Phase 3 (design 17): the Codex CLI adapter's events and install, and the
//! git fallback: `foremain adapter install git`, the `git` shim, the
//! `foremain git-hook` dispatcher, and `foremain run`.
//!
//! Hermetic: every HOME, XDG directory, global git config and repo is a
//! temp directory; the real `git` on the test's PATH is the only outside
//! program. The guard corpus through the Codex hook input is in
//! `parity_guards.rs` (`codex::*`).

#![allow(clippy::too_many_lines)]

use crate::hook_fixture;

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use hook_fixture::{BIN, Env, Fixture, V1_MARKER, git};
use serde_json::{Value, json};

// ------------------------------------------------------------ the sandbox ---

/// Temp HOME, XDG directories and a global git config of its own.
struct Sandbox {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    home: PathBuf,
    gitconfig: PathBuf,
}

impl Sandbox {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let home = root.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let gitconfig = root.join("gitconfig");
        std::fs::write(
            &gitconfig,
            "[user]\n\temail = t@example.com\n\tname = t\n[init]\n\tdefaultBranch = main\n",
        )
        .unwrap();
        Sandbox {
            _tmp: tmp,
            root,
            home,
            gitconfig,
        }
    }

    fn data(&self) -> PathBuf {
        self.root.join("data")
    }

    fn shim_dir(&self) -> PathBuf {
        self.data().join("foremain/shim")
    }

    fn hooks_dir(&self) -> PathBuf {
        self.data().join("foremain/git-hooks")
    }

    fn state(&self) -> PathBuf {
        self.root.join("state")
    }

    /// A command with the sandbox's environment and `path` as PATH.
    fn cmd(&self, program: impl AsRef<std::ffi::OsStr>, path: &str) -> Command {
        let mut c = Command::new(program);
        c.env_clear()
            .env("PATH", path)
            .env("HOME", &self.home)
            .env("XDG_STATE_HOME", self.state())
            .env("XDG_DATA_HOME", self.data())
            .env("XDG_CONFIG_HOME", self.root.join("config"))
            .env("CLAUDE_CODE_TMPDIR", self.root.join("tmp"))
            .env("GIT_CONFIG_GLOBAL", &self.gitconfig)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .stdin(Stdio::null());
        c
    }

    fn foremain(&self, dir: &Path, args: &[&str]) -> Output {
        self.cmd(BIN, &sys_path())
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap()
    }

    /// Run `git` (the real one, not the shim) in `dir`.
    fn git(&self, dir: &Path, args: &[&str]) -> Output {
        self.cmd("git", &sys_path())
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap()
    }

    fn git_ok(&self, dir: &Path, args: &[&str]) -> String {
        let o = self.git(dir, args);
        assert!(
            o.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8_lossy(&o.stdout).trim().to_owned()
    }

    /// A repo with one commit and a bare origin.
    fn newrepo(&self, name: &str) -> PathBuf {
        let r = self.root.join(name);
        std::fs::create_dir_all(&r).unwrap();
        self.git_ok(&r, &["init", "-q"]);
        self.git_ok(&r, &["commit", "-q", "--allow-empty", "-m", "init"]);
        let origin = self.root.join(format!("{name}.origin.git"));
        self.git_ok(
            &self.root,
            &["init", "-q", "--bare", origin.to_str().unwrap()],
        );
        self.git_ok(&r, &["remote", "add", "origin", origin.to_str().unwrap()]);
        self.git_ok(&r, &["push", "-q", "origin", "main"]);
        r
    }
}

fn sys_path() -> String {
    std::env::var("PATH").unwrap_or_default()
}

fn out(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

#[cfg(unix)]
fn write_exe(p: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, body).unwrap();
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn real_git() -> PathBuf {
    let o = Command::new("sh")
        .args(["-c", "command -v git"])
        .output()
        .unwrap();
    PathBuf::from(String::from_utf8_lossy(&o.stdout).trim())
}

// -------------------------------------------------------- codex hook events ---

fn codex_input(cwd: &Path, event: &str) -> Value {
    json!({
        "session_id": "codex-sess-1",
        "transcript_path": null,
        "cwd": cwd,
        "hook_event_name": event,
        "model": "test-model",
        "permission_mode": "default",
        "source": "startup",
        "turn_id": "t1",
    })
}

#[test]
fn codex_session_start_registers_the_session_and_adds_context() {
    let f = Fixture::for_harness("codex");
    let e = Env::default();
    let o = f.hook(
        "session.start",
        &f.repo,
        &codex_input(&f.repo, "SessionStart"),
        &e,
    );
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    let v: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["hookSpecificOutput"]["hookEventName"], "SessionStart");
    assert!(
        v["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap()
            .contains("foremain track release")
    );
    // The session registry (what `foremain top` reads) has a codex entry.
    let reg = f.state.join("foremain/sessions/codex-codex-sess-1.json");
    let rec: Value = serde_json::from_slice(&std::fs::read(&reg).unwrap()).unwrap();
    assert_eq!(rec["harness"], "codex");
    assert_eq!(rec["state"], "waiting");
    // A prompt makes it working; session end closes it.
    let o = f.hook(
        "prompt.submit",
        &f.repo,
        &codex_input(&f.repo, "UserPromptSubmit"),
        &e,
    );
    assert_eq!(o.status.code(), Some(0));
    let rec: Value = serde_json::from_slice(&std::fs::read(&reg).unwrap()).unwrap();
    assert_eq!(rec["state"], "working");
    let o = f.hook(
        "session.end",
        &f.repo,
        &json!({"session_id": "codex-sess-1", "cwd": f.repo, "hook_event_name": "SessionEnd", "reason": "other"}),
        &e,
    );
    assert_eq!(o.status.code(), Some(0));
    assert!(o.stdout.is_empty(), "SessionEnd prints nothing");
    let rec: Value = serde_json::from_slice(&std::fs::read(&reg).unwrap()).unwrap();
    assert_eq!(rec["state"], "closed");
}

#[test]
fn codex_stop_prints_json_or_nothing() {
    let f = Fixture::for_harness("codex");
    let o = f.hook(
        "turn.end",
        &f.plain,
        &json!({"session_id": "s", "cwd": f.plain, "hook_event_name": "Stop", "stop_hook_active": false, "last_assistant_message": null}),
        &Env::default(),
    );
    assert_eq!(o.status.code(), Some(0));
    let s = String::from_utf8_lossy(&o.stdout);
    assert!(
        s.is_empty() || serde_json::from_str::<Value>(&s).is_ok(),
        "Stop output must be JSON or empty: {s}"
    );
}

#[test]
fn codex_apply_patch_touching_the_main_checkout_is_refused() {
    let f = Fixture::for_harness("codex");
    let e = Env::default();
    let patch = |paths: &[&str]| {
        let mut p = String::from("*** Begin Patch\n");
        for x in paths {
            p.push_str(&format!("*** Add File: {x}\n+x\n"));
        }
        p.push_str("*** End Patch\n");
        json!({"session_id": "s", "cwd": f.repo, "hook_event_name": "PreToolUse", "tool_name": "apply_patch", "tool_use_id": "u", "tool_input": {"command": p}})
    };
    // One of several files in the main checkout refuses the whole patch.
    let o = f.hook(
        "tool.before",
        &f.repo,
        &patch(&["/tmp/ok.txt", &format!("{}/x.txt", f.repo.display())]),
        &e,
    );
    assert_eq!(o.status.code(), Some(2), "{}", out(&o));
    assert!(String::from_utf8_lossy(&o.stderr).contains("FOREMAIN_ALLOW=main-checkout"));
    // Relative paths resolve against the session's directory.
    let o = f.hook("tool.before", &f.repo, &patch(&["docs/a.md"]), &e);
    assert_eq!(o.status.code(), Some(2), "{}", out(&o));
    let o = f.hook("tool.before", &f.repo, &patch(&["/tmp/a.md"]), &e);
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    // A shell call's own workdir is where the command runs.
    let wt = format!("{}/.claude/worktrees/w", f.repo.display());
    let o = f.hook(
        "tool.before",
        &f.repo,
        &json!({"session_id": "s", "cwd": "/tmp", "hook_event_name": "PreToolUse", "tool_name": "Bash", "tool_input": {"command": "git commit -m x", "workdir": f.repo}}),
        &e,
    );
    assert_eq!(
        o.status.code(),
        Some(2),
        "workdir in the main checkout: {}",
        out(&o)
    );
    let _ = wt;
}

// ----------------------------------------------------- adapter install codex ---

#[test]
fn adapter_codex_dry_run_apply_status_uninstall() {
    let sb = Sandbox::new();
    let r = sb.newrepo("codexrepo");
    std::fs::create_dir_all(r.join(".codex")).unwrap();
    let foreign = "{\n  \"hooks\": {\n    \"SessionStart\": [\n      {\n        \"hooks\": [\n          {\n            \"type\": \"command\",\n            \"command\": \"abus deliver --hook claude-code\"\n          }\n        ]\n      }\n    ]\n  }\n}\n";
    std::fs::write(r.join(".codex/hooks.json"), foreign).unwrap();
    let mine = "# Project rules\n\nUse tabs.\n";
    std::fs::write(r.join("AGENTS.md"), mine).unwrap();

    // Dry run: prints the change, writes nothing.
    let o = sb.foremain(&r, &["adapter", "install", "codex"]);
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    let text = out(&o);
    assert!(text.contains("dry run: nothing was changed"), "{text}");
    assert!(text.contains("+ ") && text.contains("foremain hook --harness codex tool.before"));
    assert_eq!(
        std::fs::read_to_string(r.join(".codex/hooks.json")).unwrap(),
        foreign
    );
    assert_eq!(std::fs::read_to_string(r.join("AGENTS.md")).unwrap(), mine);
    assert_eq!(
        sb.foremain(&r, &["adapter", "status", "codex"])
            .status
            .code(),
        Some(1)
    );

    // Apply: tagged entries added, the foreign entry kept, backups left.
    let o = sb.foremain(&r, &["adapter", "install", "codex", "--apply"]);
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    let doc: Value =
        serde_json::from_str(&std::fs::read_to_string(r.join(".codex/hooks.json")).unwrap())
            .unwrap();
    let ss = doc["hooks"]["SessionStart"].as_array().unwrap();
    assert_eq!(ss.len(), 2);
    assert_eq!(
        ss[0]["hooks"][0]["command"],
        "abus deliver --hook claude-code"
    );
    assert_eq!(
        doc["hooks"]["PreToolUse"][0]["matcher"],
        "^(Bash|apply_patch)$"
    );
    assert_eq!(doc["hooks"]["SessionEnd"][0]["hooks"][0]["timeout"], 3);
    // The previous file is kept outside the repository.
    let backups = sb.state().join("foremain/backups");
    let kept: Vec<String> = walk(&backups)
        .iter()
        .map(|p| std::fs::read_to_string(p).unwrap())
        .collect();
    assert!(
        kept.iter().any(|t| t == foreign),
        "backup of hooks.json in {}",
        backups.display()
    );
    assert!(kept.iter().any(|t| t == mine), "backup of AGENTS.md");
    assert_no_trace(&r);
    let agents = std::fs::read_to_string(r.join("AGENTS.md")).unwrap();
    assert!(agents.starts_with(mine));
    assert!(agents.contains("<!-- foremain:begin -->") && agents.contains("<!-- foremain:end -->"));
    // The block carries the skills index.
    for skill in [
        "track",
        "closeout",
        "coldstart",
        "bus",
        "handoff",
        "loose-end",
    ] {
        assert!(
            agents.contains(&format!("- **{skill}**: ")),
            "{skill} in {agents}"
        );
    }
    let o = sb.foremain(&r, &["adapter", "status", "codex"]);
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    assert!(out(&o).contains("6 of 6 events wired"));

    // Idempotent.
    let o = sb.foremain(&r, &["adapter", "install", "codex", "--apply"]);
    assert!(out(&o).contains("nothing to change"), "{}", out(&o));

    // A person's edit outside the markers survives uninstall.
    std::fs::write(r.join("AGENTS.md"), format!("{agents}\nMore rules.\n")).unwrap();
    let o = sb.foremain(&r, &["adapter", "uninstall", "codex", "--apply"]);
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    let doc: Value =
        serde_json::from_str(&std::fs::read_to_string(r.join(".codex/hooks.json")).unwrap())
            .unwrap();
    assert_eq!(doc, serde_json::from_str::<Value>(foreign).unwrap());
    let agents = std::fs::read_to_string(r.join("AGENTS.md")).unwrap();
    assert!(!agents.contains("foremain:begin"));
    assert!(
        agents.starts_with(mine) && agents.ends_with("More rules.\n"),
        "{agents}"
    );
    assert_no_trace(&r);
}

#[test]
fn adapter_codex_creates_and_removes_files_it_owns_alone() {
    let sb = Sandbox::new();
    let r = sb.newrepo("fresh");
    let o = sb.foremain(&r, &["adapter", "install", "codex", "--apply"]);
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    assert!(r.join(".codex/hooks.json").is_file() && r.join("AGENTS.md").is_file());
    let o = sb.foremain(&r, &["adapter", "uninstall", "codex", "--apply"]);
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    assert!(!r.join(".codex/hooks.json").exists());
    assert!(!r.join(".codex").exists());
    assert!(!r.join("AGENTS.md").exists());
    assert_eq!(
        sb.git_ok(&r, &["status", "--porcelain", "--ignored"]),
        "",
        "uninstall leaves no trace"
    );
}

#[test]
fn adapter_codex_user_level_writes_codex_home_hooks_and_leaves_the_repo_alone() {
    let sb = Sandbox::new();
    let r = sb.newrepo("user-level");
    let codex_home = sb.home.join(".codex");
    let user = |args: &[&str]| {
        let mut full = vec!["adapter"];
        full.extend_from_slice(args);
        full.push("--user");
        sb.foremain(&r, &full)
    };
    let o = user(&["status", "codex"]);
    assert_eq!(
        o.status.code(),
        Some(1),
        "absent before install: {}",
        out(&o)
    );
    let o = user(&["install", "codex", "--apply"]);
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    assert!(
        out(&o).contains("/hooks"),
        "the trust step is named: {}",
        out(&o)
    );
    assert!(!out(&o).contains("bypass-hook-trust "), "{}", out(&o));
    let v: Value =
        serde_json::from_str(&std::fs::read_to_string(codex_home.join("hooks.json")).unwrap())
            .unwrap();
    let (have, lack) = foremain_adapters::codex::wired_events(&v);
    assert_eq!((have.len(), lack.len()), (6, 0));
    assert!(!r.join(".codex").exists() && !r.join("AGENTS.md").exists());
    assert_eq!(sb.git_ok(&r, &["status", "--porcelain", "--ignored"]), "");
    let o = user(&["status", "codex"]);
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    let o = user(&["uninstall", "codex", "--apply"]);
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    assert!(!codex_home.join("hooks.json").exists());
}

#[test]
fn adapter_codex_refuses_a_file_it_cannot_parse() {
    let sb = Sandbox::new();
    let r = sb.newrepo("bad");
    std::fs::create_dir_all(r.join(".codex")).unwrap();
    std::fs::write(r.join(".codex/hooks.json"), "{ not json").unwrap();
    let o = sb.foremain(&r, &["adapter", "install", "codex", "--apply"]);
    assert_eq!(o.status.code(), Some(1));
    let t = out(&o);
    assert!(
        t.contains("not valid JSON") && t.contains("why:") && t.contains("fix:"),
        "{t}"
    );
    assert_eq!(
        std::fs::read_to_string(r.join(".codex/hooks.json")).unwrap(),
        "{ not json"
    );
}

// ------------------------------------------------------- adapter install git ---

#[test]
fn adapter_git_dry_run_apply_refuse_uninstall() {
    let sb = Sandbox::new();
    let o = sb.foremain(&sb.root, &["adapter", "install", "git"]);
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    assert!(out(&o).contains("dry run"));
    assert!(!sb.shim_dir().exists());
    assert_eq!(
        sb.git(&sb.root, &["config", "--global", "--get", "core.hooksPath"])
            .status
            .code(),
        Some(1)
    );

    let o = sb.foremain(&sb.root, &["adapter", "install", "git", "--apply"]);
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    assert!(
        out(&o).contains("export PATH="),
        "PATH line shown: {}",
        out(&o)
    );
    let link = sb.shim_dir().join("git");
    assert_eq!(
        std::fs::canonicalize(&link).unwrap(),
        std::fs::canonicalize(BIN).unwrap()
    );
    assert_eq!(
        sb.git_ok(&sb.root, &["config", "--global", "--get", "core.hooksPath"]),
        sb.hooks_dir().display().to_string()
    );
    for h in [
        "pre-commit",
        "commit-msg",
        "pre-push",
        "post-checkout",
        "reference-transaction",
    ] {
        let t = std::fs::read_to_string(sb.hooks_dir().join(h)).unwrap();
        assert!(t.contains(&format!("git-hook {h}")), "{h}");
    }
    let o = sb.foremain(&sb.root, &["adapter", "install", "git", "--apply"]);
    assert!(out(&o).contains("nothing to change"), "{}", out(&o));

    let o = sb.foremain(&sb.root, &["adapter", "uninstall", "git", "--apply"]);
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    assert!(!link.exists() && !sb.hooks_dir().exists());
    assert_eq!(
        sb.git(&sb.root, &["config", "--global", "--get", "core.hooksPath"])
            .status
            .code(),
        Some(1)
    );

    // Another hook manager's setting is never replaced.
    sb.git_ok(
        &sb.root,
        &["config", "--global", "core.hooksPath", "/elsewhere"],
    );
    let o = sb.foremain(&sb.root, &["adapter", "install", "git", "--apply"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(out(&o).contains("already /elsewhere"), "{}", out(&o));
    let o = sb.foremain(&sb.root, &["adapter", "uninstall", "git", "--apply"]);
    assert!(out(&o).contains("left alone"));
    assert_eq!(
        sb.git_ok(&sb.root, &["config", "--global", "--get", "core.hooksPath"]),
        "/elsewhere"
    );
}

// --------------------------------------------------------------- the shim ---

/// A PATH with the shim first and, after it, a `git` that logs its argv to
/// `log` and runs the real git.
#[cfg(unix)]
fn shim_path(sb: &Sandbox) -> (String, PathBuf) {
    let shim = sb.shim_dir();
    std::fs::create_dir_all(&shim).unwrap();
    let link = shim.join("git");
    if !link.exists() {
        std::os::unix::fs::symlink(BIN, &link).unwrap();
    }
    let later = sb.root.join("later-bin");
    let log = sb.root.join("real-git.log");
    write_exe(
        &later.join("git"),
        &format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\nexec '{}' \"$@\"\n",
            log.display(),
            real_git().display()
        ),
    );
    let path = format!("{}:{}:{}", shim.display(), later.display(), sys_path());
    (path, log)
}

/// What the shim did with `cmd` run by `sh -c` in `dir`.
#[cfg(unix)]
fn through_shim(sb: &Sandbox, dir: &Path, cmd: &str, path: &str, log: &Path) -> &'static str {
    let _ = std::fs::remove_file(log);
    let o = sb
        .cmd("sh", path)
        .args(["-c", cmd])
        .current_dir(dir)
        .output()
        .unwrap();
    let reached = std::fs::read_to_string(log).unwrap_or_default();
    let err = String::from_utf8_lossy(&o.stderr);
    if err.contains("refused by the foremAIn git shim") {
        assert_eq!(o.status.code(), Some(1), "{cmd}: {err}");
        assert!(
            err.contains("FOREMAIN_ALLOW=destructive-git"),
            "{cmd}: {err}"
        );
        // The refused argv never reached the real git (only fact lookups
        // such as rev-parse may have).
        let argv = cmd.rsplit("git ").next().unwrap_or("");
        assert!(
            !reached.lines().any(|l| l == argv),
            "{cmd} reached the real git: {reached}"
        );
        "deny"
    } else {
        assert!(
            !reached.is_empty(),
            "{cmd}: the real git was not run: {err}"
        );
        "allow"
    }
}

#[cfg(unix)]
#[test]
fn shim_refuses_the_destructive_corpus_from_a_plain_shell() {
    let sb = Sandbox::new();
    let (path, log) = shim_path(&sb);
    let marker = sb.newrepo("marked");
    std::fs::create_dir_all(marker.join(".claude")).unwrap();
    std::fs::write(marker.join(".claude/agent-workflow.yaml"), V1_MARKER).unwrap();
    let plain = sb.newrepo("plainrepo");
    // The git commands of the destructive-git corpus (parity_guards.rs,
    // destructive_git_suite). Commands that are not git (rm -rf .git) are
    // outside what a git shim can see.
    let cases: &[(&str, &str)] = &[
        ("allow", "git push --force-with-lease origin track/foo"),
        ("allow", "git reset HEAD~1"),
        ("allow", "git reset --soft HEAD~1"),
        ("allow", "git reset --mixed"),
        ("allow", "git status"),
        ("allow", "git stash list"),
        ("allow", "git stash show stash@{0}"),
        ("allow", "git restore --staged file.txt"),
        ("allow", "git clean -n"),
        ("allow", "git worktree remove .claude/worktrees/foo"),
        ("allow", "git rebase --abort"),
        ("allow", "git rebase --continue"),
        ("allow", "git branch -d feature/merged"),
        (
            "allow",
            "AGENT_ALLOW_DESTRUCTIVE_GIT=1 git push -f origin x",
        ),
        ("allow", "AGENT_ALLOW_DESTRUCTIVE_GIT=1 git reset --hard"),
        ("allow", "FOREMAIN_ALLOW=destructive-git git reset --hard"),
        ("deny", "git reset --hard origin/main"),
        ("deny", "cd /tmp && git reset --hard HEAD"),
        ("deny", "git -C /repo reset --hard"),
        ("deny", "git push --force origin main"),
        ("deny", "git push -f origin main"),
        ("deny", "git branch -D feature/abandoned"),
        ("deny", "git checkout ."),
        ("deny", "git checkout -- ."),
        ("deny", "git restore ."),
        ("deny", "git clean -fd"),
        ("deny", "git worktree remove --force .claude/worktrees/foo"),
        ("deny", "git stash"),
        ("deny", "git stash push -m wip"),
        ("deny", "git stash save context"),
        ("deny", "git stash pop"),
        ("deny", "git stash apply stash@{0}"),
        ("deny", "git stash drop stash@{1}"),
        ("deny", "git stash clear"),
        ("deny", "git stash branch recovery"),
        ("deny", "git stash create"),
        ("deny", "git stash store -m wip deadbeef"),
        ("deny", "git -C /repo stash push -m wip"),
        // A wrong override names another guard.
        ("deny", "FOREMAIN_ALLOW=main-checkout git reset --hard"),
    ];
    let mut fails = Vec::new();
    for (want, cmd) in cases {
        let got = through_shim(&sb, &marker, cmd, &path, &log);
        if got != *want {
            fails.push(format!("{cmd}: want {want}, got {got}"));
        }
    }
    // Outside a marker repo stash is ordinary; the rest is still refused.
    for (want, cmd) in [
        ("allow", "git stash list"),
        ("allow", "git stash"),
        ("deny", "git reset --hard HEAD"),
        ("deny", "git push --force origin main"),
    ] {
        let got = through_shim(&sb, &plain, cmd, &path, &log);
        if got != want {
            fails.push(format!("plain: {cmd}: want {want}, got {got}"));
        }
    }
    assert!(
        fails.is_empty(),
        "{} of {} differ:\n{}",
        fails.len(),
        cases.len() + 4,
        fails.join("\n")
    );
    // Each refusal is in the audit log.
    let audit = std::fs::read_to_string(sb.state().join("foremain/audit.jsonl")).unwrap();
    assert!(audit.contains("\"via\":\"git-shim\""), "{audit}");
}

#[cfg(unix)]
#[test]
fn shim_never_runs_itself_and_says_when_no_git_is_left() {
    let sb = Sandbox::new();
    let shim = sb.shim_dir();
    std::fs::create_dir_all(&shim).unwrap();
    std::os::unix::fs::symlink(BIN, shim.join("git")).unwrap();
    // A second link to the binary in another directory: still not a git.
    let other = sb.root.join("other");
    std::fs::create_dir_all(&other).unwrap();
    std::os::unix::fs::symlink(BIN, other.join("git")).unwrap();
    let path = format!("{}:{}:/nonexistent", shim.display(), other.display());
    let o = sb
        .cmd(shim.join("git"), &path)
        .arg("--version")
        .current_dir(&sb.root)
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(127), "{}", out(&o));
    let t = out(&o);
    assert!(t.contains("no real git found") && t.contains("fix:"), "{t}");
    // With a real git after it, the shim hands over.
    let (path, _) = shim_path(&sb);
    let o = sb.cmd("git", &path).arg("--version").output().unwrap();
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    assert!(String::from_utf8_lossy(&o.stdout).starts_with("git version"));
}

// ------------------------------------------------- the git hook dispatcher ---

/// Today's dispatcher cases (`agent-tools/tests/run.sh`, git-hooks
/// dispatcher section), through `foremain adapter install git` and real
/// git commands. One deliberate change: foremAIn's post-checkout never moves
/// HEAD (design 13.3), so the opt-in `master_guard: revert` mode of today's
/// dispatcher warns instead of switching back.
#[cfg(unix)]
#[test]
fn dispatch_cases_of_todays_git_hooks() {
    let sb = Sandbox::new();
    let o = sb.foremain(&sb.root, &["adapter", "install", "git", "--apply"]);
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    let r = sb.newrepo("hooks");
    let mut fails: Vec<String> = Vec::new();
    let mut n = 0;
    let mut check = |label: &str, ok: bool| {
        n += 1;
        if !ok {
            fails.push(label.to_owned());
        }
    };
    let branch = |d: &Path| sb.git_ok(d, &["branch", "--show-current"]);
    let ran = sb.root.join("ran");

    write_exe(
        &r.join(".git/hooks/pre-commit"),
        &format!(
            "#!/bin/sh\necho repo-pre-commit-ran >> '{}'\n",
            ran.display()
        ),
    );
    sb.git_ok(&r, &["commit", "-q", "--allow-empty", "-m", "chained"]);
    check(
        "dispatch: chains to the repo's own hook",
        std::fs::read_to_string(&ran)
            .unwrap_or_default()
            .contains("repo-pre-commit-ran"),
    );
    write_exe(&r.join(".git/hooks/pre-commit"), "#!/bin/sh\nexit 1\n");
    check(
        "dispatch: repo hook's refusal stands",
        !sb.git(&r, &["commit", "-q", "--allow-empty", "-m", "refused"])
            .status
            .success(),
    );
    std::fs::remove_file(r.join(".git/hooks/pre-commit")).unwrap();
    sb.git(&r, &["checkout", "-q", "-b", "feature"]);
    check(
        "dispatch: no marker, branch switch allowed",
        branch(&r) == "feature",
    );
    sb.git(&r, &["checkout", "-q", "main"]);
    std::fs::create_dir_all(r.join(".claude")).unwrap();
    std::fs::write(r.join(".claude/agent-workflow.yaml"), "version: 1\n").unwrap();
    let o = sb.git(&r, &["checkout", "-q", "-b", "feature2"]);
    check(
        "dispatch: marker, checkout warns",
        String::from_utf8_lossy(&o.stderr).contains("master-guard: warning"),
    );
    check(
        "dispatch: marker, HEAD not moved by default",
        branch(&r) == "feature2",
    );
    sb.git(&r, &["checkout", "-q", "main"]);
    // Edits carried across a checkout survive.
    std::fs::write(r.join("file.txt"), "original\n").unwrap();
    sb.git_ok(&r, &["add", "file.txt"]);
    sb.git_ok(&r, &["commit", "-q", "-m", "file"]);
    std::fs::write(r.join("file.txt"), "uncommitted edits\n").unwrap();
    std::fs::write(r.join("new.txt"), "staged\n").unwrap();
    sb.git_ok(&r, &["add", "new.txt"]);
    sb.git(&r, &["checkout", "-q", "-b", "experiment"]);
    check(
        "dispatch: uncommitted edit survives",
        std::fs::read_to_string(r.join("file.txt")).unwrap() == "uncommitted edits\n",
    );
    check(
        "dispatch: staged new file survives",
        !sb.git_ok(&r, &["diff", "--cached", "--name-only", "--", "new.txt"])
            .is_empty(),
    );
    let o = sb.git(&r, &["commit", "-q", "-m", "nope"]);
    check(
        "dispatch: pre-commit still refuses off trunk",
        !o.status.success(),
    );
    check(
        "dispatch: the refusal says why and how",
        out(&o).contains("why:") && out(&o).contains("fix:"),
    );
    // Today's opt-in revert mode: foremAIn never moves HEAD.
    std::fs::write(
        r.join(".claude/agent-workflow.yaml"),
        "version: 1\nmaster_guard: revert\n",
    )
    .unwrap();
    sb.git(&r, &["checkout", "-q", "main"]);
    sb.git(&r, &["checkout", "-q", "-b", "experiment2"]);
    check(
        "dispatch: revert mode, dirty tree not moved",
        branch(&r) == "experiment2",
    );
    check(
        "dispatch: revert mode, edits survive",
        std::fs::read_to_string(r.join("file.txt")).unwrap() == "uncommitted edits\n",
    );
    sb.git(&r, &["checkout", "-q", "main"]);
    sb.git_ok(&r, &["commit", "-q", "-am", "edits"]);
    std::fs::write(r.join(".git/info/exclude"), ".claude/worktrees/\n").unwrap();
    sb.git_ok(&r, &["add", ".claude/agent-workflow.yaml"]);
    sb.git_ok(&r, &["commit", "-q", "-m", "marker"]);
    let o = sb.git(&r, &["checkout", "-q", "-b", "feature-rev"]);
    check(
        "deliberate: revert mode, clean tree left where it is, with a warning",
        branch(&r) == "feature-rev"
            && String::from_utf8_lossy(&o.stderr).contains("master-guard: warning"),
    );
    check(
        "dispatch: revert mode, branch kept",
        sb.git(
            &r,
            &["show-ref", "--verify", "--quiet", "refs/heads/feature-rev"],
        )
        .status
        .success(),
    );
    sb.git(&r, &["checkout", "-q", "main"]);
    // A rebase in the main checkout is left alone.
    sb.git_ok(&r, &["push", "-q", "origin", "main"]);
    sb.git_ok(&r, &["branch", "-q", "upstream-work", "main"]);
    let up = sb.root.join("hooks-up");
    sb.git_ok(
        &r,
        &[
            "worktree",
            "add",
            "-q",
            up.to_str().unwrap(),
            "upstream-work",
        ],
    );
    std::fs::write(up.join("up.txt"), "up\n").unwrap();
    sb.git_ok(&up, &["add", "up.txt"]);
    sb.git_ok(&up, &["commit", "-q", "-m", "up"]);
    std::fs::write(r.join("local.txt"), "local\n").unwrap();
    sb.git_ok(&r, &["add", "local.txt"]);
    sb.git_ok(&r, &["commit", "-q", "-m", "local"]);
    sb.git(&r, &["rebase", "-q", "upstream-work"]);
    check(
        "dispatch: rebase in master completes on main",
        branch(&r) == "main",
    );
    check(
        "dispatch: rebase result has both commits",
        r.join("up.txt").is_file() && r.join("local.txt").is_file(),
    );
    std::fs::write(r.join(".claude/agent-workflow.yaml"), "version: 1\n").unwrap();
    let t1 = r.join(".claude/worktrees/t1");
    sb.git(
        &r,
        &[
            "worktree",
            "add",
            "-q",
            t1.to_str().unwrap(),
            "-b",
            "track/t1",
        ],
    );
    check(
        "dispatch: linked worktree unaffected",
        branch(&t1) == "track/t1",
    );
    let o = sb.git(&t1, &["commit", "--allow-empty", "-m", "no trailer"]);
    check(
        "dispatch: missing trailer warns",
        String::from_utf8_lossy(&o.stderr).contains("lacks [track: t1]"),
    );
    let o = sb.git(&t1, &["commit", "--allow-empty", "-m", "ok\n\n[track: t1]"]);
    check(
        "dispatch: trailer present, no warning",
        o.status.success() && !String::from_utf8_lossy(&o.stderr).contains("lacks"),
    );
    std::fs::write(
        r.join(".claude/agent-workflow.yaml"),
        "master_readonly: false\n",
    )
    .unwrap();
    sb.git(&r, &["checkout", "-q", "-b", "feature3"]);
    check(
        "dispatch: master_readonly false, allowed",
        branch(&r) == "feature3",
    );
    assert!(
        fails.is_empty(),
        "{} of {n} dispatch cases differ:\n{}",
        fails.len(),
        fails.join("\n")
    );
    // 18 cases of today's suite (one of them the deliberate change) plus
    // the refusal-text check.
    assert!(n >= 19, "only {n} cases ran");
}

#[cfg(unix)]
#[test]
fn dispatch_pre_push_check_scan_and_stdin() {
    let sb = Sandbox::new();
    assert!(
        sb.foremain(&sb.root, &["adapter", "install", "git", "--apply"])
            .status
            .success()
    );
    let r = sb.newrepo("push");
    sb.git_ok(&r, &["checkout", "-q", "-b", "topic"]);
    sb.git_ok(&r, &["commit", "-q", "--allow-empty", "-m", "c"]);
    // The repo's own pre-push hook still reads git's refs on stdin.
    let got = sb.root.join("repo-hook-stdin");
    write_exe(
        &r.join(".git/hooks/pre-push"),
        &format!("#!/bin/sh\ncat > '{}'\n", got.display()),
    );
    // A scan that refuses when it sees the ref, and records its stdin.
    let scan_in = sb.root.join("scan-stdin");
    let scan = sb.root.join("scan.sh");
    write_exe(
        &scan,
        &format!(
            "#!/bin/sh\ncat > '{}'\ngrep -q refs/heads/topic '{}' && [ \"$SCAN_SAYS\" = no ] && exit 3\nexit 0\n",
            scan_in.display(),
            scan_in.display()
        ),
    );
    sb.git_ok(
        &r,
        &["config", "foremain.prePushScan", scan.to_str().unwrap()],
    );
    let o = sb.git(&r, &["push", "-q", "origin", "topic"]);
    assert!(o.status.success(), "{}", out(&o));
    let refs = std::fs::read_to_string(&got).unwrap();
    assert!(refs.contains("refs/heads/topic"), "repo hook stdin: {refs}");
    assert_eq!(
        std::fs::read_to_string(&scan_in).unwrap().trim(),
        refs.trim()
    );
    // The scan refuses: the push stops and the repo hook is not reached.
    std::fs::remove_file(&got).unwrap();
    sb.git_ok(&r, &["commit", "-q", "--allow-empty", "-m", "d"]);
    let o = sb
        .cmd("git", &sys_path())
        .env("SCAN_SAYS", "no")
        .args(["push", "-q", "origin", "topic"])
        .current_dir(&r)
        .output()
        .unwrap();
    assert!(!o.status.success());
    assert!(
        out(&o).contains("secret scan") && out(&o).contains("exited 3"),
        "{}",
        out(&o)
    );
    assert!(!got.exists());
    // Skipped once with the documented switch.
    let o = sb
        .cmd("git", &sys_path())
        .env("SCAN_SAYS", "no")
        .env("FOREMAIN_PRE_PUSH_SCAN", "off")
        .args(["push", "-q", "origin", "topic"])
        .current_dir(&r)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", out(&o));
    sb.git_ok(&r, &["config", "--unset", "foremain.prePushScan"]);
    // The repo's check: a red check refuses the push.
    std::fs::write(
        r.join(".foremain.yaml"),
        "schema_version: 2\nmaster_readonly: false\ncheck: \"exit 4\"\n",
    )
    .unwrap();
    sb.git_ok(&r, &["commit", "-q", "--allow-empty", "-m", "e"]);
    let o = sb.git(&r, &["push", "-q", "origin", "topic"]);
    assert!(!o.status.success());
    assert!(out(&o).contains("check failed (exit 4)"), "{}", out(&o));
    std::fs::write(
        r.join(".foremain.yaml"),
        "schema_version: 2\ncheck: \"true\"\n",
    )
    .unwrap();
    let o = sb.git(&r, &["push", "-q", "origin", "topic"]);
    assert!(o.status.success(), "{}", out(&o));
}

#[cfg(unix)]
#[test]
fn dispatch_commit_msg_agent_refs_is_opt_in_and_hooks_can_be_bypassed() {
    let sb = Sandbox::new();
    assert!(
        sb.foremain(&sb.root, &["adapter", "install", "git", "--apply"])
            .status
            .success()
    );
    let r = sb.newrepo("msgs");
    let vendor = concat!("see https://claude", ".ai/code/x"); // no-personal: allow
    // Off by default.
    assert!(
        sb.git(&r, &["commit", "-q", "--allow-empty", "-m", vendor])
            .status
            .success()
    );
    // On through the marker.
    std::fs::write(
        r.join(".foremain.yaml"),
        "schema_version: 2\nmaster_readonly: false\npolicies:\n  agent_refs: \"on\"\n",
    )
    .unwrap();
    let o = sb.git(&r, &["commit", "-q", "--allow-empty", "-m", vendor]);
    assert!(!o.status.success());
    assert!(out(&o).contains("FOREMAIN_ALLOW=agent-refs"), "{}", out(&o));
    let o = sb
        .cmd("git", &sys_path())
        .env("FOREMAIN_ALLOW", "agent-refs")
        .args(["commit", "-q", "--allow-empty", "-m", vendor])
        .current_dir(&r)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", out(&o));
    assert!(
        sb.git(
            &r,
            &["commit", "-q", "--allow-empty", "-m", "plain message"]
        )
        .status
        .success()
    );
    // FOREMAIN_GIT_HOOKS=off skips foremAIn's checks but still chains.
    let ran = sb.root.join("ran");
    write_exe(
        &r.join(".git/hooks/commit-msg"),
        &format!("#!/bin/sh\necho chained >> '{}'\n", ran.display()),
    );
    let o = sb
        .cmd("git", &sys_path())
        .env("FOREMAIN_GIT_HOOKS", "off")
        .args(["commit", "-q", "--allow-empty", "-m", vendor])
        .current_dir(&r)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", out(&o));
    assert!(std::fs::read_to_string(&ran).unwrap().contains("chained"));
    // A repo hook that still carries today's master-guard is left to run alone.
    let r2 = sb.newrepo("legacy");
    std::fs::create_dir_all(r2.join(".claude")).unwrap();
    std::fs::write(r2.join(".claude/agent-workflow.yaml"), "version: 1\n").unwrap();
    write_exe(
        &r2.join(".git/hooks/pre-commit"),
        "#!/bin/sh\n# master-guard (repo copy)\nexit 0\n",
    );
    sb.git(&r2, &["checkout", "-q", "-b", "side"]);
    assert!(
        sb.git(&r2, &["commit", "-q", "--allow-empty", "-m", "x"])
            .status
            .success()
    );
    let _ = git;
}

// ------------------------------------------------------------ foremain run ---

#[cfg(unix)]
#[test]
fn run_registers_passes_identity_and_checks_after_exit() {
    let sb = Sandbox::new();
    let r = sb.newrepo("runrepo");
    std::fs::write(
        r.join(".foremain.yaml"),
        "schema_version: 2\ncheck: \"exit 1\"\n",
    )
    .unwrap();
    let seen = sb.root.join("seen");
    let agent = sb.root.join("bin/fake-agent");
    write_exe(
        &agent,
        &format!(
            "#!/bin/sh\necho \"$FOREMAIN_HARNESS $FOREMAIN_SESSION_ID $AGENT_PROVIDER $*\" > '{}'\nexit 3\n",
            seen.display()
        ),
    );
    let o = sb.foremain(
        &r,
        &[
            "run",
            "codex",
            "--program",
            agent.to_str().unwrap(),
            "--",
            "exec",
            "--json",
        ],
    );
    assert_eq!(
        o.status.code(),
        Some(3),
        "the agent's exit code: {}",
        out(&o)
    );
    let s = std::fs::read_to_string(&seen).unwrap();
    let parts: Vec<&str> = s.split_whitespace().collect();
    assert_eq!(parts[0], "codex");
    assert!(parts[1].starts_with("run-"));
    assert_eq!(parts[2], "codex");
    assert_eq!(&parts[3..], ["exec", "--json"]);
    assert!(out(&o).contains("CHECK FAILED"), "{}", out(&o));
    let reg = sb
        .state()
        .join(format!("foremain/sessions/codex-{}.json", parts[1]));
    let rec: Value = serde_json::from_slice(&std::fs::read(&reg).unwrap()).unwrap();
    assert_eq!(rec["state"], "closed");
    assert_eq!(rec["harness"], "codex");

    std::fs::write(
        r.join(".foremain.yaml"),
        "schema_version: 2\ncheck: \"true\"\n",
    )
    .unwrap();
    let o = sb.foremain(&r, &["run", "aider", "--program", agent.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(3));
    assert!(out(&o).contains("check passed"), "{}", out(&o));

    let o = sb.foremain(&r, &["run", "nosuch"]);
    assert_eq!(o.status.code(), Some(2));
    assert!(out(&o).contains("unknown harness"));
    let o = sb.foremain(&r, &["run", "codex", "--program", "/nonexistent/agent"]);
    assert_eq!(o.status.code(), Some(127));
    assert!(out(&o).contains("fix:"));
}

/// Wait up to ten seconds for `p` to exist.
#[cfg(unix)]
fn wait_for(p: &Path) {
    let start = std::time::Instant::now();
    while !p.exists() {
        assert!(
            start.elapsed() < std::time::Duration::from_secs(10),
            "{} never appeared",
            p.display()
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

#[cfg(unix)]
#[test]
fn run_outlives_ctrl_c_closes_the_session_and_checks() {
    // Regression: Ctrl-C reaches the whole foreground process group. foremAIn
    // died of it while the agent, which takes Ctrl-C to interrupt a turn, ran
    // on orphaned; the session stayed open and the check never ran.
    use std::os::unix::process::CommandExt;
    let sb = Sandbox::new();
    let r = sb.newrepo("sigrepo");
    std::fs::write(
        r.join(".foremain.yaml"),
        "schema_version: 2\ncheck: \"true\"\n",
    )
    .unwrap();
    let (ready, release, done) = (
        sb.root.join("ready"),
        sb.root.join("release"),
        sb.root.join("done"),
    );
    let agent = sb.root.join("bin/interruptible-agent");
    write_exe(
        &agent,
        &format!(
            "#!/bin/sh\ntrap 'echo interrupted' INT\necho \"$FOREMAIN_SESSION_ID\" > '{ready}'\nwhile [ ! -e '{release}' ]; do sleep 0.05; done\necho finished > '{done}'\n",
            ready = ready.display(),
            release = release.display(),
            done = done.display()
        ),
    );
    let child = sb
        .cmd(BIN, &sys_path())
        .args(["run", "codex", "--program", agent.to_str().unwrap()])
        .current_dir(&r)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()
        .unwrap();
    wait_for(&ready);
    // What a terminal does on Ctrl-C: SIGINT to every process in the group.
    let k = Command::new("kill")
        .args(["-INT", "--", &format!("-{}", child.id())])
        .status()
        .unwrap();
    assert!(k.success());
    std::thread::sleep(std::time::Duration::from_millis(200));
    std::fs::write(&release, "").unwrap();
    let o = child.wait_with_output().unwrap();
    assert_eq!(o.status.code(), Some(0), "foremain survived: {}", out(&o));
    assert!(done.exists(), "the agent ran to its end");
    assert!(out(&o).contains("check passed"), "{}", out(&o));
    let id = std::fs::read_to_string(&ready).unwrap();
    let reg = sb
        .state()
        .join(format!("foremain/sessions/codex-{}.json", id.trim()));
    let rec: Value = serde_json::from_slice(&std::fs::read(&reg).unwrap()).unwrap();
    assert_eq!(rec["state"], "closed");

    // An agent that Ctrl-C ends: foremAIn exits 128 + SIGINT.
    write_exe(&agent, "#!/bin/sh\nkill -INT $$\nsleep 5\n");
    let o = sb.foremain(&r, &["run", "codex", "--program", agent.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(130), "{}", out(&o));
}

/// Every file under `dir`, recursively.
fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return out;
    };
    for e in rd.filter_map(Result::ok) {
        let p = e.path();
        if p.is_dir() {
            out.extend(walk(&p));
        } else {
            out.push(p);
        }
    }
    out
}

/// No backup or temp file of foremAIn's in the work tree.
fn assert_no_trace(repo: &Path) {
    let stray: Vec<PathBuf> = walk(repo)
        .into_iter()
        .filter(|p| !p.starts_with(repo.join(".git")))
        .filter(|p| p.to_string_lossy().contains("foremain"))
        .collect();
    assert!(
        stray.is_empty(),
        "foremAIn left files in the repo: {stray:?}"
    );
}
