//! The cards the phone page shows (design 11.2, 42.5), built here so the
//! page's JavaScript only places them: every word, route and request body
//! comes from this module, and the page draws each card the same way.
//!
//! A card is `{dom_id, session, title, meta, notes, options, field,
//! buttons}`. `options` are one-tap buttons; `buttons` sit beside the text
//! `field`, and one with `text: true` sends the typed text as `text`. Each
//! button posts its `body` to its `path`. A card without a field (a
//! session in the list) has no buttons.

use serde_json::{Value, json};

/// `{"asks": [...], "sessions": [...], "driven": [...]}` for the device
/// `device` at unix time `now`, from the backend's state: every open ask,
/// every session, and the running sessions this device started (never
/// another phone's).
#[must_use]
pub fn build(state: &Value, device: &str, now: i64) -> Value {
    let asks = list(&state["asks"]).iter().map(ask).collect::<Vec<_>>();
    let sessions = list(&state["sessions"])
        .iter()
        .map(|s| session(s, now))
        .collect::<Vec<_>>();
    let principal = format!("phone:{device}");
    let driven = list(&state["drive"]["sessions"])
        .iter()
        .filter(|s| s["principal"] == principal.as_str())
        .map(driven)
        .collect::<Vec<_>>();
    json!({ "asks": asks, "sessions": sessions, "driven": driven })
}

fn list(v: &Value) -> Vec<Value> {
    v.as_array().cloned().unwrap_or_default()
}

fn text(v: &Value) -> Option<String> {
    v.as_str().filter(|s| !s.is_empty()).map(str::to_owned)
}

fn meta(parts: &[Option<String>]) -> String {
    parts
        .iter()
        .flatten()
        .cloned()
        .collect::<Vec<_>>()
        .join(" · ")
}

fn ask(a: &Value) -> Value {
    let id = a["id"].as_str().unwrap_or_default();
    let path = format!("/api/asks/{}", encode(id));
    let mut notes = Vec::new();
    if let Some(why) = text(&a["why"]) {
        notes.push(json!({ "text": why, "cls": "why" }));
    }
    if let Some(s) = text(&a["if_silent"]) {
        notes.push(json!({ "text": format!("If silent: {s}"), "cls": "meta" }));
    }
    let options = list(&a["options"])
        .iter()
        .enumerate()
        .map(|(i, o)| {
            json!({
                "name": o["name"].as_str().unwrap_or_default(),
                "cls": if o["recommended"] == true { "rec" } else { "" },
                "title": o["consequence"].as_str().unwrap_or_default(),
                "path": format!("{path}/answer"),
                "body": { "text": (i + 1).to_string() },
            })
        })
        .collect::<Vec<_>>();
    json!({
        "dom_id": format!("ask-{id}"),
        "title": a["title"].as_str().unwrap_or_default(),
        "meta": meta(&[
            text(&a["session"]).or_else(|| text(&a["session_id"])),
            text(&a["harness"]),
            text(&a["machine"]),
            text(&a["remote"]["bus"]).map(|b| format!("via bus {b}")),
        ]),
        "notes": notes,
        "options": options,
        "field": { "placeholder": "typed answer", "label": "Typed answer" },
        "buttons": [
            { "name": "Answer", "path": format!("{path}/answer"), "body": {}, "text": true },
            { "name": "Dismiss", "path": format!("{path}/dismiss"), "body": { "reason": "dismissed from phone" } },
        ],
    })
}

fn session(s: &Value, now: i64) -> Value {
    let mut notes = Vec::new();
    if let Some(w) = text(&s["waiting_for"]) {
        notes.push(json!({ "text": format!("Waiting: {w}"), "cls": "warn" }));
    }
    if let Some(r) = text(&s["repo"]).or_else(|| text(&s["cwd"])) {
        notes.push(json!({ "text": r, "cls": "meta" }));
    }
    if let Some(l) = text(&s["last_said"]) {
        notes.push(json!({ "text": l, "cls": "why" }));
    }
    let active = s["active"].as_i64().filter(|a| *a != 0);
    json!({
        "title": text(&s["label"]).or_else(|| text(&s["session_id"])).unwrap_or_default(),
        "meta": meta(&[
            text(&s["state"]),
            text(&s["harness"]),
            text(&s["machine"]),
            active.map(|a| ago(now - a)),
        ]),
        "notes": notes,
        "options": [],
    })
}

/// How long ago, as the page words it: seconds under 90, minutes under 90,
/// hours under 36, then days, each rounded.
fn ago(secs: i64) -> String {
    let secs = secs.max(0);
    let round = |unit: i64| (secs + unit / 2) / unit;
    if secs < 90 {
        format!("{secs}s ago")
    } else if secs < 5400 {
        format!("{}m ago", round(60))
    } else if secs < 129_600 {
        format!("{}h ago", round(3600))
    } else {
        format!("{}d ago", round(86400))
    }
}

fn driven(s: &Value) -> Value {
    let session = s["session"].as_str().unwrap_or_default();
    let queued = s["queued"].as_u64().unwrap_or(0);
    json!({
        "session": session,
        "title": session,
        "meta": meta(&[
            text(&s["repo"]),
            text(&s["harness"]),
            (queued > 0).then(|| format!("{queued} queued")),
        ]),
        "notes": [],
        "options": [],
        "field": { "placeholder": "message", "label": "Message to the session" },
        "buttons": [
            { "name": "Send", "path": "/api/drive/send", "body": { "session": session }, "text": true },
            { "name": "Stop", "path": "/api/drive/stop", "body": { "session": session } },
        ],
    })
}

/// `encodeURIComponent`: every byte but `A-Z a-z 0-9 - _ . ! ~ * ' ( )`
/// as `%XX`.
fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
                char::from(b).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_ask_card_carries_its_words_routes_and_bodies() {
        let s = json!({"asks": [{
            "id": "a 1", "title": "Ship it?", "session": "s1", "harness": "claude-code",
            "machine": "m", "remote": {"bus": "team"}, "why": "tests pass", "if_silent": "waits",
            "options": [{"name": "yes", "recommended": true, "consequence": "merges"}, {"name": "no"}],
        }]});
        let c = &build(&s, "p1", 0)["asks"][0];
        assert_eq!(c["dom_id"], "ask-a 1");
        assert_eq!(c["meta"], "s1 · claude-code · m · via bus team");
        assert_eq!(c["notes"][1]["text"], "If silent: waits");
        assert_eq!(c["options"][0]["cls"], "rec");
        assert_eq!(c["options"][1]["path"], "/api/asks/a%201/answer");
        assert_eq!(c["options"][1]["body"], json!({"text": "2"}));
        assert_eq!(
            c["buttons"][1]["body"],
            json!({"reason": "dismissed from phone"})
        );
    }

    #[test]
    fn a_phone_gets_cards_for_its_own_driven_sessions_only() {
        let s = json!({"drive": {"sessions": [
            {"session": "d-1", "principal": "phone:p1", "repo": "widgets", "harness": "claude-code", "queued": 2},
            {"session": "d-2", "principal": "phone:p2", "repo": "widgets", "harness": "codex", "queued": 0},
        ]}});
        let d = build(&s, "p1", 0)["driven"].clone();
        assert_eq!(d.as_array().unwrap().len(), 1, "{d}");
        assert_eq!(d[0]["meta"], "widgets · claude-code · 2 queued");
        assert_eq!(d[0]["field"]["label"], "Message to the session");
        assert_eq!(
            d[0]["buttons"][0],
            json!({"name": "Send", "path": "/api/drive/send", "body": {"session": "d-1"}, "text": true})
        );
        assert_eq!(d[0]["buttons"][1]["body"], json!({"session": "d-1"}));
    }

    #[test]
    fn a_session_card_has_its_age_and_notes_and_no_field() {
        let s = json!({"sessions": [{
            "session_id": "s1", "state": "waiting", "harness": "codex", "machine": "m",
            "active": 1000, "waiting_for": "you", "cwd": "/w", "last_said": "done",
        }]});
        let c = &build(&s, "p1", 1000 + 600)["sessions"][0];
        assert_eq!(c["title"], "s1");
        assert_eq!(c["meta"], "waiting · codex · m · 10m ago");
        assert_eq!(c["notes"][0]["text"], "Waiting: you");
        assert!(c.get("field").is_none(), "{c}");
        assert_eq!(
            [0, 89, 90, 5399, 5400, 129_599, 129_600].map(ago),
            [
                "0s ago", "89s ago", "2m ago", "90m ago", "2h ago", "36h ago", "2d ago"
            ]
            .map(String::from)
        );
    }
}
