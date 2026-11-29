//! One bus event: the JSON object on one line of a namespace file.

use serde::{Deserialize, Deserializer};
use sha2::{Digest, Sha256};

use super::time::valid_rfc3339;
use super::ulid::valid_id;
use super::{
    FORMAT_VERSION, INTERNAL, LEVELS, MAX_MSG_BYTES, MAX_RECIPIENTS, valid_bus, valid_name,
    validate_ns, validate_recipient,
};

fn null_default<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

/// A bus event. Field order is the order fields are written; empty optional
/// fields are left out, as today's Go `abus` writes them. Version 1 lines (no
/// `v`, no `id`) parse with `v == 0`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, schemars::JsonSchema)]
#[serde(default)]
#[schemars(
    title = "bus-event.v2",
    description = "One agent bus event: one JSON object on one line of a namespace file. Version 1 lines have no v and no id."
)]
pub struct Event {
    /// Format version: 2, or 0 for a version 1 line.
    #[serde(deserialize_with = "null_default")]
    pub v: i64,
    /// ULID; empty on a version 1 line.
    #[serde(deserialize_with = "null_default")]
    pub id: String,
    /// RFC 3339, UTC, whole seconds.
    #[serde(deserialize_with = "null_default")]
    pub ts: String,
    /// `info`, `warn` or `urgent`.
    #[serde(deserialize_with = "null_default")]
    pub level: String,
    /// Topic; `update` when empty.
    #[serde(deserialize_with = "null_default")]
    pub topic: String,
    /// Message text, at most 2048 bytes.
    #[serde(deserialize_with = "null_default")]
    pub msg: String,
    /// Namespace; `internal` when empty.
    #[serde(deserialize_with = "null_default")]
    pub ns: String,
    /// Bus name.
    #[serde(deserialize_with = "null_default")]
    pub bus: String,
    /// Recipients, `<kind>:<value>`.
    #[serde(deserialize_with = "null_default")]
    pub to: Vec<String>,
    /// Who wrote it.
    #[serde(deserialize_with = "null_default")]
    pub owner: String,
    /// The writer's party; required outside `internal`.
    #[serde(deserialize_with = "null_default")]
    pub party: String,
    /// The harness that wrote it (`claude-code`, `codex`, `pi`, ...).
    #[serde(deserialize_with = "null_default")]
    pub provider: String,
    /// Agent name.
    #[serde(deserialize_with = "null_default")]
    pub agent: String,
    /// The writing session.
    #[serde(deserialize_with = "null_default")]
    pub session_id: String,
    /// The writer's track.
    #[serde(deserialize_with = "null_default")]
    pub track: String,
    /// The writer's computer; left out in shared namespaces.
    #[serde(deserialize_with = "null_default")]
    pub host: String,
    /// The writer's directory; left out in shared namespaces.
    #[serde(deserialize_with = "null_default")]
    pub cwd: String,
    /// The writer's branch.
    #[serde(deserialize_with = "null_default")]
    pub branch: String,
    /// `ts` of the event this one answers or acknowledges.
    #[serde(rename = "ref", deserialize_with = "null_default")]
    pub reference: String,
    /// ID of the event this one answers or acknowledges.
    #[serde(deserialize_with = "null_default")]
    pub ref_id: String,
}

/// Append `s` as a JSON string the way Go's `encoding/json` writes it: `<`,
/// `>` and `&` as `<`, `>`, `&`; U+2028 and U+2029 escaped;
/// `\b \f \n \r \t` short escapes; other control characters as `\u00XX`.
pub fn push_go_json_string(out: &mut String, s: &str) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '<' | '>' | '&' | '\u{0}'..='\u{1f}' => {
                let b = u32::from(c);
                out.push_str("\\u00");
                out.push(char::from(HEX[usize::try_from(b >> 4).unwrap_or(0)]));
                out.push(char::from(HEX[usize::try_from(b & 15).unwrap_or(0)]));
            }
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            c => out.push(c),
        }
    }
    out.push('"');
}

impl Event {
    /// Who the event is for (design 20.1): its `owner` and `party`, each
    /// absent when empty. Both fields are already on the wire; `party` is
    /// omitted when empty, so events stay readable by today's tools.
    pub fn attribution(&self) -> crate::team::Attribution {
        crate::team::Attribution::new(&self.owner, &self.party)
    }

    /// The stored line, without the trailing newline: byte-identical to
    /// today's Go `json.Marshal` of the same event.
    pub fn to_line(&self) -> String {
        let mut parts: Vec<String> = Vec::with_capacity(20);
        let field = |parts: &mut Vec<String>, k: &str, v: &str, omit: bool| {
            if omit && v.is_empty() {
                return;
            }
            let mut p = String::with_capacity(k.len() + v.len() + 6);
            p.push('"');
            p.push_str(k);
            p.push_str("\":");
            push_go_json_string(&mut p, v);
            parts.push(p);
        };
        if self.v != 0 {
            parts.push(format!("\"v\":{}", self.v));
        }
        field(&mut parts, "id", &self.id, true);
        field(&mut parts, "ts", &self.ts, false);
        field(&mut parts, "level", &self.level, false);
        field(&mut parts, "topic", &self.topic, true);
        field(&mut parts, "msg", &self.msg, false);
        field(&mut parts, "ns", &self.ns, true);
        field(&mut parts, "bus", &self.bus, true);
        if !self.to.is_empty() {
            let mut p = String::from("\"to\":[");
            for (i, t) in self.to.iter().enumerate() {
                if i > 0 {
                    p.push(',');
                }
                push_go_json_string(&mut p, t);
            }
            p.push(']');
            parts.push(p);
        }
        field(&mut parts, "owner", &self.owner, false);
        field(&mut parts, "party", &self.party, true);
        field(&mut parts, "provider", &self.provider, true);
        field(&mut parts, "agent", &self.agent, true);
        field(&mut parts, "session_id", &self.session_id, true);
        field(&mut parts, "track", &self.track, true);
        field(&mut parts, "host", &self.host, true);
        field(&mut parts, "cwd", &self.cwd, true);
        field(&mut parts, "branch", &self.branch, true);
        field(&mut parts, "ref", &self.reference, true);
        field(&mut parts, "ref_id", &self.ref_id, true);
        format!("{{{}}}", parts.join(","))
    }

    /// Parse one stored line. `None` for a line that is not a JSON object.
    pub fn from_line(line: &str) -> Option<Event> {
        let t = line.trim();
        if !t.starts_with('{') {
            return None;
        }
        serde_json::from_str(t).ok()
    }

    /// The namespace, `internal` when empty.
    pub fn effective_ns(&self) -> &str {
        if self.ns.is_empty() {
            INTERNAL
        } else {
            &self.ns
        }
    }

    /// The topic, `update` when empty.
    pub fn effective_topic(&self) -> &str {
        if self.topic.is_empty() {
            "update"
        } else {
            &self.topic
        }
    }

    /// Check a version 2 event before it is written. The error says what is
    /// wrong and, where there is one, how to fix it.
    pub fn validate(&self) -> Result<(), String> {
        if self.v != FORMAT_VERSION {
            return Err(format!("v must be {FORMAT_VERSION}"));
        }
        if !valid_id(&self.id) {
            return Err(format!("id {:?} is not a ULID", self.id));
        }
        if !valid_rfc3339(&self.ts) {
            return Err(format!("ts {:?} is not RFC 3339", self.ts));
        }
        if !LEVELS.contains(&self.level.as_str()) {
            return Err(format!(
                "level must be info, warn or urgent, got {:?}",
                self.level
            ));
        }
        if !valid_name(&self.topic) {
            return Err(format!(
                "topic {:?} must match ^[a-z0-9][a-z0-9._-]{{0,62}}$",
                self.topic
            ));
        }
        if self.msg.is_empty() {
            return Err("msg is empty".into());
        }
        if self.msg.len() > MAX_MSG_BYTES {
            return Err(format!(
                "msg is {} bytes; the limit is {MAX_MSG_BYTES}, split it into several events",
                self.msg.len()
            ));
        }
        validate_ns(&self.ns)?;
        if !valid_bus(&self.bus) {
            return Err(format!(
                "bus name {:?} must match ^[A-Za-z0-9._-]+$",
                self.bus
            ));
        }
        if self.owner.is_empty() {
            return Err("owner is empty".into());
        }
        if !self.party.is_empty() && !valid_name(&self.party) {
            return Err(format!(
                "party {:?} must match ^[a-z0-9][a-z0-9._-]{{0,62}}$",
                self.party
            ));
        }
        if self.ns != INTERNAL && self.party.is_empty() {
            return Err(format!(
                "an event in {} needs a party: set party: in the bus config.yaml or AGENT_BUS_PARTY",
                self.ns
            ));
        }
        if self.to.len() > MAX_RECIPIENTS {
            return Err(format!(
                "at most {MAX_RECIPIENTS} recipients, got {}",
                self.to.len()
            ));
        }
        self.to.iter().try_for_each(|t| validate_recipient(t))
    }

    /// Whether the event names the reader as a recipient: by `to` for a
    /// version 2 event, by its `TO <kind> <value>` text prefix otherwise.
    pub fn addressed_to(&self, me: &Me) -> bool {
        if !self.to.is_empty() {
            return self.to.iter().any(|t| {
                let (kind, val) = t.split_once(':').unwrap_or((t, ""));
                let mine = match kind {
                    "session" => &me.session_id,
                    "track" => &me.track,
                    "agent" => &me.agent,
                    "party" => &me.party,
                    _ => return false,
                };
                !mine.is_empty() && val == mine
            });
        }
        (!me.session_id.is_empty() && self.msg.contains(&format!("TO session {}", me.session_id)))
            || (!me.track.is_empty() && self.msg.contains(&format!("TO track {}", me.track)))
    }
}

/// A reader, for deciding whether an event is addressed to it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Me {
    /// The reading session.
    pub session_id: String,
    /// The reader's track.
    pub track: String,
    /// The reader's agent name.
    pub agent: String,
    /// The reader's party.
    pub party: String,
}

/// The version 1 text prefix for the session and track recipients in `to`,
/// in the order given: `TO session a1: TO track x: `. Version 1 readers find
/// their messages by it.
pub fn legacy_prefix(to: &[String]) -> String {
    let mut s = String::new();
    for t in to {
        if let Some((kind @ ("session" | "track"), val)) = t.split_once(':') {
            s.push_str(&format!("TO {kind} {val}: "));
        }
    }
    s
}

/// The ID of a version 1 line: `legacy-` and the first 32 hex characters of
/// the SHA-256 of the line without its trailing newline.
pub fn derived_id(line: &str) -> String {
    let line = line.trim_end_matches(['\r', '\n']);
    let mut hex = String::with_capacity(32);
    for b in &Sha256::digest(line.as_bytes())[..16] {
        hex.push_str(&format!("{b:02x}"));
    }
    format!("legacy-{hex}")
}

/// The fields of a line the daemon needs.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct LineView {
    /// Format version, absent on a version 1 line.
    #[serde(default)]
    pub v: Option<i64>,
    /// ULID.
    #[serde(default)]
    pub id: Option<String>,
    /// Timestamp.
    #[serde(default)]
    pub ts: String,
    /// Topic.
    #[serde(default)]
    pub topic: Option<String>,
    /// Namespace.
    #[serde(default)]
    pub ns: Option<String>,
    /// Bus.
    #[serde(default)]
    pub bus: Option<String>,
    /// Party.
    #[serde(default)]
    pub party: Option<String>,
}

/// Parse the daemon's view of a line; `None` when it is not a JSON object.
pub fn parse_line(line: &str) -> Option<LineView> {
    if !line.trim_start().starts_with('{') {
        return None;
    }
    serde_json::from_str(line).ok()
}

/// The ID a line is known by: its `id` when it has `v` and `id`, else its
/// derived ID.
pub fn line_id(line: &str, view: &LineView) -> String {
    match (&view.v, &view.id) {
        (Some(_), Some(id)) if !id.is_empty() => id.clone(),
        _ => derived_id(line),
    }
}

/// The topic of a line, `update` when absent or empty.
pub fn line_topic(view: &LineView) -> String {
    view.topic
        .clone()
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| "update".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid() -> Event {
        Event {
            v: 2,
            id: "01M75EMYRTZTENWFWG7WP1G8Q1".into(),
            ts: "2026-11-11T14:02:07Z".into(),
            level: "warn".into(),
            topic: "claim".into(),
            msg: "m".into(),
            ns: "internal".into(),
            bus: "b".into(),
            owner: "o".into(),
            ..Event::default()
        }
    }

    #[test]
    fn validate_cases() {
        type Mutation = (&'static str, fn(&mut Event));
        assert_eq!(valid().validate(), Ok(()));
        let cases: Vec<Mutation> = vec![
            ("level", |e| e.level = "debug".into()),
            ("topic slash", |e| e.topic = "a/b".into()),
            ("topic at", |e| e.topic = "@log".into()),
            ("empty msg", |e| e.msg = String::new()),
            ("long msg", |e| e.msg = "x".repeat(MAX_MSG_BYTES + 1)),
            ("ns", |e| e.ns = "public".into()),
            ("space", |e| e.ns = "shared/A*".into()),
            ("shared party", |e| e.ns = "shared/joint".into()),
            ("bus", |e| e.bus = "a/b".into()),
            ("recipient", |e| e.to = vec!["host:x".into()]),
            ("too many to", |e| e.to = vec!["track:a".into(); 9]),
            ("id", |e| e.id = "nope".into()),
            ("missing owner", |e| e.owner = String::new()),
            ("ts", |e| e.ts = "yesterday".into()),
        ];
        for (name, mutate) in cases {
            let mut e = valid();
            mutate(&mut e);
            assert!(e.validate().is_err(), "{name}: invalid event accepted");
        }
        let mut e = valid();
        e.ns = "shared/joint".into();
        e.party = "acme".into();
        assert_eq!(e.validate(), Ok(()));
    }

    #[test]
    fn addressing() {
        let to: Vec<String> = ["session:a1", "track:release", "agent:reviewer"]
            .map(String::from)
            .to_vec();
        assert_eq!(legacy_prefix(&to), "TO session a1: TO track release: ");
        let v2 = Event {
            msg: format!("{}x", legacy_prefix(&to)),
            to,
            ..Event::default()
        };
        let me = |s: &str, t: &str, a: &str| Me {
            session_id: s.into(),
            track: t.into(),
            agent: a.into(),
            party: String::new(),
        };
        assert!(v2.addressed_to(&me("", "", "reviewer")));
        assert!(v2.addressed_to(&me("", "release", "")));
        assert!(!v2.addressed_to(&me("zz", "", "")));
        let v1 = Event {
            msg: "TO session a1: hi".into(),
            ..Event::default()
        };
        assert!(v1.addressed_to(&me("a1", "", "")) && !v1.addressed_to(&me("b2", "", "")));
    }

    #[test]
    fn derived_id_rule() {
        let line = r#"{"ts":"2026-11-11T14:02:07Z","level":"info","msg":"x","owner":"o"}"#;
        assert_eq!(derived_id(line), "legacy-3a77d5fef157c72f53d128d92efb2207");
        assert_eq!(derived_id(&format!("{line}\n")), derived_id(line));
    }

    #[test]
    fn null_fields_read_as_empty() {
        let e = Event::from_line(r#"{"ts":"t","level":"info","msg":"m","owner":null,"to":null}"#)
            .unwrap();
        assert_eq!((e.owner.as_str(), e.to.len()), ("", 0));
        assert!(Event::from_line("not json").is_none());
    }
}
