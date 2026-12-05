//! The needs-you queue (`ask.v1`, design 10, 12 and 20.2): any session of
//! any harness raises an ask from its shell; a person answers it in a
//! terminal, in lens or on the phone; the answer is delivered into the asking
//! session's next turn by its `prompt.submit` hook, exactly once.
//!
//! One ask is one file, parsed on its own, so one bad file never hides the
//! others (review finding L1). This module decides; the CLI reads and writes
//! the files.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::session::rfc3339;
use crate::team::{Attribution, Route};
use crate::time::Timestamp;

/// The ask file format version.
pub const SCHEMA_VERSION: u32 = 1;

/// Answered-and-delivered and dismissed asks are pruned after this long
/// (design 12).
pub const RESOLVED_RETENTION_SECS: i64 = 24 * 3600;

/// An answer the asking session never collected (its session ended) is kept
/// this long before it is pruned, so a reopened session still receives it.
pub const UNDELIVERED_RETENTION_SECS: i64 = 7 * 24 * 3600;

/// Longest question, reason or answer accepted, in characters.
pub const MAX_TEXT: usize = 2000;

/// Most offered answers on one ask.
pub const MAX_OPTIONS: usize = 8;

/// The framing line put before answers delivered into a session (design 9).
pub const ANSWER_FRAME: &str = "The following answers an ask this session raised in the needs-you queue (`foremain asks`). It was recorded by a person through foremAIn; check it still fits the current state before acting on it.";

/// Where an ask is in its life.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum AskStatus {
    /// Waiting for a person.
    Open,
    /// A person answered it.
    Answered,
    /// A person dismissed it, or a newer ask from the same session replaced
    /// it.
    Dismissed,
}

impl AskStatus {
    /// The word printed for this status.
    pub fn word(self) -> &'static str {
        match self {
            AskStatus::Open => "open",
            AskStatus::Answered => "answered",
            AskStatus::Dismissed => "dismissed",
        }
    }
}

/// One offered answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AskOption {
    /// The answer text, as it is delivered when chosen.
    pub name: String,
    /// What happens if this answer is chosen.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub consequence: String,
    /// The asking session recommends it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub recommended: bool,
}

/// One ask, `${XDG_STATE_HOME}/foremain/asks/<id>.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Ask {
    /// Always 1.
    pub schema_version: u32,
    /// `<base-36 milliseconds>-<first 8 characters of the session id>`.
    pub id: String,
    /// The asking session's harness.
    #[serde(default)]
    pub harness: String,
    /// The asking session's id.
    pub session_id: String,
    /// The asking session's display name.
    #[serde(default)]
    pub session: String,
    /// The computer the session runs on.
    #[serde(default)]
    pub machine: String,
    /// The repository the session works in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    /// When it was raised (RFC 3339, UTC).
    pub raised_at: String,
    /// Where it is in its life.
    pub status: AskStatus,
    /// The question.
    pub title: String,
    /// Why it needs a person.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub why: String,
    /// Offered answers; a typed answer is always accepted too.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<AskOption>,
    /// What the session does if nobody answers.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub if_silent: String,
    /// The answer, once answered (or the reason, once dismissed).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
    /// When it was answered or dismissed (RFC 3339, UTC).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered_at: Option<String>,
    /// Where the answer came from: `terminal`, `phone:<device>`, `lens`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered_by: Option<String>,
    /// The answer reached the asking session.
    #[serde(default)]
    pub delivered: bool,
    /// When it was delivered (RFC 3339, UTC).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivered_at: Option<String>,
    /// The asking person: `owner` and `party` (design 20.1).
    #[serde(flatten)]
    pub attribution: Attribution,
    /// Who the ask is for: `self`, `person:<handle>`, `role:<name>`, `team`
    /// (design 20.2). Phase 6 delivers `self` asks; the others are recorded
    /// so team mode is not a format change.
    #[serde(default)]
    pub route: Route,
}

/// An ask as lens writes it today (`~/.claude/lens/asks/<id>.json`).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LensAsk {
    id: String,
    #[serde(default)]
    session_id: String,
    #[serde(default)]
    session: String,
    #[serde(default)]
    machine: String,
    #[serde(default)]
    at: i64,
    #[serde(default)]
    status: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    why: String,
    #[serde(default)]
    options: Vec<LensOption>,
    #[serde(default)]
    if_silent: String,
    #[serde(default)]
    answer: Option<String>,
    #[serde(default)]
    answered_at: Option<i64>,
    #[serde(default)]
    delivered: bool,
}

#[derive(Debug, Clone, Deserialize)]
struct LensOption {
    #[serde(default)]
    name: String,
    #[serde(default)]
    consequence: String,
    #[serde(default)]
    recommended: bool,
}

/// Which format an ask file was read from; an answer is written back in the
/// same format, so lens keeps delivering the asks it raised.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// `ask.v1`.
    V1,
    /// lens's own format.
    Lens,
}

/// Parse one ask file. `Err` says why it was skipped.
pub fn parse(text: &str) -> Result<(Ask, Format), String> {
    let v: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    if v.get("schema_version").is_some() {
        let a: Ask = serde_json::from_value(v).map_err(|e| e.to_string())?;
        if a.schema_version != SCHEMA_VERSION {
            return Err(format!(
                "schema_version {} is not {SCHEMA_VERSION}",
                a.schema_version
            ));
        }
        return Ok((a, Format::V1));
    }
    let l: LensAsk = serde_json::from_value(v).map_err(|e| e.to_string())?;
    let status = match l.status.as_str() {
        "open" => AskStatus::Open,
        "answered" => AskStatus::Answered,
        "dismissed" => AskStatus::Dismissed,
        other => {
            return Err(format!(
                "status '{other}' is not open, answered or dismissed"
            ));
        }
    };
    Ok((
        Ask {
            schema_version: SCHEMA_VERSION,
            id: l.id,
            harness: "claude-code".into(),
            session_id: l.session_id,
            session: l.session,
            machine: l.machine,
            repo: None,
            raised_at: rfc3339(l.at.div_euclid(1000)),
            status,
            title: l.title,
            why: l.why,
            options: l
                .options
                .into_iter()
                .map(|o| AskOption {
                    name: o.name,
                    consequence: o.consequence,
                    recommended: o.recommended,
                })
                .collect(),
            if_silent: l.if_silent,
            answer: l.answer,
            answered_at: l.answered_at.map(|t| rfc3339(t.div_euclid(1000))),
            answered_by: None,
            delivered: l.delivered,
            delivered_at: None,
            attribution: Attribution::default(),
            route: Route::Own,
        },
        Format::Lens,
    ))
}

/// Merge an answer into the original lens JSON, keeping every field lens
/// wrote (so lens delivers it as it always has).
pub fn write_back_lens(original: &str, ask: &Ask, now_ms: i64) -> Result<String, String> {
    let mut v: serde_json::Value = serde_json::from_str(original).map_err(|e| e.to_string())?;
    let o = v.as_object_mut().ok_or("not a JSON object")?;
    o.insert("status".into(), ask.status.word().into());
    if let Some(a) = &ask.answer {
        o.insert("answer".into(), a.clone().into());
    }
    o.insert("answeredAt".into(), now_ms.into());
    serde_json::to_string_pretty(&v).map_err(|e| e.to_string())
}

/// The id for an ask raised at `now_ms` by `session_id`.
pub fn new_id(now_ms: i64, session_id: &str) -> String {
    let mut n = u64::try_from(now_ms).unwrap_or(0);
    let mut digits = Vec::new();
    loop {
        let d = u8::try_from(n % 36).unwrap_or(0);
        digits.push(if d < 10 { b'0' + d } else { b'a' + d - 10 });
        n /= 36;
        if n == 0 {
            break;
        }
    }
    digits.reverse();
    let prefix: String = session_id
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(8)
        .collect();
    format!(
        "{}-{}",
        String::from_utf8_lossy(&digits),
        if prefix.is_empty() { "anon" } else { &prefix }
    )
}

/// True when `id` is safe as a file stem: `A-Z a-z 0-9 . _ -`, at most 128
/// characters, no leading dot.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && !id.starts_with('.')
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// Everything a new ask needs.
#[derive(Debug, Clone, Default)]
pub struct Raise {
    /// Harness of the asking session.
    pub harness: String,
    /// The asking session.
    pub session_id: String,
    /// Display name.
    pub session: String,
    /// Computer.
    pub machine: String,
    /// Repository.
    pub repo: Option<String>,
    /// The question.
    pub title: String,
    /// Why it needs a person.
    pub why: String,
    /// Offered answers; a leading `*` marks the recommended one.
    pub options: Vec<String>,
    /// What happens if nobody answers.
    pub if_silent: String,
    /// Owner and party.
    pub attribution: Attribution,
    /// Route: `self`, `person:<handle>`, `role:<name>` or `team`.
    pub route: String,
}

fn check_text(what: &str, s: &str) -> Result<(), String> {
    if s.chars().count() > MAX_TEXT {
        return Err(format!("the {what} is longer than {MAX_TEXT} characters"));
    }
    Ok(())
}

/// Build a new open ask, or say why it cannot be raised.
pub fn raise(r: &Raise, now_ms: i64) -> Result<Ask, String> {
    let title = r.title.trim();
    if title.is_empty() {
        return Err("the question is empty".into());
    }
    if r.session_id.trim().is_empty() {
        return Err("no session id: set FOREMAIN_SESSION_ID (or run from a harness that sets its session id)".into());
    }
    check_text("question", title)?;
    check_text("reason", &r.why)?;
    check_text("if-silent text", &r.if_silent)?;
    if r.options.len() > MAX_OPTIONS {
        return Err(format!("more than {MAX_OPTIONS} offered answers"));
    }
    let route = Route::parse(&r.route)?;
    if let Some(p) = r.attribution.problem() {
        return Err(p);
    }
    let mut options = Vec::new();
    for o in &r.options {
        let (recommended, name) = match o.strip_prefix('*') {
            Some(rest) => (true, rest.trim()),
            None => (false, o.trim()),
        };
        if name.is_empty() {
            return Err("an offered answer is empty".into());
        }
        check_text("offered answer", name)?;
        options.push(AskOption {
            name: name.to_owned(),
            consequence: String::new(),
            recommended,
        });
    }
    Ok(Ask {
        schema_version: SCHEMA_VERSION,
        id: new_id(now_ms, &r.session_id),
        harness: r.harness.clone(),
        session_id: r.session_id.clone(),
        session: r.session.clone(),
        machine: r.machine.clone(),
        repo: r.repo.clone(),
        raised_at: rfc3339(now_ms.div_euclid(1000)),
        status: AskStatus::Open,
        title: title.to_owned(),
        why: r.why.trim().to_owned(),
        options,
        if_silent: r.if_silent.trim().to_owned(),
        answer: None,
        answered_at: None,
        answered_by: None,
        delivered: false,
        delivered_at: None,
        attribution: r.attribution.clone(),
        route,
    })
}

/// Open asks of the same session that a new ask replaces: one open ask per
/// session, as lens does today. The caller marks them dismissed with
/// [`supersede`] instead of deleting them.
pub fn superseded<'a>(asks: &'a [Ask], new: &Ask) -> Vec<&'a Ask> {
    asks.iter()
        .filter(|a| {
            a.id != new.id
                && a.status == AskStatus::Open
                && a.session_id == new.session_id
                && a.harness == new.harness
        })
        .collect()
}

/// Mark `old` dismissed because `new_id` replaced it.
pub fn supersede(old: &mut Ask, new_id: &str, now: i64) {
    old.status = AskStatus::Dismissed;
    old.answer = Some(format!(
        "replaced by a newer ask from the same session ({new_id})"
    ));
    old.answered_at = Some(rfc3339(now));
    old.answered_by = Some("foremain".into());
}

/// Resolve the answer text: a number picks an offered answer (1-based),
/// any other text is the answer itself.
pub fn resolve_answer(ask: &Ask, text: &str) -> Result<String, String> {
    let t = text.trim();
    if t.is_empty() {
        return Err("the answer is empty".into());
    }
    check_text("answer", t)?;
    if let Ok(n) = t.parse::<usize>()
        && !ask.options.is_empty()
    {
        return ask
            .options
            .get(n.wrapping_sub(1))
            .map(|o| o.name.clone())
            .ok_or_else(|| {
                format!(
                    "ask {} offers answers 1 to {}; {n} is not one of them",
                    ask.id,
                    ask.options.len()
                )
            });
    }
    Ok(t.to_owned())
}

/// Answer an open ask.
pub fn answer(ask: &mut Ask, text: &str, by: &str, now: i64) -> Result<(), String> {
    if ask.status != AskStatus::Open {
        return Err(format!(
            "ask {} is already {}{}",
            ask.id,
            ask.status.word(),
            ask.answer
                .as_deref()
                .map_or_else(String::new, |a| format!(" ({a})"))
        ));
    }
    let a = resolve_answer(ask, text)?;
    ask.status = AskStatus::Answered;
    ask.answer = Some(a);
    ask.answered_at = Some(rfc3339(now));
    ask.answered_by = Some(by.to_owned());
    Ok(())
}

/// Dismiss an open ask.
pub fn dismiss(ask: &mut Ask, reason: &str, by: &str, now: i64) -> Result<(), String> {
    if ask.status != AskStatus::Open {
        return Err(format!("ask {} is already {}", ask.id, ask.status.word()));
    }
    check_text("reason", reason)?;
    ask.status = AskStatus::Dismissed;
    let r = reason.trim();
    ask.answer = Some(if r.is_empty() {
        "dismissed without an answer".into()
    } else {
        r.to_owned()
    });
    ask.answered_at = Some(rfc3339(now));
    ask.answered_by = Some(by.to_owned());
    Ok(())
}

/// True when `ask` waits to be delivered to the session `harness`/`session_id`:
/// answered or dismissed by a person, not yet delivered. A replaced ask is
/// not delivered: the session raised the newer one itself.
pub fn due_for(ask: &Ask, harness: &str, session_id: &str) -> bool {
    !ask.delivered
        && ask.session_id == session_id
        && (ask.harness.is_empty() || harness.is_empty() || ask.harness == harness)
        && match ask.status {
            AskStatus::Answered => true,
            AskStatus::Dismissed => ask.answered_by.as_deref() != Some("foremain"),
            AskStatus::Open => false,
        }
}

/// Mark an ask delivered at `now`.
pub fn mark_delivered(ask: &mut Ask, now: i64) {
    ask.delivered = true;
    ask.delivered_at = Some(rfc3339(now));
}

/// The context text that delivers `asks` into the session's next turn.
pub fn delivery_text(asks: &[&Ask]) -> String {
    let mut s = String::from(ANSWER_FRAME);
    for a in asks {
        let ans = a.answer.as_deref().unwrap_or("");
        match a.status {
            AskStatus::Answered => {
                s.push_str(&format!(
                    "\n- Ask {} \"{}\": answered \"{ans}\"",
                    a.id, a.title
                ));
            }
            _ => s.push_str(&format!(
                "\n- Ask {} \"{}\": dismissed ({ans}); decide without it",
                a.id, a.title
            )),
        }
        if let Some(by) = &a.answered_by {
            s.push_str(&format!(" [via {by}]"));
        }
    }
    s
}

fn secs(s: Option<&str>) -> Option<i64> {
    s.and_then(Timestamp::parse).map(|t| t.unix)
}

/// True when the ask should be removed at `now` (design 12): resolved and
/// delivered (or dismissed) more than a day ago; an undelivered answer is
/// kept for a week.
pub fn prunable(ask: &Ask, now: i64) -> bool {
    let Some(at) = secs(ask.answered_at.as_deref()) else {
        return false;
    };
    let age = now - at;
    match ask.status {
        AskStatus::Open => false,
        AskStatus::Dismissed => age > RESOLVED_RETENTION_SECS,
        AskStatus::Answered if ask.delivered => age > RESOLVED_RETENTION_SECS,
        AskStatus::Answered => age > UNDELIVERED_RETENTION_SECS,
    }
}

/// Order for the queue: oldest open first, then the rest newest first.
pub fn queue_order(a: &Ask, b: &Ask) -> std::cmp::Ordering {
    let open = |x: &Ask| u8::from(x.status != AskStatus::Open);
    open(a).cmp(&open(b)).then_with(|| {
        if a.status == AskStatus::Open {
            a.raised_at.cmp(&b.raised_at)
        } else {
            b.raised_at.cmp(&a.raised_at)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Raise {
        Raise {
            harness: "codex".into(),
            session_id: "0193a1b2-c3d4-7e8f".into(),
            session: "widgets".into(),
            machine: "host-a".into(),
            title: "Ship the migration now?".into(),
            options: vec!["*yes".into(), "no".into()],
            ..Raise::default()
        }
    }

    #[test]
    fn raise_answer_deliver_once() {
        let mut a = raise(&base(), 1_800_000_000_000).unwrap();
        assert_eq!(a.id, "mywpiww0-0193a1b2");
        assert_eq!(a.route, Route::Own);
        assert!(a.options[0].recommended);
        assert!(
            !due_for(&a, "codex", "0193a1b2-c3d4-7e8f"),
            "open is not due"
        );
        answer(&mut a, "2", "terminal", 1_800_000_100).unwrap();
        assert_eq!(a.answer.as_deref(), Some("no"));
        assert!(due_for(&a, "codex", "0193a1b2-c3d4-7e8f"));
        assert!(!due_for(&a, "claude-code", "0193a1b2-c3d4-7e8f"));
        assert!(!due_for(&a, "codex", "other"));
        let text = delivery_text(&[&a]);
        assert!(text.starts_with(ANSWER_FRAME) && text.contains("answered \"no\""));
        mark_delivered(&mut a, 1_800_000_200);
        assert!(
            !due_for(&a, "codex", "0193a1b2-c3d4-7e8f"),
            "delivered once"
        );
        assert!(
            answer(&mut a, "yes", "terminal", 1)
                .unwrap_err()
                .contains("already answered")
        );
    }

    #[test]
    fn answer_by_number_out_of_range_and_free_text() {
        let mut a = raise(&base(), 1).unwrap();
        assert!(resolve_answer(&a, "3").unwrap_err().contains("1 to 2"));
        answer(&mut a, "wait for review", "terminal", 2).unwrap();
        assert_eq!(a.answer.as_deref(), Some("wait for review"));
    }

    #[test]
    fn refusals_say_why() {
        let mut r = base();
        r.title = " ".into();
        assert!(raise(&r, 1).unwrap_err().contains("empty"));
        let mut r = base();
        r.route = "person:../x".into();
        assert!(raise(&r, 1).unwrap_err().contains("route"));
        let mut r = base();
        r.session_id = String::new();
        assert!(raise(&r, 1).unwrap_err().contains("FOREMAIN_SESSION_ID"));
        let mut r = base();
        r.route = "role:reviewer".into();
        assert_eq!(raise(&r, 1).unwrap().route, Route::Role("reviewer".into()));
        let mut r = base();
        r.attribution = Attribution::new("alice@example.com", "");
        assert!(raise(&r, 1).unwrap_err().contains("not a handle"));
    }

    #[test]
    fn supersede_is_not_delivered_but_dismiss_is() {
        let old = raise(&base(), 1000).unwrap();
        let new = raise(&base(), 2000).unwrap();
        let all = vec![old.clone(), new.clone()];
        let s = superseded(&all, &new);
        assert_eq!(s.len(), 1);
        let mut o = s[0].clone();
        supersede(&mut o, &new.id, 3);
        assert!(!due_for(&o, "codex", &o.session_id));
        let mut d = old;
        dismiss(&mut d, "", "terminal", 3).unwrap();
        assert!(due_for(&d, "codex", &d.session_id));
        assert!(delivery_text(&[&d]).contains("dismissed"));
    }

    #[test]
    fn prune_rules() {
        let mut a = raise(&base(), 0).unwrap();
        assert!(!prunable(&a, 10_000_000));
        answer(&mut a, "yes", "terminal", 100).unwrap();
        assert!(
            !prunable(&a, 100 + RESOLVED_RETENTION_SECS + 1),
            "undelivered kept"
        );
        assert!(prunable(&a, 100 + UNDELIVERED_RETENTION_SECS + 1));
        mark_delivered(&mut a, 100);
        assert!(prunable(&a, 100 + RESOLVED_RETENTION_SECS + 1));
        assert!(!prunable(&a, 100 + RESOLVED_RETENTION_SECS - 1));
    }

    #[test]
    fn lens_format_reads_and_writes_back() {
        let lens = r#"{"id":"mx14hpjt-453452d7","sessionId":"453452d7-aaaa","session":"widgets","machine":"host-a","at":1795913438105,"status":"open","cls":"accountability","title":"Deploy?","why":"live","options":[{"name":"yes","consequence":"c","tags":["risk-live"],"recommended":true}],"ifSilent":"wait"}"#;
        let (mut a, f) = parse(lens).unwrap();
        assert_eq!(f, Format::Lens);
        assert_eq!(a.harness, "claude-code");
        assert_eq!(a.raised_at, "2026-11-29T00:50:38Z");
        answer(&mut a, "1", "terminal", 5).unwrap();
        let back = write_back_lens(lens, &a, 1_795_913_500_000).unwrap();
        let v: serde_json::Value = serde_json::from_str(&back).unwrap();
        assert_eq!(v["status"], "answered");
        assert_eq!(v["answer"], "yes");
        assert_eq!(v["cls"], "accountability", "lens fields kept");
        assert_eq!(v["options"][0]["tags"][0], "risk-live");
        assert!(parse("{").is_err());
        assert!(parse(r#"{"id":"x","status":"weird"}"#).is_err());
    }

    #[test]
    fn v1_round_trips() {
        let a = raise(&base(), 77).unwrap();
        let text = serde_json::to_string(&a).unwrap();
        let (b, f) = parse(&text).unwrap();
        assert_eq!((a, Format::V1), (b, f));
        assert!(valid_id("mx-1") && !valid_id("../x") && !valid_id(".x"));
    }
}
