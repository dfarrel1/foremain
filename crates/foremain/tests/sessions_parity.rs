//! Phase 6 parity (design 17): the same session list, dead-session scan and
//! reopen commands as today's `session-top` and `session-recover`, over a
//! fixture `~/.claude` built from real file shapes, plus Codex sessions.
//!
//! The goldens in `fixtures/sessions/golden/` are what today's tools printed
//! over this fixture with the same fixed clock and process table; how they
//! were produced is in `fixtures/sessions/README.md`.

#![allow(
    clippy::many_single_char_names,
    clippy::struct_field_names,
    clippy::format_collect
)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use foremain::sessions::ctx::{Ctx, Probe, SessionsConfig};
use foremain::sessions::{collect, recover};
use foremain_core::recover::parse_specs;
use foremain_core::session_view::View;
use serde_json::Value;

const FIX: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/sessions");

struct Fake {
    alive: BTreeSet<i64>,
    lines: String,
}

impl Probe for Fake {
    fn alive(&self, pid: i64) -> bool {
        self.alive.contains(&pid)
    }
    fn stats(&self) -> BTreeMap<i64, (f64, u64)> {
        BTreeMap::new()
    }
    fn command_lines(&self) -> String {
        self.lines.clone()
    }
    fn claude_agents(&self) -> Option<String> {
        None
    }
    fn config_dir(&self, _pid: i64) -> Option<String> {
        None
    }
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

struct World {
    _tmp: tempfile::TempDir,
    home: PathBuf,
    now: i64,
    alive: BTreeSet<i64>,
}

fn world() -> World {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    copy_dir(&Path::new(FIX).join("home"), &home);
    let meta: Value =
        serde_json::from_str(&fs::read_to_string(home.join("fixture.json")).unwrap()).unwrap();
    for (rel, t) in meta["mtimes"].as_object().unwrap() {
        let when = std::time::UNIX_EPOCH + std::time::Duration::from_secs(t.as_u64().unwrap());
        fs::File::options()
            .write(true)
            .open(home.join(rel))
            .unwrap()
            .set_modified(when)
            .unwrap();
    }
    World {
        now: meta["now"].as_i64().unwrap(),
        alive: meta["alive"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_i64().unwrap())
            .collect(),
        home,
        _tmp: tmp,
    }
}

fn ctx(w: &World, lines: &str) -> Ctx {
    Ctx {
        home: w.home.clone(),
        state: w.home.join("state/foremain"),
        env: foremain_bus::Env::from_pairs([("HOME", w.home.display().to_string())]),
        now: w.now,
        machine: "host-a".into(),
        config: SessionsConfig::default(),
        probe: Box::new(Fake {
            alive: w.alive.clone(),
            lines: lines.into(),
        }),
        user_config: std::sync::OnceLock::new(),
    }
}

fn golden(name: &str) -> Value {
    serde_json::from_str(&fs::read_to_string(Path::new(FIX).join("golden").join(name)).unwrap())
        .unwrap()
}

fn view_word(v: View) -> &'static str {
    match v {
        View::Ask => "ask",
        View::Busy => "busy",
        View::Idle => "idle",
        View::Limit => "limit",
        View::Unknown => "unknown",
    }
}

/// `session-top --json` over the fixture: every live Claude Code session
/// with the same label (prompt-derived names as titles), state (busy / ask / idle / limit, "shell" not
/// working), named flag, last prompt and reply, activity times; dead pids
/// and the unparseable registry file left out. Codex appears too.
#[test]
fn top_lists_the_same_sessions_as_session_top_plus_codex() {
    let w = world();
    let rows = collect::snapshot(&ctx(&w, ""));
    let want = golden("top.json");
    let claude: BTreeMap<&str, _> = rows
        .iter()
        .filter(|r| r.harness == "claude-code")
        .map(|r| (r.session_id.as_str(), r))
        .collect();
    let want = want.as_array().unwrap();
    assert_eq!(
        claude.len(),
        want.len(),
        "same sessions: {:?}",
        claude.keys()
    );
    for g in want {
        let id = g["sessionId"].as_str().unwrap();
        let r = claude.get(id).unwrap_or_else(|| panic!("{id} missing"));
        // session-top named an unnamed session after its raw prompt; foremAIn
        // shows a title derived from it (design 27.3). Every other name is
        // the same.
        let want_label = g["session"].as_str().unwrap();
        let prompt = g["lastPrompt"].as_str().unwrap();
        let want_label = if want_label == prompt {
            foremain_core::session_view::title_from_prompt(prompt)
        } else {
            want_label.to_owned()
        };
        assert_eq!(r.label, want_label, "{id} label");
        assert_eq!(
            view_word(r.state),
            g["state"].as_str().unwrap(),
            "{id} state"
        );
        assert_eq!(r.named, g["named"].as_bool().unwrap(), "{id} named");
        assert_eq!(r.machine, g["machine"].as_str().unwrap());
        assert_eq!(r.cwd, g["cwd"].as_str().unwrap());
        assert_eq!(
            r.last_prompt,
            g["lastPrompt"].as_str().unwrap(),
            "{id} prompt"
        );
        assert_eq!(r.last_said, g["lastSaid"].as_str().unwrap(), "{id} reply");
        assert_eq!(r.active, g["active"].as_i64().unwrap(), "{id} active");
        assert_eq!(r.spoke, g["spoke"].as_i64().unwrap(), "{id} spoke");
    }
    let codex: Vec<_> = rows.iter().filter(|r| r.harness == "codex").collect();
    assert_eq!(codex.len(), 1, "the live Codex session from the registry");
    assert_eq!(codex[0].state, View::Busy);
    assert_eq!(codex[0].last_prompt, "add a test for the parser");
    assert_eq!(codex[0].last_said, "Added tests/parser.rs.");
}

/// `session-recover scan --json`: dead sessions active in the last 24 h,
/// with title, resume directory, prompt count, last prompt and reply,
/// recorded permission mode and the finished hint; live, old and tiny
/// transcripts skipped. Codex dead sessions appear too.
#[test]
fn scan_finds_the_same_dead_sessions_plus_codex() {
    let w = world();
    let (rows, _) = recover::scan(&ctx(&w, ""), 24.0);
    let want = golden("scan.json");
    let claude: Vec<_> = rows.iter().filter(|r| r.harness == "claude-code").collect();
    let want = want.as_array().unwrap();
    assert_eq!(
        claude.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
        want.iter()
            .map(|g| g["id"].as_str().unwrap())
            .collect::<Vec<_>>()
    );
    for (r, g) in claude.iter().zip(want) {
        assert_eq!(r.title.as_deref(), g["title"].as_str());
        assert_eq!(r.cwd, g["cwd"].as_str().unwrap());
        assert_eq!(r.prompts as u64, g["prompts"].as_u64().unwrap());
        assert_eq!(r.last_prompt, g["last_prompt"].as_str().unwrap());
        assert_eq!(r.last_said, g["last_said"].as_str().unwrap());
        assert_eq!(r.permission.mode.as_deref(), g["permission_mode"].as_str());
        assert_eq!(r.looks_finished, g["looks_finished"].as_bool().unwrap());
        assert_eq!(r.mtime, g["mtime"].as_i64().unwrap());
    }
    let codex: Vec<_> = rows.iter().filter(|r| r.harness == "codex").collect();
    assert_eq!(
        codex.len(),
        1,
        "the dead Codex session; the live one is skipped"
    );
    assert!(codex[0].id.contains("dead"));
    assert_eq!(codex[0].permission.approval.as_deref(), Some("on-request"));
    assert!(codex[0].looks_finished);
    // A session named on a running command line counts as live.
    let (rows, _) = recover::scan(
        &ctx(&w, "claude --resume aaaaaaaa-0000-4000-8000-000000000008\n"),
        24.0,
    );
    assert!(!rows.iter().any(|r| r.id.ends_with("000000000008")));
}

/// `session-recover open`: each reopened session resumes from the same
/// directory with the same command: its recorded permission mode (whatever
/// it was), no flag when none was recorded, the skip flag only when asked,
/// the restart prompt only when kicked. A running session is skipped. A
/// Codex session reopens in Codex with its approval and sandbox policy.
#[test]
fn open_keeps_harness_and_permission_mode() {
    let w = world();
    let c = ctx(&w, "");
    let want = golden("open.json");
    for skip in [false, true] {
        for kick in [false, true] {
            let text: String = [1, 8, 9, 11]
                .iter()
                .map(|n| {
                    format!(
                        "aaaaaaaa-0000-4000-8000-{n:012}|tab-{n}|{}\n",
                        if kick { "kick" } else { "-" }
                    )
                })
                .collect();
            let specs = parse_specs(&text).unwrap();
            let o = recover::OpenOpts {
                skip_permissions: skip,
                kick: true,
                prompt_file: Some("/fixture/kickoff.txt".into()),
            };
            let mut notes = Vec::new();
            let planned = recover::plan(&c, &specs, &o, &mut notes);
            assert!(
                notes
                    .iter()
                    .any(|n| n.contains("000000000001: already running")),
                "{notes:?}"
            );
            assert_eq!(planned.len(), 3);
            for p in &planned {
                let key = format!("{}|skip={skip}|kick={kick}", p.name);
                let g = &want[&key];
                assert!(g.is_object(), "no golden for {key}");
                let cmd = p.text.lines().find(|l| l.starts_with("claude ")).unwrap();
                let cd = p.text.lines().find(|l| l.starts_with("cd ")).unwrap();
                assert_eq!(cmd, g["cmd"].as_str().unwrap(), "{key}");
                assert_eq!(cd, g["cd"].as_str().unwrap(), "{key}");
                assert_eq!(p.harness, "claude-code");
            }
        }
    }
    // Codex: original harness and policy; skip only on request.
    let specs = parse_specs("0193a1b2-dead-7e8f-9a0b-1c2d3e4f5a6b|lockfile|-\n").unwrap();
    let mut notes = Vec::new();
    let p = recover::plan(&c, &specs, &recover::OpenOpts::default(), &mut notes);
    assert_eq!(p.len(), 1, "{notes:?}");
    assert_eq!(p[0].harness, "codex");
    assert_eq!(
        p[0].argv,
        [
            "codex",
            "resume",
            "0193a1b2-dead-7e8f-9a0b-1c2d3e4f5a6b",
            "--ask-for-approval",
            "on-request",
            "--sandbox",
            "workspace-write"
        ]
    );
    assert!(p[0].text.contains("cd /srv/src/example.com/acme/widgets"));
    // Unknown ids and unbuilt harnesses are skipped with a reason.
    let specs = parse_specs("nope-0000|x|-\npi:abc|y|-\n").unwrap();
    let mut notes = Vec::new();
    assert_eq!(
        recover::plan(&c, &specs, &recover::OpenOpts::default(), &mut notes),
        [] as [recover::Planned; 0]
    );
    assert!(
        notes[0].contains("no transcript found") && notes[1].contains("designed, not built"),
        "{notes:?}"
    );
}
