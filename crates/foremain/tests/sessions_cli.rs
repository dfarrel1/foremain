//! Phase 6 through the binary: the needs-you queue end to end (raise,
//! list, answer, delivery by the `prompt.submit` hook exactly once), lens
//! asks, `top --json`, `sessions scan|open --dry-run`, the keeper unit (dry
//! run) and Overwatch's opt-in state, `map`, and the refusals.
//!
//! Every run has a cleared environment, a temporary HOME and state
//! directory, and a PATH holding only `git`, so no terminal is ever opened.

#![allow(
    clippy::many_single_char_names,
    clippy::struct_field_names,
    clippy::format_collect
)]

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use foremain_core::ask::ANSWER_FRAME;
use serde_json::Value;

const FIX: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/sessions");

struct W {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    home: PathBuf,
    bin: PathBuf,
}

struct Out {
    code: i32,
    out: String,
    err: String,
}

fn which(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|d| d.join(name))
        .find(|p| p.is_file())
}

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for e in fs::read_dir(from).unwrap().flatten() {
        let p = e.path();
        let t = to.join(e.file_name());
        if p.is_dir() {
            copy_dir(&p, &t);
        } else {
            fs::copy(&p, &t).unwrap();
        }
    }
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

impl W {
    fn new(with_fixture: bool) -> W {
        let tmp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(tmp.path()).unwrap();
        let home = root.join("home");
        let bin = root.join("bin");
        fs::create_dir_all(&bin).unwrap();
        fs::create_dir_all(&home).unwrap();
        #[cfg(unix)]
        if let Some(g) = which("git") {
            std::os::unix::fs::symlink(g, bin.join("git")).unwrap();
        }
        if with_fixture {
            copy_dir(&Path::new(FIX).join("home"), &home);
            // Shift the fixture's clock to now: each file keeps its age.
            let meta: Value =
                serde_json::from_str(&fs::read_to_string(home.join("fixture.json")).unwrap())
                    .unwrap();
            let fixed = meta["now"].as_u64().unwrap();
            for (rel, t) in meta["mtimes"].as_object().unwrap() {
                let age = fixed - t.as_u64().unwrap();
                let when = std::time::UNIX_EPOCH + std::time::Duration::from_secs(now() - age);
                fs::File::options()
                    .write(true)
                    .open(home.join(rel))
                    .unwrap()
                    .set_modified(when)
                    .unwrap();
            }
            // No fixture pid may name a real process here (low pids are
            // system processes on some computers): point each at a pid
            // above any system's limit.
            for e in fs::read_dir(home.join(".claude/sessions"))
                .unwrap()
                .flatten()
            {
                if let Ok(mut v) =
                    serde_json::from_str::<Value>(&fs::read_to_string(e.path()).unwrap())
                {
                    let pid = v["pid"].as_i64().unwrap_or(0);
                    v["pid"] = (2_000_000_000 + pid).into();
                    fs::write(e.path(), v.to_string()).unwrap();
                }
            }
            // The Codex registry entry, as its hook would write it a moment ago.
            let rec = home
                .join("state/foremain/sessions/codex-0193a1b2-c3d4-7e8f-9a0b-1c2d3e4f5a6b.json");
            let mut v: Value = serde_json::from_str(&fs::read_to_string(&rec).unwrap()).unwrap();
            v["last_activity"] =
                foremain_core::session::rfc3339(i64::try_from(now()).unwrap() - 30).into();
            fs::write(&rec, v.to_string()).unwrap();
        }
        W {
            _tmp: tmp,
            root,
            home,
            bin,
        }
    }

    fn run_env(
        &self,
        args: &[&str],
        stdin: &str,
        envs: &[(&str, &str)],
        cwd: Option<&Path>,
    ) -> Out {
        let mut c = Command::new(env!("CARGO_BIN_EXE_foremain"));
        c.env_clear()
            .env("HOME", &self.home)
            .env("PATH", &self.bin)
            .env("XDG_STATE_HOME", self.home.join("state"))
            .env("XDG_CONFIG_HOME", self.home.join("config"))
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("LANG", "C")
            .current_dir(cwd.unwrap_or(&self.root))
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (k, v) in envs {
            c.env(k, v);
        }
        let mut child = c.spawn().unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(stdin.as_bytes())
            .unwrap();
        let o = child.wait_with_output().unwrap();
        Out {
            code: o.status.code().unwrap_or(-1),
            out: String::from_utf8_lossy(&o.stdout).into_owned(),
            err: String::from_utf8_lossy(&o.stderr).into_owned(),
        }
    }

    fn run(&self, args: &[&str]) -> Out {
        self.run_env(args, "", &[], None)
    }

    fn hook(&self, harness: &str, event: &str, sid: &str) -> Out {
        let input = serde_json::json!({"session_id": sid, "hook_event_name": "UserPromptSubmit", "prompt": "next", "cwd": self.root.display().to_string()});
        self.run_env(
            &["hook", "--harness", harness, event],
            &input.to_string(),
            &[],
            None,
        )
    }
}

/// An ask raised from a session's shell, answered in `foremain asks`, is
/// delivered into that session's next prompt by its hook, exactly once.
#[test]
fn ask_raised_answered_delivered_once_by_the_hook() {
    let w = W::new(false);
    let me = [
        ("FOREMAIN_HARNESS", "claude-code"),
        ("FOREMAIN_SESSION_ID", "sess-1"),
    ];
    let r = w.run_env(
        &[
            "asks",
            "raise",
            "Ship the migration now?",
            "-o",
            "*yes",
            "-o",
            "no",
            "--why",
            "prod is quiet",
            "--json",
        ],
        "",
        &me,
        None,
    );
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    let ask: Value = serde_json::from_str(&r.out).unwrap();
    let id = ask["id"].as_str().unwrap().to_owned();
    assert_eq!(ask["harness"], "claude-code");
    assert_eq!(ask["route"], "self");
    assert!(
        w.home
            .join(format!("state/foremain/asks/{id}.json"))
            .is_file()
    );

    let l = w.run(&["asks", "list"]);
    assert!(
        l.out.contains(&id)
            && l.out.contains("1. yes  (recommended)")
            && l.out.contains("why: prod is quiet"),
        "{}",
        l.out
    );
    assert_eq!(
        w.hook("claude-code", "prompt.submit", "sess-1").out,
        "",
        "open ask: nothing delivered"
    );

    let a = w.run(&["asks", "answer", &id[..8], "1"]);
    assert_eq!(a.code, 0, "{}", a.err);
    assert!(a.out.contains("answered") && a.out.contains("yes"));

    assert_eq!(
        w.hook("claude-code", "prompt.submit", "someone-else").out,
        "",
        "another session gets nothing"
    );
    let h = w.hook("claude-code", "prompt.submit", "sess-1");
    let v: Value =
        serde_json::from_str(&h.out).unwrap_or_else(|_| panic!("hook json: {}{}", h.out, h.err));
    let ctx = v["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap();
    assert!(
        ctx.contains(ANSWER_FRAME) && ctx.contains("answered \"yes\""),
        "{ctx}"
    );
    assert_eq!(
        w.hook("claude-code", "prompt.submit", "sess-1").out,
        "",
        "delivered exactly once"
    );

    let l = w.run(&["asks", "list", "--all", "--json"]);
    let all: Value = serde_json::from_str(&l.out).unwrap();
    assert_eq!(all[0]["delivered"], true);

    // Answering again is refused with what, why and how.
    let again = w.run(&["asks", "answer", &id, "no"]);
    assert_eq!(again.code, 1);
    assert!(
        again.err.contains("already answered") && again.err.contains("fix:"),
        "{}",
        again.err
    );
    let unknown = w.run(&["asks", "answer", "zzz", "x"]);
    assert!(unknown.err.contains("no ask with id") && unknown.err.contains("fix:"));
}

/// The phase gate's Codex case: an ask raised from a Codex session is
/// answered in `foremain asks` and delivered on that session's next prompt
/// by the Codex hook, exactly once.
#[test]
fn ask_from_codex_is_answered_and_delivered_once() {
    let w = W::new(false);
    let me = [
        ("FOREMAIN_HARNESS", "codex"),
        ("FOREMAIN_SESSION_ID", "0193a1b2-c3d4"),
    ];
    let r = w.run_env(
        &["asks", "raise", "Use the v2 schema?", "--json"],
        "",
        &me,
        None,
    );
    let id = serde_json::from_str::<Value>(&r.out).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        w.run(&["asks", "answer", &id, "yes,", "with", "a", "migration"])
            .code,
        0
    );
    assert_eq!(
        w.hook("claude-code", "prompt.submit", "0193a1b2-c3d4").out,
        "",
        "not a Claude Code session"
    );
    let h = w.hook("codex", "prompt.submit", "0193a1b2-c3d4");
    assert_eq!(h.code, 0, "{}", h.err);
    assert!(
        h.out.contains("answered \\\"yes, with a migration\\\""),
        "{}{}",
        h.out,
        h.err
    );
    assert_eq!(
        w.hook("codex", "prompt.submit", "0193a1b2-c3d4").out,
        "",
        "delivered exactly once"
    );
    // A dismissal reaches the session too.
    let r = w.run_env(&["asks", "raise", "Second?", "--json"], "", &me, None);
    let id = serde_json::from_str::<Value>(&r.out).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        w.run(&["asks", "dismiss", &id, "--reason", "not now"]).code,
        0
    );
    let dir = w.home.join("state/foremain/asks");
    let got = foremain::sessions::asks::deliver(&dir, "codex", "0193a1b2-c3d4", 3)
        .unwrap()
        .unwrap();
    assert!(got.contains("dismissed (not now)"));
}

/// A lens ask is listed and answered here, written back in lens's format so
/// lens delivers it; foremAIn's hook never delivers it too.
#[test]
fn lens_asks_are_answered_in_place() {
    let w = W::new(false);
    let dir = w.home.join(".claude/lens/asks");
    fs::create_dir_all(&dir).unwrap();
    let lens = r#"{"id":"mx14hpjt-453452d7","sessionId":"453452d7-aaaa","session":"widgets","machine":"host-a","at":1795913438105,"status":"open","cls":"accountability","title":"Deploy now?","why":"live","options":[{"name":"yes","consequence":"c","tags":["risk-live"],"tradeoffs":[],"recommended":true},{"name":"wait","consequence":"d","tags":[],"tradeoffs":[]}],"ifSilent":"wait"}"#;
    fs::write(dir.join("mx14hpjt-453452d7.json"), lens).unwrap();
    fs::write(dir.join("broken.json"), "{").unwrap();
    let l = w.run(&["asks", "list"]);
    assert!(l.out.contains("Deploy now?"), "{}", l.out);
    assert!(
        l.err.contains("broken.json"),
        "a bad file is reported, the rest still listed"
    );
    assert_eq!(w.run(&["asks", "answer", "mx14", "2"]).code, 0);
    let v: Value =
        serde_json::from_str(&fs::read_to_string(dir.join("mx14hpjt-453452d7.json")).unwrap())
            .unwrap();
    assert_eq!(
        (
            v["status"].as_str(),
            v["answer"].as_str(),
            v["cls"].as_str()
        ),
        (Some("answered"), Some("wait"), Some("accountability"))
    );
    assert_eq!(
        w.hook("claude-code", "prompt.submit", "453452d7-aaaa").out,
        "",
        "lens delivers its own asks"
    );
}

#[test]
fn top_json_scan_and_open_dry_run() {
    let w = W::new(true);
    // A `claude` that takes a moment to report usage, as the real one does.
    let fake = w.bin.join("slow-claude");
    fs::write(
        &fake,
        "#!/bin/sh\nsleep 1\necho 'Current session: 5% used'\n",
    )
    .unwrap();
    fs::set_permissions(&fake, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let t = w.run_env(
        &["top", "--json"],
        "",
        &[("CLAUDE_BIN", fake.to_str().unwrap())],
        None,
    );
    assert_eq!(t.code, 0, "{}", t.err);
    let v: Value = serde_json::from_str(&t.out).unwrap();
    assert_eq!(v["schema_version"], 1);
    let sessions = v["sessions"].as_array().unwrap();
    // The fixture's pids are not running here, so only the Codex session shows.
    assert_eq!(sessions.len(), 1, "{sessions:?}");
    assert_eq!(sessions[0]["harness"], "codex");
    // `top --json` exits after printing (another computer runs it over SSH),
    // so the account collector it starts must outlive it and write the cache.
    let cache = w.home.join("state/foremain/accounts.json");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !cache.exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(cache.exists(), "top --json left no account cache");

    let s = w.run(&["sessions", "scan", "--json"]);
    let rows: Value = serde_json::from_str(&s.out).unwrap();
    let ids: Vec<&str> = rows
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap())
        .collect();
    assert!(
        ids.contains(&"aaaaaaaa-0000-4000-8000-000000000008")
            && ids.contains(&"0193a1b2-dead-7e8f-9a0b-1c2d3e4f5a6b"),
        "{ids:?}"
    );
    let text = w.run(&["sessions", "scan"]);
    assert!(
        text.out.contains("dead session(s) active in the last 24h")
            && text.out.contains("foremain sessions open")
    );

    let o = w.run_env(
        &["sessions", "open", "--dry-run"],
        "aaaaaaaa-0000-4000-8000-000000000008|docs|kick\n",
        &[],
        None,
    );
    assert_eq!(o.code, 0, "{}", o.err);
    assert!(
        o.out
            .contains("note aaaaaaaa: kick needs --kick; resuming idle"),
        "{}",
        o.out
    );
    assert!(o.out.contains("--permission-mode acceptEdits"));
    assert!(o.out.contains("# would write"));
    assert!(
        !w.home.join("state/foremain/sessions/launch").exists(),
        "dry run writes nothing"
    );
    assert!(
        !w.home
            .join("state/foremain/sessions/tab-names.json")
            .exists()
    );
    let skip = w.run(&[
        "sessions",
        "open",
        "--dry-run",
        "--skip-permissions",
        "aaaaaaaa-0000-4000-8000-000000000008|docs|-",
    ]);
    assert!(skip.out.contains("--dangerously-skip-permissions"));
    let bad = w.run(&["sessions", "open", "--dry-run", "not an id|x|-"]);
    assert_eq!(bad.code, 1);
    assert!(bad.err.contains("line 1"));
    let term = w.run(&[
        "sessions",
        "open",
        "--terminal",
        "kitty",
        "aaaaaaaa-0000-4000-8000-000000000008|docs|-",
    ]);
    assert!(
        term.err.contains("not one of iterm, wezterm, tmux") && term.err.contains("fix:"),
        "{}",
        term.err
    );
}

#[test]
fn keeper_dry_run_and_overwatch_opt_in() {
    let w = W::new(false);
    let k = w.run(&["sessions", "keeper", "install"]);
    assert_eq!(k.code, 0, "{}", k.err);
    assert!(k.out.contains("would write") && k.out.contains("keeper") && k.out.contains("--apply"));
    assert!(k.out.contains("run</string>") || k.out.contains("sessions keeper run"));
    assert!(
        !w.home.join("Library/LaunchAgents").exists() && !w.home.join("config/systemd").exists(),
        "dry run writes nothing"
    );
    assert!(
        w.run(&["sessions", "keeper", "status"])
            .out
            .contains("not installed")
    );

    assert!(
        w.run(&["sessions", "overwatch", "status"])
            .out
            .contains("off (opt-in")
    );
    let e = w.run(&["sessions", "overwatch", "enable", "--terminal", "tmux"]);
    assert!(
        e.out.contains("Overwatch enabled (claude-code)")
            && e.out.contains("Could not open it now"),
        "{}{}",
        e.out,
        e.err
    );
    assert!(
        w.run(&["sessions", "overwatch", "status"])
            .out
            .contains("enabled in claude-code")
    );
    let script = fs::read_to_string(w.home.join("state/foremain/sessions/launch/overwatch.sh"))
        .unwrap_or_default();
    assert!(!script.contains("dangerously"), "no skip flag unless asked");
    assert_eq!(w.run(&["sessions", "overwatch", "disable"]).code, 0);
    assert!(
        w.run(&["sessions", "overwatch", "status"])
            .out
            .contains("disabled")
    );
    let pi = w.run(&["sessions", "overwatch", "enable", "--harness", "pi"]);
    assert!(pi.err.contains("designed, not built") && pi.err.contains("fix:"));
}

#[test]
fn map_and_publish_refusal() {
    let w = W::new(false);
    let repo = w.root.join("widgets");
    fs::create_dir_all(&repo).unwrap();
    let g = Command::new(w.bin.join("git"))
        .args(["init", "-q"])
        .current_dir(&repo)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .status()
        .unwrap();
    assert!(g.success());
    let me = [
        ("FOREMAIN_HARNESS", "codex"),
        ("FOREMAIN_SESSION_ID", "c-9"),
    ];
    w.run_env(&["asks", "raise", "Which schema?"], "", &me, Some(&repo));
    let m = w.run_env(&["map"], "", &[], Some(&repo));
    assert_eq!(m.code, 0, "{}", m.err);
    for want in [
        "WORK MAP",
        "TRACKS (0)",
        "SESSIONS (0)",
        "OPEN ASKS (1)",
        "Which schema?",
        "RECENT BUS",
    ] {
        assert!(m.out.contains(want), "{want} in\n{}", m.out);
    }
    let j: Value =
        serde_json::from_str(&w.run_env(&["map", "--json"], "", &[], Some(&repo)).out).unwrap();
    assert_eq!(j["schema_version"], 1);
    let p = w.run(&["sessions", "publish"]);
    assert_eq!(p.code, 1);
    assert!(p.err.contains("no bus") && p.err.contains("fix:"));
}

/// The live view needs a terminal: with piped stdio it refuses, names the
/// plain-text alternatives, and writes nothing to stdout.
#[test]
fn top_without_a_terminal_names_once_and_json() {
    let w = W::new(false);
    let o = w.run(&["top", "--width", "50"]);
    assert_eq!(o.code, 2, "stderr: {}", o.err);
    assert!(o.out.is_empty(), "stdout: {:?}", o.out);
    assert!(
        o.err.contains("needs a terminal; use --once or --json"),
        "stderr: {}",
        o.err
    );
}

#[test]
fn handoff_names_a_session_it_cannot_find_and_sends_nothing() {
    let w = W::new(false);
    let o = w.run(&["sessions", "handoff", "no-such-session", "--dry-run"]);
    assert_eq!(o.code, 1, "{}", o.err);
    assert!(
        o.err.contains("foremain sessions handoff") && o.err.contains("no-such-session"),
        "stderr: {}",
        o.err
    );
    let h = w.run(&["sessions", "handoff", "--help"]);
    assert_eq!(h.code, 0, "{}", h.err);
    for word in ["--timeout", "--model", "--no-restart", "--dry-run"] {
        assert!(h.out.contains(word), "help lacks {word}: {}", h.out);
    }
}

#[test]
fn spawn_worker_needs_a_real_account_and_brief_and_dry_run_starts_nothing() {
    let w = W::new(false);
    let brief = w.home.join("brief.md");
    fs::write(&brief, "do the item\n").unwrap();
    let b = brief.display().to_string();
    let o = w.run(&[
        "sessions",
        "spawn-worker",
        "w1",
        "--brief",
        &b,
        "--account",
        "nope",
    ]);
    assert_eq!(o.code, 1, "{}", o.err);
    assert!(
        o.err
            .contains(".claude-acct-nope: no such account directory"),
        "{}",
        o.err
    );
    fs::create_dir_all(w.home.join(".claude-acct-gov")).unwrap();
    let o = w.run(&[
        "sessions",
        "spawn-worker",
        "w1",
        "--brief",
        &b,
        "--account",
        "gov",
        "--dry-run",
    ]);
    assert_eq!(o.code, 0, "{}", o.err);
    assert!(
        o.out
            .contains("--permission-mode bypassPermissions --model claude-opus-5-5 --name w1"),
        "{}",
        o.out
    );
    assert!(o.out.contains(".claude-acct-gov"), "{}", o.out);
    let o = w.run(&[
        "sessions",
        "spawn-worker",
        "w 1",
        "--brief",
        &b,
        "--account",
        "gov",
    ]);
    assert_eq!(o.code, 1, "{}", o.err);
}
