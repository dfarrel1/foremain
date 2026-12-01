//! OpenTelemetry export (design 26): the encoded span shape is pinned by a
//! golden file, and no text a person or a model wrote leaves (26.2).

use foremain::otel::{self, Inputs, sources, span};
use foremain::usage::{Meta, claude_calls};

const FIX: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/otel");

/// A day that holds every fixture record.
const SINCE: i64 = 1_796_000_000 - (1_796_000_000 % 86_400);
const NOW: i64 = SINCE + 86_400;

fn exported() -> serde_json::Value {
    let text = std::fs::read_to_string(format!("{FIX}/transcript.jsonl")).unwrap();
    let meta = Meta {
        machine: "host-a".into(),
        party: "party-a".into(),
        subagent: None,
    };
    let calls = claude_calls(&text, &meta);
    let t = otel::read_transcript(
        std::path::Path::new(&format!("{FIX}/transcript.jsonl")),
        "host-a",
        None,
    );
    let events = std::fs::read_to_string(format!("{FIX}/events.jsonl")).unwrap();
    let health: serde_json::Value =
        serde_json::from_slice(&std::fs::read(format!("{FIX}/health.json")).unwrap()).unwrap();
    let inp = Inputs {
        calls,
        registry: Vec::new(),
        tools: t.tools,
        notices: t
            .notices
            .into_iter()
            .map(|n| ("host-a".to_owned(), n))
            .collect(),
        hooks: sources::lens_spans(&events, "host-a", span::ns(SINCE)),
        gauges: sources::bus_gauges(&health, "host-a", 1_796_040_060),
    };
    let c = otel::assemble(inp, "host-a", span::ns(SINCE), span::ns(NOW));
    let reqs: Vec<serde_json::Value> = otel::requests(&c, "party-a")
        .into_iter()
        .map(|(path, body)| serde_json::json!({"path": path, "body": body}))
        .collect();
    // The version changes with every release; the shape does not.
    let s = serde_json::Value::Array(reqs)
        .to_string()
        .replace(foremain_core::VERSION, "VERSION");
    serde_json::from_str(&s).unwrap()
}

#[test]
fn span_shape_matches_the_golden_file() {
    let got = serde_json::to_string_pretty(&exported()).unwrap() + "\n";
    let path = format!("{FIX}/golden.json");
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        std::fs::write(&path, &got).unwrap();
    }
    let want = std::fs::read_to_string(&path).unwrap();
    assert_eq!(
        got, want,
        "run with UPDATE_GOLDEN=1 to accept a deliberate change"
    );
}

#[test]
fn no_text_content_leaves() {
    let out = exported().to_string();
    for marker in [
        "MARKER_HOME",
        "MARKER_PROMPT",
        "MARKER_THINKING",
        "MARKER_COMMAND",
        "MARKER_TOOL_OUTPUT",
        "MARKER_PATH",
        "MARKER_FILE_CONTENT",
        "MARKER_CI",
        "MARKER_TZ",
        "MARKER_REPLY",
        "MARKER_LENS_COMMAND",
        "MARKER_LENS_GIT",
        "MARKER_REFUSAL_TEXT",
        "MARKER_NOTICE",
        "MARKER",
    ] {
        assert!(!out.contains(marker), "{marker} left in the export");
    }
}

#[test]
fn the_export_carries_every_level() {
    let out = exported().to_string();
    for name in [
        "\"session\"",
        "chat claude-opus-5-5",
        "execute_tool Bash",
        "hook tool.before",
        "usage_limit.wait",
        "foremain.bus.peer.age",
        "gen_ai.usage.cache_read.input_tokens",
    ] {
        assert!(out.contains(name), "{name} missing");
    }
}
