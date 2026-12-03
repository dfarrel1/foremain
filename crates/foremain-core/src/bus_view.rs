//! What `foremain bus watch` shows (design 28): every message on the
//! buses, as who sent what to whom, sorted into requests, decisions, status
//! and acknowledgements, with each request's acknowledgements linked to it.
//!
//! Kinds are read from what is already on the wire (a bus line has no kind
//! field): the topic, the recipients, the level, and a leading word of the
//! message. No I/O: the CLI reads the bus files and renders these.

use std::collections::{BTreeMap, BTreeSet};

use crate::bus::Event;

/// What a message is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    /// Asks someone to act or answer; expects an acknowledgement.
    Request,
    /// Records a decision or ruling.
    Decision,
    /// Reports state; nobody needs to act.
    Status,
    /// Acknowledges another message.
    Ack,
}

impl Kind {
    /// Every kind, in filter order.
    pub const ALL: [Kind; 4] = [Kind::Request, Kind::Decision, Kind::Status, Kind::Ack];

    /// The word shown in the kind column and the filter.
    pub fn word(self) -> &'static str {
        match self {
            Kind::Request => "request",
            Kind::Decision => "decision",
            Kind::Status => "status",
            Kind::Ack => "ack",
        }
    }

    /// The plural, for counts.
    pub fn plural(self) -> &'static str {
        match self {
            Kind::Request => "requests",
            Kind::Decision => "decisions",
            Kind::Status => "status",
            Kind::Ack => "acks",
        }
    }

    /// The mark before a message.
    pub fn mark(self) -> &'static str {
        match self {
            Kind::Request => "▶",
            Kind::Decision => "◆",
            Kind::Status => "·",
            Kind::Ack => "✓",
        }
    }
}

const REQUEST_TOPICS: &[&str] = &[
    "request",
    "question",
    "ask",
    "help",
    "review",
    "approve",
    "approval-request",
];
const DECISION_TOPICS: &[&str] = &[
    "decision",
    "ruling",
    "owner-ruling",
    "approved",
    "approval",
    "verdict",
];
const STATUS_TOPICS: &[&str] = &[
    "status",
    "lens-session",
    "heartbeat",
    "bus-check",
    "canary",
    "health",
    "progress",
];
const REQUEST_WORDS: &[&str] = &[
    "REQUEST", "QUESTION", "ASK", "PLEASE", "NEED", "REQUEUE", "ACTION", "TODO", "BLOCKED",
];
const DECISION_WORDS: &[&str] = &[
    "DECISION", "DECIDED", "RULING", "APPROVED", "REJECTED", "VERDICT",
];
/// Phrases that ask someone to act, anywhere in the first sentences.
const REQUEST_PHRASES: &[&str] = &[
    "can you",
    "could you",
    "would you",
    "please ",
    "for the operator",
    "needs you",
    "need you to",
    "waiting on you",
    "your call",
    "approve ",
    "decide ",
];

/// Open requests older than this are counted, not pinned (seconds).
pub const OPEN_WINDOW_SECS: i64 = 24 * 3600;

/// The message text after a `TO session <id>:` (or `TO track <name>:`)
/// prefix, and the recipient the prefix names.
pub fn addressed(msg: &str) -> (Option<String>, &str) {
    let t = msg.trim_start();
    for (prefix, kind) in [
        ("TO session ", "session"),
        ("TO track ", "track"),
        ("TO ", "agent"),
    ] {
        if let Some(rest) = t.strip_prefix(prefix)
            && let Some((who, body)) = rest.split_once(':')
            && !who.trim().is_empty()
            && who.split_whitespace().count() == 1
        {
            return (Some(format!("{kind}:{}", who.trim())), body.trim_start());
        }
    }
    (None, t)
}

fn first_word(s: &str) -> String {
    s.trim_start()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .next()
        .unwrap_or("")
        .to_owned()
}

/// The kind of one event. A topic of `request`, `decision`, `status` or
/// `ack` (or a close synonym) is taken as written. Otherwise: a reference
/// with a leading `ACK` is an acknowledgement; a leading `DECISION`,
/// `RULING` or `APPROVED` a decision; a question mark in the first 300
/// characters, a leading request word (`REQUEST`, `REQUEUE`, `PLEASE`), a
/// request phrase (`can you`, `for the operator`) or an `urgent` level a
/// request; a JSON payload, and everything else, addressed or not, status.
pub fn kind_of(ev: &Event) -> Kind {
    let topic = ev.topic.to_ascii_lowercase();
    let (_, body) = addressed(&ev.msg);
    let word = first_word(body).to_ascii_uppercase();
    if topic == "ack" || word == "ACK" {
        return Kind::Ack;
    }
    if DECISION_TOPICS.contains(&topic.as_str()) {
        return Kind::Decision;
    }
    if REQUEST_TOPICS.contains(&topic.as_str()) {
        return Kind::Request;
    }
    if STATUS_TOPICS.contains(&topic.as_str()) {
        return Kind::Status;
    }
    if DECISION_WORDS.contains(&word.as_str()) {
        return Kind::Decision;
    }
    // A JSON payload is a program reporting state.
    if body.starts_with('{') || body.starts_with('[') {
        return Kind::Status;
    }
    let head: String = body.chars().take(300).collect::<String>().to_lowercase();
    if ev.level == "urgent"
        || REQUEST_WORDS.contains(&word.as_str())
        || head.contains('?')
        || REQUEST_PHRASES.iter().any(|p| head.contains(p))
    {
        return Kind::Request;
    }
    Kind::Status
}

/// One message as the watch shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Msg {
    /// The bus it was read from.
    pub bus: String,
    /// Its namespace.
    pub ns: String,
    /// Its ID (the derived ID of a version 1 line).
    pub id: String,
    /// Its time, as written (`2026-12-02T12:34:55Z`).
    pub ts: String,
    /// Its time, Unix seconds.
    pub at: i64,
    /// What it is for.
    pub kind: Kind,
    /// `info`, `warn` or `urgent`.
    pub level: String,
    /// Its topic.
    pub topic: String,
    /// The sender's computer.
    pub machine: String,
    /// The sender's program (`claude-code`, `codex`, ...).
    pub program: String,
    /// The sender's session.
    pub session: String,
    /// The sender's track.
    pub track: String,
    /// Recipients, `<kind>:<value>`: the `to` field, else a `TO ...:` prefix.
    pub to: Vec<String>,
    /// The text without its `TO ...:` prefix.
    pub text: String,
    /// The message this one answers or acknowledges.
    pub ref_id: String,
    /// IDs of the acknowledgements and replies this one received.
    pub answered_by: Vec<String>,
}

impl Msg {
    /// A request nobody has acknowledged or answered.
    pub fn unanswered(&self) -> bool {
        self.kind == Kind::Request && self.answered_by.is_empty()
    }

    /// An unanswered request from the last [`OPEN_WINDOW_SECS`] addressed to
    /// someone: a recipient, or the operator by name in the text. A request
    /// to everyone (a merge queue's requeue line) is answered by what
    /// happens next, not by an acknowledgement.
    pub fn open_request(&self, now: i64) -> bool {
        self.unanswered()
            && now - self.at < OPEN_WINDOW_SECS
            && (!self.to.is_empty() || self.text.to_lowercase().contains("for the operator"))
    }

    /// Who sent it, short: `laptop · fix-login` (track), else the first eight
    /// characters of the session, else the program.
    pub fn from(&self) -> String {
        let who = if !self.track.is_empty() {
            self.track.clone()
        } else if !self.session.is_empty() {
            crate::session_view::clip(&self.session, 8).to_owned()
        } else {
            self.program.clone()
        };
        if self.machine.is_empty() {
            who
        } else {
            format!("{} · {who}", self.machine)
        }
    }

    /// Who it is for, short: `session 9d2b377b`, `track x`, or `everyone`.
    pub fn to_text(&self) -> String {
        if self.to.is_empty() {
            return "everyone".into();
        }
        self.to
            .iter()
            .map(|t| match t.split_once(':') {
                Some(("session", id)) => format!("session {}", crate::session_view::clip(id, 8)),
                Some((k, v)) => format!("{k} {v}"),
                None => t.clone(),
            })
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// Build the messages from (bus, effective id, event), oldest first, and link
/// each acknowledgement or reply to the message it names (`ref_id`, else
/// `ref` = that message's time).
pub fn build(events: Vec<(String, String, Event)>) -> Vec<Msg> {
    let mut out: Vec<Msg> = events
        .into_iter()
        .map(|(bus, id, ev)| {
            let kind = kind_of(&ev);
            let (prefix_to, body) = addressed(&ev.msg);
            let to = if ev.to.is_empty() {
                prefix_to.into_iter().collect()
            } else {
                ev.to.clone()
            };
            Msg {
                bus,
                ns: if ev.ns.is_empty() {
                    "internal".into()
                } else {
                    ev.ns.clone()
                },
                id,
                at: crate::time::parse_utc_seconds(&ev.ts).unwrap_or(0),
                ts: ev.ts.clone(),
                kind,
                level: ev.level.clone(),
                topic: ev.topic.clone(),
                machine: ev.host.clone(),
                program: ev.provider.clone(),
                session: ev.session_id.clone(),
                track: ev.track.clone(),
                to,
                text: body.to_owned(),
                ref_id: if ev.ref_id.is_empty() {
                    ev.reference.clone()
                } else {
                    ev.ref_id.clone()
                },
                answered_by: Vec::new(),
            }
        })
        .collect();
    out.sort_by(|a, b| a.at.cmp(&b.at).then_with(|| a.id.cmp(&b.id)));
    let mut by_id: BTreeMap<(String, String), usize> = BTreeMap::new();
    let mut by_ts: BTreeMap<(String, String), usize> = BTreeMap::new();
    for (i, m) in out.iter().enumerate() {
        by_id.insert((m.bus.clone(), m.id.clone()), i);
        by_ts.entry((m.bus.clone(), m.ts.clone())).or_insert(i);
    }
    let links: Vec<(usize, String)> = out
        .iter()
        .filter(|m| !m.ref_id.is_empty())
        .filter_map(|m| {
            let k = (m.bus.clone(), m.ref_id.clone());
            by_id
                .get(&k)
                .or_else(|| by_ts.get(&k))
                .map(|i| (*i, m.id.clone()))
        })
        .collect();
    for (i, id) in links {
        out[i].answered_by.push(id);
    }
    out
}

/// What the person filtered on; `None` is everything.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Filter {
    /// One bus.
    pub bus: Option<String>,
    /// One sending computer.
    pub machine: Option<String>,
    /// One sending program.
    pub program: Option<String>,
    /// One session, as sender or recipient.
    pub session: Option<String>,
    /// One kind.
    pub kind: Option<Kind>,
    /// Hide status messages (they are most of the traffic).
    pub hide_status: bool,
}

impl Filter {
    /// `m` passes every set filter.
    pub fn passes(&self, m: &Msg) -> bool {
        self.bus.as_ref().is_none_or(|b| &m.bus == b)
            && self.machine.as_ref().is_none_or(|x| &m.machine == x)
            && self.program.as_ref().is_none_or(|x| &m.program == x)
            && self.session.as_ref().is_none_or(|s| {
                m.session.starts_with(s.as_str())
                    || m.to.iter().any(|t| {
                        t.strip_prefix("session:")
                            .is_some_and(|v| v.starts_with(s.as_str()))
                    })
            })
            && self.kind.is_none_or(|k| m.kind == k)
            && !(self.hide_status && m.kind == Kind::Status && self.kind != Some(Kind::Status))
    }

    /// The filters that are set, as words for the screen.
    pub fn describe(&self) -> String {
        let mut v = Vec::new();
        if let Some(b) = &self.bus {
            v.push(format!("bus {b}"));
        }
        if let Some(m) = &self.machine {
            v.push(format!("from {m}"));
        }
        if let Some(p) = &self.program {
            v.push(format!("program {p}"));
        }
        if let Some(s) = &self.session {
            v.push(format!("session {}", crate::session_view::clip(s, 8)));
        }
        if let Some(k) = self.kind {
            v.push(k.plural().to_owned());
        }
        if self.hide_status && self.kind.is_none() {
            v.push("status hidden".into());
        }
        if v.is_empty() {
            "everything".into()
        } else {
            v.join(" · ")
        }
    }
}

/// The distinct values of one field, sorted, for cycling a filter.
pub fn values(msgs: &[Msg], f: impl Fn(&Msg) -> &str) -> Vec<String> {
    msgs.iter()
        .map(|m| f(m).to_owned())
        .filter(|v| !v.is_empty())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// The next value of a cycled filter: none, then each value, then none.
pub fn cycle(cur: Option<&String>, all: &[String]) -> Option<String> {
    match cur.and_then(|c| all.iter().position(|v| v == c)) {
        None => all.first().cloned(),
        Some(i) => all.get(i + 1).cloned(),
    }
}

/// Counts per kind, and open requests, over `msgs`.
pub fn tally(msgs: &[&Msg], now: i64) -> (BTreeMap<Kind, usize>, usize) {
    let mut by: BTreeMap<Kind, usize> = BTreeMap::new();
    for m in msgs {
        *by.entry(m.kind).or_default() += 1;
    }
    (by, msgs.iter().filter(|m| m.open_request(now)).count())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(json: &str) -> Event {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn kinds_from_what_is_on_the_wire() {
        let k = |j: &str| kind_of(&ev(j));
        assert_eq!(
            k(r#"{"topic":"ack","msg":"TO session a: ACK 2026-01-01T00:00:00Z","ref_id":"X"}"#),
            Kind::Ack
        );
        assert_eq!(
            k(r#"{"topic":"update","msg":"TO session 9d2b: REQUEUE #1659 abc"}"#),
            Kind::Request
        );
        assert_eq!(
            k(r#"{"topic":"update","msg":"build green","to":["session:abc"]}"#),
            Kind::Status,
            "a report sent to someone is still status"
        );
        assert_eq!(
            k(r#"{"topic":"update","msg":"TO session a: #12 merged, can you rebase #13?"}"#),
            Kind::Request
        );
        assert_eq!(
            k(r#"{"topic":"update","msg":"group J, for the operator: pick a window"}"#),
            Kind::Request
        );
        assert_eq!(
            k(r#"{"topic":"request","msg":"run the suite"}"#),
            Kind::Request
        );
        assert_eq!(
            k(r#"{"topic":"status","msg":"can you see this? only a status"}"#),
            Kind::Status
        );
        assert_eq!(
            k(r#"{"topic":"lens-map","msg":"{\"name\":\"Approve the prompt?\"}"}"#),
            Kind::Status
        );
        assert_eq!(
            k(r#"{"topic":"owner-ruling","msg":"keep the old schema"}"#),
            Kind::Decision
        );
        assert_eq!(
            k(r#"{"topic":"update","msg":"DECISION: ship 1.4 on Friday"}"#),
            Kind::Decision
        );
        assert_eq!(
            k(r#"{"topic":"lens-session","msg":"{}","to":["session:x"]}"#),
            Kind::Status
        );
        assert_eq!(
            k(r#"{"topic":"update","msg":"starting the parser rewrite"}"#),
            Kind::Status
        );
        assert_eq!(
            k(r#"{"topic":"update","level":"urgent","msg":"main is red"}"#),
            Kind::Request
        );
        assert_eq!(
            k(r#"{"topic":"question","msg":"which port?"}"#),
            Kind::Request
        );
    }

    #[test]
    fn addressing_prefix_is_read_and_removed() {
        assert_eq!(
            addressed("TO session 9d2b377b: REQUEUE #1"),
            (Some("session:9d2b377b".into()), "REQUEUE #1")
        );
        assert_eq!(
            addressed("TO track parser: done"),
            (Some("track:parser".into()), "done")
        );
        assert_eq!(addressed("To the lead: hi"), (None, "To the lead: hi"));
        assert_eq!(addressed("plain text"), (None, "plain text"));
    }

    #[test]
    fn acks_link_to_their_request_by_id_or_time() {
        let msgs = build(vec![
            (
                "b".into(),
                "R1".into(),
                ev(
                    r#"{"ts":"2026-12-02T10:00:00Z","topic":"request","msg":"TO session s2: run the suite","host":"laptop","session_id":"s1aaaaaaaaaa"}"#,
                ),
            ),
            (
                "b".into(),
                "R2".into(),
                ev(
                    r#"{"ts":"2026-12-02T10:01:00Z","topic":"request","msg":"TO session s2: and the docs","host":"laptop","session_id":"s1aaaaaaaaaa"}"#,
                ),
            ),
            (
                "b".into(),
                "A1".into(),
                ev(
                    r#"{"ts":"2026-12-02T10:02:00Z","topic":"ack","msg":"TO session s1: ACK","ref_id":"R1","host":"buildbox","session_id":"s2"}"#,
                ),
            ),
            (
                "b".into(),
                "A2".into(),
                ev(
                    r#"{"ts":"2026-12-02T10:03:00Z","topic":"ack","msg":"ACK","ref":"2026-12-02T10:01:00Z","host":"buildbox"}"#,
                ),
            ),
            (
                "b".into(),
                "R3".into(),
                ev(
                    r#"{"ts":"2026-12-02T10:04:00Z","topic":"question","msg":"which port?","host":"buildbox","track":"net"}"#,
                ),
            ),
            (
                "b".into(),
                "R0".into(),
                ev(
                    r#"{"ts":"2026-11-28T10:00:00Z","topic":"question","msg":"old?","host":"buildbox"}"#,
                ),
            ),
        ]);
        let now = crate::time::parse_utc_seconds("2026-12-02T11:00:00Z").unwrap();
        let open: Vec<&str> = msgs
            .iter()
            .filter(|m| m.open_request(now))
            .map(|m| m.id.as_str())
            .collect();
        assert_eq!(open, Vec::<&str>::new(), "R3 asks everyone: not pinned");
        assert!(msgs.iter().any(|m| m.id == "R3" && m.unanswered()));
        assert!(msgs.iter().any(|m| m.id == "R0" && m.unanswered()));
        let msgs: Vec<Msg> = msgs.into_iter().filter(|m| m.id != "R0").collect();
        assert_eq!(msgs[0].answered_by, ["A1"]);
        assert_eq!(msgs[1].answered_by, ["A2"], "by the time it names");
        assert_eq!(msgs[0].from(), "laptop · s1aaaaaa");
        assert_eq!(msgs[0].to_text(), "session s2");
        assert_eq!(msgs[0].text, "run the suite");
        assert_eq!(msgs[4].from(), "buildbox · net");
        assert_eq!(msgs[4].to_text(), "everyone");
    }

    #[test]
    fn filters_combine() {
        let msgs = build(vec![
            (
                "team".into(),
                "1".into(),
                ev(
                    r#"{"ts":"2026-12-02T10:00:00Z","topic":"request","msg":"TO session abc123: go","host":"laptop","provider":"claude-code","session_id":"zzz"}"#,
                ),
            ),
            (
                "team".into(),
                "2".into(),
                ev(
                    r#"{"ts":"2026-12-02T10:01:00Z","topic":"lens-session","msg":"{}","host":"buildbox","provider":"codex"}"#,
                ),
            ),
            (
                "lens".into(),
                "3".into(),
                ev(
                    r#"{"ts":"2026-12-02T10:02:00Z","topic":"decision","msg":"ship","host":"buildbox","provider":"claude-code"}"#,
                ),
            ),
        ]);
        let n = |f: &Filter| msgs.iter().filter(|m| f.passes(m)).count();
        assert_eq!(n(&Filter::default()), 3);
        assert_eq!(
            n(&Filter {
                hide_status: true,
                ..Filter::default()
            }),
            2
        );
        assert_eq!(
            n(&Filter {
                machine: Some("buildbox".into()),
                ..Filter::default()
            }),
            2
        );
        assert_eq!(
            n(&Filter {
                program: Some("codex".into()),
                ..Filter::default()
            }),
            1
        );
        assert_eq!(
            n(&Filter {
                session: Some("abc".into()),
                ..Filter::default()
            }),
            1,
            "a recipient counts"
        );
        assert_eq!(
            n(&Filter {
                kind: Some(Kind::Decision),
                ..Filter::default()
            }),
            1
        );
        assert_eq!(
            n(&Filter {
                bus: Some("lens".into()),
                ..Filter::default()
            }),
            1
        );
        let progs = values(&msgs, |m| &m.program);
        assert_eq!(progs, ["claude-code", "codex"]);
        assert_eq!(cycle(None, &progs).as_deref(), Some("claude-code"));
        assert_eq!(cycle(Some(&"codex".into()), &progs), None);
        assert_eq!(
            Filter {
                machine: Some("x".into()),
                kind: Some(Kind::Request),
                ..Filter::default()
            }
            .describe(),
            "from x · requests"
        );
    }
}
