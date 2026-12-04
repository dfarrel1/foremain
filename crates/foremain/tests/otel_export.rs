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

/// The marker test extended to bus hops (26.2): an event with a marker in
/// every text field, through every hop, leaves no marker in the spool lines
/// or the encoded export.
#[test]
fn no_text_content_leaves_the_bus_hops() {
    use foremain_bus::hops::{self, Hop};
    let ev = foremain_core::bus::Event {
        v: 2,
        id: "01JCD4ZQ8N3W5X7Y9A2B4C6D80".into(),
        ts: "2026-12-04T10:00:00Z".into(),
        level: "info".into(),
        topic: "update".into(),
        msg: "MARKER_MESSAGE".into(),
        ns: "shared/team-acme".into(),
        bus: "b".into(),
        to: vec!["track:MARKER_TRACK_TO".into()],
        owner: "admin-a".into(),
        party: "party-a".into(),
        provider: "codex".into(),
        session_id: "sa".into(),
        track: "MARKER_TRACK".into(),
        host: "MARKER_HOST".into(),
        cwd: "/home/MARKER_PATH".into(),
        branch: "MARKER_BRANCH".into(),
        ..foremain_core::bus::Event::default()
    };
    let mut lines = vec![];
    for hop in [Hop::Post, Hop::Relay, Hop::Deliver, Hop::Ack] {
        let mut l = hops::of_event(&ev, hop, "host-a");
        if hop == Hop::Relay {
            l.outcome = "refused".into();
            l.reason = hops::reason_class("unknown signer k_MARKER_KEY").into();
        }
        lines.push(l);
    }
    let spool: String = lines
        .iter()
        .map(|l| serde_json::to_string(l).unwrap())
        .collect();
    let spans: Vec<span::Span> = lines.iter().filter_map(sources::hop_span).collect();
    assert_eq!(spans.len(), 4);
    let c = otel::Collected {
        spans,
        gauges: vec![],
    };
    let out = serde_json::to_string(&otel::requests(&c, "party-a")).unwrap();
    for text in [&spool, &out] {
        assert!(!text.contains("MARKER"), "a marker left: {text}");
    }
    assert!(out.contains("foremain.party") && out.contains("foremain.owner"));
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
