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
const DECISION_WORDS: &[&str] = &[
    "DECISION", "DECIDED", "RULING", "APPROVED", "REJECTED", "VERDICT",
];
/// Words that ask, in capitals anywhere in the first sentences.
const ASK_WORDS: &[&str] = &["ASK", "REQUEST", "QUESTION"];
/// Phrases that ask someone to answer or decide, anywhere in the first
/// sentences. A report that a sha was pushed, a PR merged, or a line to
/// requeue is status: the reader acts on it without answering.
const REQUEST_PHRASES: &[&str] = &[
    "can you",
    "could you",
    "would you",
    "may i ",
    "shall i ",
    "should i ",
    "for the operator:",
    "for the operator's",
    "needs you",
    "need you to",
    "need your",
    "needs your",
    "waiting on your",
    "waiting for your",
    "your call",
    "your pick",
    "your go",
    "your decision",
    "decision needed",
    "decision for",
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

/// A question mark that ends a question: followed by a space, a closing
/// bracket or quote, or the end; not one inside a link.
fn asks_a_question(head: &str) -> bool {
    let b = head.as_bytes();
    b.iter().enumerate().any(|(i, c)| {
        *c == b'?'
            && b.get(i + 1)
                .is_none_or(|n| n.is_ascii_whitespace() || b")]}\"'".contains(n))
    })
}

/// The kind of one event. A topic of `request`, `decision`, `status` or
/// `ack` (or a close synonym) is taken as written. Otherwise: a leading
/// `ACK` is an acknowledgement; a leading `DECISION`, `RULING` or
/// `APPROVED` a decision unless it asks for one; a JSON payload is status.
/// A request asks for something: `ASK`, `REQUEST` or `QUESTION` in
/// capitals, a question, or a phrase that asks for an answer or a decision
/// (`may I`, `waiting on your GO`, `your call`, `for the operator`), in the
/// first 300 characters. Everything else, addressed or not, urgent or not,
/// is status.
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
    // A JSON payload is a program reporting state.
    if body.starts_with('{') || body.starts_with('[') {
        return Kind::Status;
    }
    let head: String = body.chars().take(300).collect();
    let lower = head.to_lowercase();
    let asks = asks_a_question(&head)
        || head
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|w| ASK_WORDS.contains(&w))
        || REQUEST_PHRASES.iter().any(|p| lower.contains(p));
    if DECISION_WORDS.contains(&word.as_str()) && !lower.contains("decision needed") {
        return Kind::Decision;
    }
    if asks { Kind::Request } else { Kind::Status }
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
    /// IDs of the acknowledgements and replies this one received, and of
    /// the recipient's later messages that name the same PR or sha.
    pub answered_by: Vec<String>,
    /// Recipients that replaced the original ones (`session:<first 8>`),
    /// when a successor was named on the bus and the original went quiet.
    pub moved_to: Vec<String>,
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
        if !self.moved_to.is_empty() {
            let was: Vec<String> = self
                .to
                .iter()
                .filter_map(|t| t.strip_prefix("session:"))
                .map(|id| crate::session_view::clip(id, 8).to_owned())
                .collect();
            let now: Vec<String> = self
                .moved_to
                .iter()
                .map(|t| t.strip_prefix("session:").unwrap_or(t).to_owned())
                .collect();
            return format!("session {} (moved from {})", now.join(", "), was.join(", "));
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
                moved_to: Vec::new(),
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
    follow_ups(&mut out);
    out
}

/// The first eight characters of a session id, lowercase: the part
/// people write.
fn short_id(s: &str) -> String {
    s.chars().take(8).collect::<String>().to_ascii_lowercase()
}

const UUID_TAIL: &str = r"(?:-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})?";

/// Handover lines: (time, old session, new session), first eight
/// characters each. Read from the phrasings leads and lanes use:
/// `<new> replaces <old>`, `[<new>] took over from <old>` (the sender is new
/// when no id comes first),
/// `new lead session <new> (was <old>)`, `lead is now session <new> ...
/// <old> retired`, and a resend to `<new>` that says `was to <old>` or
/// `first sent to <old>`. Only ids that are sessions on the bus count, so
/// a sha in the same words is not read as a session.
fn handovers(msgs: &[Msg], sessions: &BTreeSet<String>) -> Vec<(i64, String, String)> {
    use std::sync::LazyLock;
    static PATTERNS: LazyLock<Vec<regex::Regex>> = LazyLock::new(|| {
        let id = format!("([0-9a-f]{{8}}){UUID_TAIL}");
        [
            format!(r"(?:{id}\s+)?replaces\s+(?:session\s+)?{id}"),
            format!(r"(?:{id}[\s(]{{1,3}})?took over from\s+(?:session\s+)?{id}"),
            format!(r"new lead(?:\s+session)?\s+{id}[^()]{{0,60}}\(was\s+{id}\)"),
            format!(r"lead is now(?:\s+session)?\s+{id}[^.]{{0,80}}?\b{id}\s+retired"),
            format!(r"()(?:was to|first sent to)\s+(?:session\s+)?{id}"),
        ]
        .iter()
        .map(|p| regex::Regex::new(p).expect("handover pattern"))
        .collect()
    });
    let mut out = Vec::new();
    for m in msgs {
        let text = m.text.to_ascii_lowercase();
        for c in PATTERNS.iter().flat_map(|p| p.captures_iter(&text)) {
            let named = c
                .get(1)
                .map(|g| g.as_str().to_owned())
                .filter(|g| !g.is_empty());
            let old = c.get(2).map_or_else(String::new, |g| g.as_str().to_owned());
            // No new id in the words: the sender (it took over), or for a
            // resend, its recipients.
            let news: Vec<String> = match named {
                Some(n) => vec![n],
                None if text.contains("was to") || text.contains("first sent to") => {
                    m.to.iter()
                        .filter_map(|t| t.strip_prefix("session:"))
                        .map(short_id)
                        .collect()
                }
                None => vec![short_id(&m.session)],
            };
            for new in news {
                // A successor is a session id (8 hex characters), not a
                // relay's process-based sender id.
                let is_session = new.len() == 8 && new.bytes().all(|b| b.is_ascii_hexdigit());
                if new != old && sessions.contains(&old) && is_session {
                    out.push((m.at, old.clone(), new));
                }
            }
        }
    }
    out
}

/// The PR numbers (`#1719`) and shas (7 to 40 hex characters with a digit
/// and a letter) a text names, leaving out session ids.
fn refs_in(text: &str, sessions: &BTreeSet<String>) -> (BTreeSet<String>, BTreeSet<String>) {
    use std::sync::LazyLock;
    static UUID: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(&format!(
            "[0-9a-f]{{8}}{}",
            &UUID_TAIL[3..UUID_TAIL.len() - 2]
        ))
        .expect("uuid pattern")
    });
    static PR: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"#(\d{2,6})\b").expect("pr pattern"));
    static SHA: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"\b[0-9a-f]{7,40}\b").expect("sha pattern"));
    let lower = text.to_ascii_lowercase();
    let lower = UUID.replace_all(&lower, " ");
    let prs = PR.captures_iter(&lower).map(|c| c[1].to_owned()).collect();
    let shas = SHA
        .find_iter(&lower)
        .map(|m| m.as_str().to_owned())
        .filter(|t| {
            t.bytes().any(|b| b.is_ascii_digit()) && t.bytes().any(|b| b.is_ascii_alphabetic())
        })
        .filter(|t| !(t.len() == 8 && sessions.contains(t)))
        .collect();
    (prs, shas)
}

/// Close each unanswered request on its recipient's later word, and move it
/// to a named successor when its recipient was replaced (design 28.3).
///
/// A request to a session moves to that session's successor when a
/// handover line names one and the session writes nothing after it; the
/// move follows a chain of handovers. It closes when the recipient, or a
/// successor, later writes a message that names the request's id, one of
/// its PR numbers, or one of its shas (a short sha matches a long one).
fn follow_ups(out: &mut [Msg]) {
    let sessions: BTreeSet<String> = out
        .iter()
        .map(|m| short_id(&m.session))
        .chain(out.iter().flat_map(|m| {
            m.to.iter()
                .filter_map(|t| t.strip_prefix("session:"))
                .map(short_id)
                .collect::<Vec<_>>()
        }))
        .filter(|s| s.len() == 8)
        .collect();
    let last_word: BTreeMap<String, i64> = out.iter().fold(BTreeMap::new(), |mut acc, m| {
        let e = acc.entry(short_id(&m.session)).or_insert(m.at);
        *e = (*e).max(m.at);
        acc
    });
    let mut successor: BTreeMap<String, String> = BTreeMap::new();
    for (at, old, new) in handovers(out, &sessions) {
        // Gone: nothing from the old session after the handover line.
        if last_word.get(&old).is_none_or(|t| *t <= at) {
            successor.insert(old, new);
        }
    }
    let chain = |start: &str| -> Vec<String> {
        let mut v = vec![start.to_owned()];
        while let Some(n) = successor.get(v.last().map_or("", String::as_str)) {
            if v.contains(n) || v.len() > 16 {
                break;
            }
            v.push(n.clone());
        }
        v
    };
    let by_sender: BTreeMap<String, Vec<usize>> =
        out.iter()
            .enumerate()
            .fold(BTreeMap::new(), |mut acc, (i, m)| {
                acc.entry(short_id(&m.session)).or_default().push(i);
                acc
            });
    for i in 0..out.len() {
        if out[i].kind != Kind::Request || !out[i].answered_by.is_empty() {
            continue;
        }
        let recipients: Vec<String> = out[i]
            .to
            .iter()
            .filter_map(|t| t.strip_prefix("session:"))
            .map(short_id)
            .collect();
        if recipients.is_empty() {
            continue;
        }
        let chains: Vec<Vec<String>> = recipients.iter().map(|r| chain(r)).collect();
        let (prs, shas) = refs_in(&out[i].text, &sessions);
        let (at, id) = (out[i].at, out[i].id.clone());
        let closer = chains.iter().flatten().find_map(|who| {
            by_sender.get(who)?.iter().copied().find(|&j| {
                let m = &out[j];
                if m.at <= at || j == i {
                    return false;
                }
                if !id.is_empty() && m.text.contains(&id) {
                    return true;
                }
                let (p2, s2) = refs_in(&m.text, &sessions);
                prs.intersection(&p2).next().is_some()
                    || shas.iter().any(|a| {
                        s2.iter()
                            .any(|b| a.starts_with(b.as_str()) || b.starts_with(a.as_str()))
                    })
            })
        });
        if let Some(j) = closer {
            let cid = out[j].id.clone();
            out[i].answered_by.push(cid);
            continue;
        }
        if chains.iter().any(|c| c.len() > 1) {
            out[i].moved_to = chains
                .iter()
                .map(|c| format!("session:{}", c.last().map_or("", String::as_str)))
                .collect();
        }
    }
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
            Kind::Status,
            "a requeue line reports; the lead acts on it without answering"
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
            Kind::Status,
            "urgent is not asking"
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
                "goat".into(),
                "1".into(),
                ev(
                    r#"{"ts":"2026-12-02T10:00:00Z","topic":"request","msg":"TO session abc123: go","host":"laptop","provider":"claude-code","session_id":"zzz"}"#,
                ),
            ),
            (
                "goat".into(),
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
    #[test]
    fn a_request_asks_for_something() {
        let k = |m: &str| {
            kind_of(&ev(
                &serde_json::json!({"topic":"update","msg":m}).to_string()
            ))
        };
        for status in [
            "TO session 414ba341: gj-rows: J8 row PR #1770 (5a838940e617), please queue. Evidence: PASS",
            "TO session 082fc88d: gj-checks: #1855 MERGED 11:36Z as f5f6468a50243f80553d1c306435d1c5074be392",
            "TO session 414ba341: gj-j26b: PUSHED d6d15fc7 (GO 22:21Z) as #1785. Please start its driver.",
            "TO session 9c089c1c: gj-b10b: REQUEUE #1764 1adbbd23 (pushed 23:58Z, gated OPEN)",
            "TO session 414ba341: gj-i6: near the hand-off: NEXT STEPS rewritten at top of gj-i6.md",
        ] {
            assert_eq!(k(status), Kind::Status, "{status}");
        }
        for request in [
            "TO session 414ba341: gj-j26b: #1719 READY LOCALLY, waiting on your pick of (a)/(b)",
            "TO session 81addcca: gj-fallback: 12:50Z ASK: may I resubmit fb-b9-probe-3",
            "TO session bd3df2c3: gj-fed: OWNER READ REQUEST (B10 stack). Read before any push",
            "TO session 082fc88d: gj-j11 to lead: FILE? two loose ends from J11",
            "TO session 86d03a78: gj-rel010: pin sha 7eeb3c5b unchanged. Waiting on your GO",
            "TO session 414ba341: gj-j19: DECISION needed for J19 GB-430: options (i) or (ii)",
            "TO session c3740fc1: gj-fed: P3 re-check BLOCK, still need your call",
        ] {
            assert_eq!(k(request), Kind::Request, "{request}");
        }
        assert_eq!(
            k("see https://example.com/x?a=1 for the log"),
            Kind::Status,
            "a question mark inside a link is not a question"
        );
    }

    fn line(id: &str, ts: &str, session: &str, msg: &str) -> (String, String, Event) {
        (
            "goat".into(),
            id.into(),
            ev(&serde_json::json!({
                "ts": ts, "topic": "update", "msg": msg,
                "host": "workhorse", "session_id": session,
            })
            .to_string()),
        )
    }

    const LANE: &str = "6152d28e-0000-4000-8000-000000000001";
    const OLD: &str = "414ba341-14b8-4c2d-b148-45c119c02fdf";
    const NEW: &str = "9c089c1c-0000-4000-8000-000000000003";
    const OTHER: &str = "d3a3742f-0000-4000-8000-000000000004";

    #[test]
    fn a_request_closes_on_the_recipients_follow_up_or_moves_to_a_successor() {
        let msgs = build(vec![
            // Closed: the recipient later names the same PR.
            line(
                "R1",
                "2026-12-02T19:46:00Z",
                LANE,
                &format!(
                    "TO session {OLD}: gj-j26b: #1719 merge READY LOCALLY, waiting on your pick of (a)/(b)"
                ),
            ),
            line(
                "S1",
                "2026-12-02T19:50:00Z",
                OLD,
                "group-J lead: #1719 take (a); merged",
            ),
            // Closed: the recipient later names the same sha, shorter.
            line(
                "R2",
                "2026-12-02T19:47:00Z",
                LANE,
                &format!(
                    "TO session {OLD}: gj-x: may I push 1a108315a84bb4333e20e1471693ca64460aaaa?"
                ),
            ),
            line("S2", "2026-12-02T19:55:00Z", OLD, "GO 1a108315 (pushed)"),
            // Open: the recipient wrote, but about something else.
            line(
                "R3",
                "2026-12-02T20:00:00Z",
                LANE,
                &format!("TO session {OLD}: gj-y: may I take GB-477 for #1825?"),
            ),
            line(
                "S3",
                "2026-12-02T20:05:00Z",
                OLD,
                "#1777 held for the operator",
            ),
            // The lead is replaced; R3 moves to the new lead and stays open.
            line(
                "H1",
                "2026-12-02T21:00:00Z",
                NEW,
                &format!(
                    "TO session {OTHER}: group-J lead: session {NEW} replaces 414ba341 (context restart)"
                ),
            ),
            // A request to the old lead after the handover moves too, and the
            // new lead's later word on its PR closes it.
            line(
                "R4",
                "2026-12-02T21:10:00Z",
                LANE,
                &format!("TO session {OLD}: gj-z: #1785 green, waiting on your GO"),
            ),
            line("S4", "2026-12-02T21:20:00Z", NEW, "#1785 enqueued"),
            // Someone else naming the PR does not close it.
            line(
                "R5",
                "2026-12-02T21:30:00Z",
                LANE,
                &format!("TO session {NEW}: gj-w: #1790 green, can you queue it?"),
            ),
            line("S5", "2026-12-02T21:31:00Z", OTHER, "#1790 is mine too"),
        ]);
        let now = crate::time::parse_utc_seconds("2026-12-02T22:00:00Z").unwrap();
        let open: Vec<&str> = msgs
            .iter()
            .filter(|m| m.open_request(now))
            .map(|m| m.id.as_str())
            .collect();
        assert_eq!(open, ["R3", "R5"]);
        let r3 = msgs.iter().find(|m| m.id == "R3").unwrap();
        assert!(
            r3.to_text().starts_with("session 9c089c1c"),
            "{}",
            r3.to_text()
        );
        // A session that keeps writing after it is named as replaced is not gone.
        let msgs = build(vec![
            line(
                "R1",
                "2026-12-02T20:00:00Z",
                LANE,
                &format!("TO session {OLD}: gj-y: may I take GB-477 for #1825?"),
            ),
            line(
                "H1",
                "2026-12-02T21:00:00Z",
                NEW,
                &format!("group-J lead: session {NEW} replaces 414ba341"),
            ),
            line(
                "S1",
                "2026-12-02T21:05:00Z",
                OLD,
                "still here, finishing #1777",
            ),
        ]);
        let r1 = &msgs[0];
        assert!(
            r1.open_request(now) && r1.to_text() == "session 414ba341",
            "{}",
            r1.to_text()
        );
    }

    #[test]
    fn successors_are_read_from_the_handover_lines_on_the_bus() {
        let now = crate::time::parse_utc_seconds("2026-12-02T23:00:00Z").unwrap();
        for handover in [
            (
                NEW,
                format!(
                    "TO session {OTHER}: group-J lead 9c089c1c (took over from 414ba341 12:47Z): PR 10 needs your pass"
                ),
            ),
            (
                NEW,
                format!(
                    "TO session {OTHER}: group-j lead changed: new lead session {NEW} (was 414ba341). Keepalive continues"
                ),
            ),
            (
                OTHER,
                format!(
                    "TO session {NEW}: gj-rerun: lead is now session {NEW} (from 17:20Z); 414ba341 retired. Open: #1687"
                ),
            ),
            (
                OTHER,
                format!(
                    "TO session {NEW}: gj-fed: RE-SENT (was to 414ba341 at 15:24Z, still need your call): P3"
                ),
            ),
        ] {
            let msgs = build(vec![
                line(
                    "R1",
                    "2026-12-02T20:00:00Z",
                    LANE,
                    &format!("TO session {OLD}: gj-y: may I take GB-477 for #1825?"),
                ),
                line("S0", "2026-12-02T20:30:00Z", OLD, "lead 414ba341 on duty"),
                line("H1", "2026-12-02T21:00:00Z", handover.0, &handover.1),
            ]);
            assert_eq!(
                msgs[0].to_text(),
                "session 9c089c1c (moved from 414ba341)",
                "{}",
                handover.1
            );
            assert!(msgs[0].open_request(now));
        }
        // A relay with a process-based sender id is not a successor.
        let msgs = build(vec![
            line(
                "R1",
                "2026-12-02T20:00:00Z",
                LANE,
                &format!("TO session {OLD}: gj-y: may I take GB-477 for #1825?"),
            ),
            line(
                "H1",
                "2026-12-02T21:00:00Z",
                "p3277996",
                "relay: lead 9c089c1c took over from 414ba341",
            ),
        ]);
        assert_eq!(msgs[0].to_text(), "session 9c089c1c (moved from 414ba341)");
        let msgs = build(vec![
            line(
                "R1",
                "2026-12-02T20:00:00Z",
                LANE,
                &format!("TO session {OLD}: gj-y: may I take GB-477 for #1825?"),
            ),
            line(
                "H1",
                "2026-12-02T21:00:00Z",
                "p3277996",
                "relay: took over from 414ba341",
            ),
        ]);
        assert_eq!(msgs[0].to_text(), "session 414ba341");
    }
}
