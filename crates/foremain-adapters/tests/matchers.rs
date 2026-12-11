//! Matcher coverage: for every harness, the pre-tool matcher written in the
//! shipped wiring file is compiled the way the harness compiles it (a
//! regular expression) and run against that harness's tool names: the names
//! the adapter turns into a shell command or a file write, and the names in
//! payloads recorded from the real harness (`tests/fixtures/<harness>/<version>/`).
//!
//! The guard corpus (`crates/foremain/tests/parity_guards.rs`) feeds each
//! adapter its own tool names and calls `foremain hook` directly, so it never
//! runs the harness's matcher. These tests close that gap: a tool the
//! harness really reports, which the adapter would guard, must reach the
//! hook; and every name the adapter parses must be one the matcher passes.

use std::path::{Path, PathBuf};

use foremain_adapters::{
    Harness, HarnessExt as _, antigravity, claude_code, codex, gemini, hermes, pi,
};
use foremain_core::event::{EventKind, Tool};
use regex::Regex;
use serde_json::Value;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn json(rel: &str) -> Value {
    let p = root().join(rel);
    serde_json::from_str(&std::fs::read_to_string(&p).unwrap())
        .unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

/// What a harness's pre-tool matcher is checked against.
struct Matcher {
    /// The matcher in the shipped wiring file, read from the file.
    shipped: String,
    /// The adapter's matcher.
    adapter: &'static str,
    /// Tools of the harness that only read, which the matcher must not pass.
    read_only: &'static [&'static str],
}

/// The pre-tool matcher of `h`; `None` for pi, which has none: its extension
/// (`adapters/pi/foremain.ts`) sends every `tool_call` to the hook. `None`
/// for the test-only testbed too: it ships no wiring file under `adapters/`,
/// and the hooks file `adapter install testbed` writes has no matcher.
fn matcher(h: Harness) -> Option<Matcher> {
    let (shipped, adapter, read_only): (Value, &'static str, &'static [&'static str]) =
        match h {
            Harness::ClaudeCode => {
                (
                    json("adapters/claude-code/plugin/hooks/hooks.json")["hooks"]["PreToolUse"][0]
                        ["matcher"]
                        .clone(),
                    claude_code::PRE_TOOL_MATCHER,
                    &["Read", "Grep", "Glob", "WebFetch", "Task"],
                )
            }
            Harness::Codex => (
                json("adapters/codex/hooks.json")["hooks"]["PreToolUse"][0]["matcher"].clone(),
                codex::PRE_TOOL_MATCHER,
                &["read_file", "view_image", "update_plan"],
            ),
            Harness::Gemini => (
                json("adapters/gemini/settings.json")["hooks"]["BeforeTool"][0]["matcher"].clone(),
                gemini::PRE_TOOL_MATCHER,
                &["read_file", "glob", "search_file_content", "web_fetch"],
            ),
            Harness::Antigravity => (
                json("adapters/antigravity/hooks.json")["foremain"]["PreToolUse"][0]["matcher"]
                    .clone(),
                antigravity::PRE_TOOL_MATCHER,
                &["read_file", "view_file", "list_dir", "grep_search"],
            ),
            Harness::Hermes => {
                let text =
                    std::fs::read_to_string(root().join("adapters/hermes/config.example.yaml"))
                        .unwrap();
                let y: Value = serde_norway::from_str(&text).unwrap();
                (
                    y["hooks"]["pre_tool_call"][0]["matcher"].clone(),
                    hermes::TOOL_MATCHER,
                    &["read_file", "search_files", "web_search"],
                )
            }
            Harness::Pi => return None,
            #[cfg(feature = "test-harness")]
            Harness::Testbed => return None,
        };
    let shipped = shipped
        .as_str()
        .unwrap_or_else(|| panic!("{h}: shipped matcher missing"))
        .to_owned();
    Some(Matcher {
        shipped,
        adapter,
        read_only,
    })
}

fn guarded(t: Option<&Tool>) -> bool {
    matches!(
        t,
        Some(Tool::Shell { .. } | Tool::Write { .. } | Tool::Writes { .. })
    )
}

/// Every harness with a matcher: the shipped file's matcher equals the
/// adapter's, passes every name the adapter parses, and refuses the
/// harness's read-only tools. A harness has a matcher exactly when its spec
/// names one.
#[test]
fn shipped_matchers_pass_every_parsed_tool() {
    for h in Harness::ALL {
        let m = matcher(h);
        assert_eq!(
            h.pre_tool_matcher(),
            m.as_ref().map(|m| m.adapter),
            "{h}: the spec and the adapter disagree on the matcher"
        );
        let Some(Matcher {
            shipped,
            adapter,
            read_only,
        }) = m
        else {
            continue;
        };
        assert_eq!(
            shipped, adapter,
            "{h}: the shipped wiring file and the adapter disagree on the matcher"
        );
        let re = Regex::new(&shipped).unwrap();
        for t in h.parsed_tools() {
            assert!(
                re.is_match(t),
                "{h}: the adapter guards `{t}` but the matcher `{shipped}` never sends it to the hook"
            );
        }
        for t in read_only {
            assert!(
                !re.is_match(t),
                "{h}: the matcher `{shipped}` sends read-only `{t}` to the hook"
            );
        }
    }
}

/// pi has no matcher (the extension forwards every `tool_call`); its parsed
/// names are pi's own tools.
#[test]
fn pi_parses_its_own_tool_names() {
    assert_eq!(pi::parsed_tools(), vec!["bash", "write", "edit"]);
}

/// The shipped pi extension's `tool_call` handler calls the hook before
/// anything else, so no tool name is filtered out on the way.
#[test]
fn pi_sends_every_tool_call_to_the_hook() {
    let ts = std::fs::read_to_string(root().join("adapters/pi/foremain.ts")).unwrap();
    let handler = ts
        .split(r#"pi.on("tool_call", async (event, ctx) => {"#)
        .nth(1)
        .expect("adapters/pi/foremain.ts: no tool_call handler");
    assert_eq!(
        handler.trim_start().lines().next(),
        Some(r#"const out = call("tool.before", ctx, {"#)
    );
}

/// The tool name in a recorded payload.
fn tool_name(h: Harness, v: &Value) -> Option<String> {
    let n = match h {
        Harness::Antigravity => &v["toolCall"]["name"],
        _ => &v["tool_name"],
    };
    n.as_str().map(str::to_owned)
}

/// Recorded payloads from the real harnesses: a tool the adapter guards
/// reaches the hook through the shipped matcher, and a tool the matcher
/// passes is one the adapter guards (no dead matcher entry, no unguarded
/// write).
#[test]
fn recorded_payloads_agree_with_matcher_and_adapter() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let mut seen = 0;
    for h in std::fs::read_dir(&dir).unwrap() {
        let h = h.unwrap().path();
        let dir_name = h.file_name().unwrap().to_string_lossy().into_owned();
        let harness =
            Harness::parse(&dir_name).unwrap_or_else(|| panic!("{}: not a harness", h.display()));
        let m = matcher(harness)
            .unwrap_or_else(|| panic!("{harness}: recorded tool calls but no shipped matcher"));
        let re = Regex::new(&m.shipped).unwrap();
        for version in std::fs::read_dir(&h).unwrap() {
            for f in std::fs::read_dir(version.unwrap().path()).unwrap() {
                let f = f.unwrap().path();
                let name = f.file_name().unwrap().to_string_lossy().into_owned();
                if !name.starts_with("pre_tool_use_") {
                    continue;
                }
                let text = std::fs::read_to_string(&f).unwrap();
                let v: Value = serde_json::from_str(&text).unwrap();
                let tool = tool_name(harness, &v).unwrap();
                let parsed = harness
                    .parse_input(EventKind::ToolBefore, &text)
                    .unwrap()
                    .tool;
                assert_eq!(
                    re.is_match(&tool),
                    guarded(parsed.as_ref()),
                    "{}: tool `{tool}` matcher={} adapter={parsed:?}",
                    f.display(),
                    re.is_match(&tool)
                );
                if let Some(Tool::Write { path, .. }) = &parsed {
                    assert!(path.starts_with('/'), "{}: {path}", f.display());
                }
                seen += 1;
            }
        }
    }
    assert!(seen >= 8, "only {seen} recorded payloads found");
}

/// Recorded non-tool events parse, and their session and directory come
/// through.
#[test]
fn recorded_antigravity_events_parse() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/antigravity/1.5.21");
    for (file, kind) in [
        ("session_start.json", EventKind::SessionStart),
        ("pre_invocation.json", EventKind::PromptSubmit),
        ("stop.json", EventKind::TurnEnd),
    ] {
        let text = std::fs::read_to_string(dir.join(file)).unwrap();
        let e = antigravity::parse_input(kind, &text).unwrap();
        assert!(e.session_id.is_some(), "{file}");
        assert_eq!(
            e.cwd.as_deref(),
            Some("/srv/src/example.com/acme/widgets"),
            "{file}"
        );
        assert!(e.transcript.is_some(), "{file}");
    }
}

/// Recorded Codex 0.172 events parse with their session, directory and
/// transcript.
#[test]
fn recorded_codex_events_parse() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/codex/0.172.0");
    for (file, kind) in [
        ("session_start.json", EventKind::SessionStart),
        ("user_prompt_submit.json", EventKind::PromptSubmit),
        ("pre_tool_use_bash.json", EventKind::ToolBefore),
        ("stop.json", EventKind::TurnEnd),
        ("stop_continuing.json", EventKind::TurnEnd),
        ("session_end.json", EventKind::SessionEnd),
    ] {
        let text = std::fs::read_to_string(dir.join(file)).unwrap();
        let e = codex::parse_input(kind, &text).unwrap();
        assert!(e.session_id.is_some(), "{file}");
        assert_eq!(
            e.cwd.as_deref(),
            Some("/srv/src/example.com/acme/widgets"),
            "{file}"
        );
        assert!(e.transcript.is_some(), "{file}: transcript_path");
    }
}

/// Recorded `Stop` inputs: the first stop of a turn, and the stop after a
/// hook sent the agent back, which `verify.check` counts as one turn chain.
#[test]
fn recorded_stop_inputs_carry_the_turn_chain() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    for (file, continuing) in [("stop.json", false), ("stop_continuing.json", true)] {
        let text = std::fs::read_to_string(base.join("claude-code/2.1.336").join(file)).unwrap();
        let e = claude_code::parse_input(EventKind::TurnEnd, &text).unwrap();
        assert_eq!(e.continuing, continuing, "claude-code {file}");
        assert!(
            e.session_id.is_some() && e.transcript.is_some(),
            "claude-code {file}"
        );
        let text = std::fs::read_to_string(base.join("codex/0.172.0").join(file)).unwrap();
        let e = codex::parse_input(EventKind::TurnEnd, &text).unwrap();
        assert_eq!(e.continuing, continuing, "codex {file}");
    }
}

/// Payloads T3 Code's threads sent the hooks (T3 Code 0.1.14 driving Claude
/// Code 2.1.337 through the Claude Agent SDK and Codex 0.172.0 through its
/// app-server) parse with their session, directory and transcript.
#[test]
fn recorded_t3_code_events_parse() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let files = [
        ("session_start.json", EventKind::SessionStart),
        ("user_prompt_submit.json", EventKind::PromptSubmit),
        ("pre_tool_use_bash.json", EventKind::ToolBefore),
        ("stop.json", EventKind::TurnEnd),
    ];
    for (harness, version) in [
        ("claude-code", "2.1.337-t3code-0.1.14"),
        ("codex", "0.172.0-t3code-0.1.14"),
    ] {
        for (file, kind) in files {
            let text =
                std::fs::read_to_string(base.join(harness).join(version).join(file)).unwrap();
            let e = match harness {
                "claude-code" => claude_code::parse_input(kind, &text),
                _ => codex::parse_input(kind, &text),
            }
            .unwrap();
            assert!(e.session_id.is_some(), "{harness} {file}");
            assert_eq!(
                e.cwd.as_deref(),
                Some("/srv/src/example.com/acme/widgets"),
                "{harness} {file}"
            );
            assert!(e.transcript.is_some(), "{harness} {file}: transcript_path");
        }
    }
}
