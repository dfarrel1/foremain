//! Asks on the bus (design 11.1 and 20.2): how an ask raised on one machine
//! reaches the person it is for on another machine, and how the answer
//! comes back.
//!
//! An ask is published as an event on topic [`TOPIC_ASK`] whose `msg` is an
//! [`AskSummary`] (`ask-event.v1`). An answer or a dismissal, from any
//! machine, is an event on topic [`TOPIC_RESOLVED`] whose `msg` is a
//! [`Resolution`] (`ask-resolution.v1`). Both carry `ref_id` = the ask id.
//! An ask routed to the asking person (`self`) goes on `internal`, which the
//! person's own machines share; an ask routed to someone else goes on the
//! team space. A resolution goes on the namespace its ask came on.
//!
//! A resolution counts only when its poster may resolve that ask
//! ([`may_resolve`]): the bus signs each event's party, and the team
//! directory binds a handle to its party, so on the team space a party
//! cannot answer an ask routed to someone else. Resolutions that do not
//! count are kept, with why, for display.
//!
//! The asking machine keeps the full ask in its own file and puts a remote
//! resolution into it with [`apply`], through [`ask::answer`] and
//! [`ask::dismiss`], so the first resolution wins on every machine as it
//! does locally.
//!
//! No I/O: the caller reads and posts the events.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::ask::{self, Ask, AskOption, AskStatus};
use crate::bus::{Event, INTERNAL, MAX_MSG_BYTES};
use crate::team::{Route, TeamDirectory};

/// Topic of an ask event.
pub const TOPIC_ASK: &str = "ask";
/// Topic of an answer or dismissal.
pub const TOPIC_RESOLVED: &str = "ask-resolved";
/// `schema` of an ask event's `msg`.
pub const ASK_SCHEMA: &str = "ask-event.v1";
/// `schema` of a resolution's `msg`.
pub const RESOLUTION_SCHEMA: &str = "ask-resolution.v1";

/// What an ask event carries: an `ask.v1` without its answer and delivery
/// fields. Long texts are shortened to fit one bus message; `truncated`
/// says so, and the asking machine's file keeps the whole text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AskSummary {
    /// Always [`ASK_SCHEMA`].
    pub schema: String,
    /// The ask id.
    pub id: String,
    /// The asking session's harness.
    #[serde(default)]
    pub harness: String,
    /// The asking session.
    #[serde(default)]
    pub session_id: String,
    /// The asking session's display name.
    #[serde(default)]
    pub session: String,
    /// The asking computer.
    #[serde(default)]
    pub machine: String,
    /// The repository.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    /// When it was raised.
    pub raised_at: String,
    /// The question.
    pub title: String,
    /// Why it needs a person.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub why: String,
    /// Offered answers.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<AskOption>,
    /// What the session does if nobody answers.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub if_silent: String,
    /// Who it is for.
    #[serde(default)]
    pub route: Route,
    /// The asking person's handle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    /// The asking person's party.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub party: Option<String>,
    /// A text was shortened to fit one bus message.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
}

impl AskSummary {
    /// The summary of an ask, full length.
    pub fn of(a: &Ask) -> AskSummary {
        AskSummary {
            schema: ASK_SCHEMA.into(),
            id: a.id.clone(),
            harness: a.harness.clone(),
            session_id: a.session_id.clone(),
            session: a.session.clone(),
            machine: a.machine.clone(),
            repo: a.repo.clone(),
            raised_at: a.raised_at.clone(),
            title: a.title.clone(),
            why: a.why.clone(),
            options: a.options.clone(),
            if_silent: a.if_silent.clone(),
            route: a.route.clone(),
            owner: a.attribution.owner.clone(),
            party: a.attribution.party.clone(),
            truncated: false,
        }
    }

    /// An open ask with these fields, for code that answers it with
    /// [`ask::resolve_answer`] or shows it beside local asks.
    pub fn to_ask(&self) -> Ask {
        Ask {
            schema_version: ask::SCHEMA_VERSION,
            id: self.id.clone(),
            harness: self.harness.clone(),
            session_id: self.session_id.clone(),
            session: self.session.clone(),
            machine: self.machine.clone(),
            repo: self.repo.clone(),
            raised_at: self.raised_at.clone(),
            status: AskStatus::Open,
            title: self.title.clone(),
            why: self.why.clone(),
            options: self.options.clone(),
            if_silent: self.if_silent.clone(),
            answer: None,
            answered_at: None,
            answered_by: None,
            delivered: false,
            delivered_at: None,
            attribution: crate::team::Attribution {
                owner: self.owner.clone(),
                party: self.party.clone(),
            },
            route: self.route.clone(),
        }
    }
}

/// Cut `s` to at most `max` bytes on a character boundary, marking the cut.
fn shorten(s: &mut String, max: usize) {
    if s.len() <= max {
        return;
    }
    let mut end = max.saturating_sub(3);
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s.truncate(end);
    s.push_str("...");
}

/// The `msg` of an ask event: [`AskSummary`] as compact JSON, at most one
/// bus message long. The longest of `why`, `if_silent`, the consequences and
/// last the title is halved until it fits.
pub fn ask_event(a: &Ask) -> String {
    let mut s = AskSummary::of(a);
    loop {
        let text = serde_json::to_string(&s).unwrap_or_default();
        if text.len() <= MAX_MSG_BYTES {
            return text;
        }
        s.truncated = true;
        let mut fields: Vec<&mut String> = vec![&mut s.why, &mut s.if_silent];
        for o in &mut s.options {
            fields.push(&mut o.consequence);
        }
        let longest = fields.into_iter().max_by_key(|f| f.len());
        match longest {
            Some(f) if f.len() > 16 => {
                let half = f.len() / 2;
                shorten(f, half);
            }
            _ => {
                let half = s.title.len() / 2;
                if half < 16 {
                    // Option names are answer text and are never cut; an
                    // ask whose names alone exceed a message keeps its
                    // names and drops the rest.
                    s.options.iter_mut().for_each(|o| o.consequence.clear());
                    s.why.clear();
                    s.if_silent.clear();
                    return serde_json::to_string(&s).unwrap_or_default();
                }
                shorten(&mut s.title, half);
            }
        }
    }
}

/// Whether a resolution answers or dismisses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    /// A person answered.
    Answer,
    /// A person dismissed it.
    Dismiss,
}

/// An answer or a dismissal, from any machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Resolution {
    /// Always [`RESOLUTION_SCHEMA`].
    pub schema: String,
    /// The ask id.
    pub id: String,
    /// Answer or dismissal.
    pub kind: Kind,
    /// The answer text (an option's name, never its number) or the reason.
    #[serde(default)]
    pub text: String,
    /// Where it came from: `terminal`, `phone:<device>`, or a handle.
    pub by: String,
    /// When (RFC 3339, UTC).
    pub at: String,
}

/// The `msg` of a resolution event.
pub fn resolution_event(ask_id: &str, kind: Kind, text: &str, by: &str, at: &str) -> String {
    serde_json::to_string(&Resolution {
        schema: RESOLUTION_SCHEMA.into(),
        id: ask_id.into(),
        kind,
        text: text.into(),
        by: by.into(),
        at: at.into(),
    })
    .unwrap_or_default()
}

/// One ask as the bus says it stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folded {
    /// The ask.
    pub ask: AskSummary,
    /// The namespace its event came on: post a resolution there.
    pub ns: String,
    /// The ask event's id.
    pub event_id: String,
    /// The first resolution that counts, by (`ts`, event id); `None` while
    /// open.
    pub resolution: Option<Resolution>,
    /// Who posted it: their handle and party.
    pub resolved_by: Option<(String, String)>,
    /// Resolutions that do not count: from someone who may not resolve
    /// the ask, or after the first.
    pub ignored: Vec<Ignored>,
}

/// A resolution that does not count, with who posted it and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ignored {
    /// The resolution.
    pub resolution: Resolution,
    /// The poster's handle.
    pub owner: String,
    /// The poster's party.
    pub party: String,
    /// Why it does not count.
    pub reason: String,
}

impl Folded {
    /// Not answered or dismissed anywhere yet.
    pub fn open(&self) -> bool {
        self.resolution.is_none()
    }
}

fn ns_of(e: &Event) -> String {
    if e.ns.is_empty() {
        INTERNAL.to_owned()
    } else {
        e.ns.clone()
    }
}

fn sorted<'a>(events: impl IntoIterator<Item = &'a Event>) -> Vec<&'a Event> {
    let mut v: Vec<&Event> = events.into_iter().collect();
    v.sort_by(|a, b| (&a.ts, &a.id).cmp(&(&b.ts, &b.id)));
    v
}

/// Parse a resolution event, or `None` for any other event.
pub fn resolution_of(e: &Event) -> Option<Resolution> {
    if e.topic != TOPIC_RESOLVED {
        return None;
    }
    let r: Resolution = serde_json::from_str(&e.msg).ok()?;
    (r.schema == RESOLUTION_SCHEMA).then_some(r)
}

/// Parse an ask event, or `None` for any other event.
pub fn summary_of(e: &Event) -> Option<AskSummary> {
    if e.topic != TOPIC_ASK {
        return None;
    }
    let s: AskSummary = serde_json::from_str(&e.msg).ok()?;
    (s.schema == ASK_SCHEMA && ask::valid_id(&s.id)).then_some(s)
}

/// Every ask the events hold, by ask id, with how it stands. Events may
/// come from several namespaces and in any order. The same ask published
/// twice keeps its first event. Without a team directory, a resolution on a
/// shared namespace cannot be checked and does not count: see [`fold_in`].
pub fn fold<'a>(events: impl IntoIterator<Item = &'a Event>) -> BTreeMap<String, Folded> {
    fold_in(events, None)
}

/// [`fold`], checking each resolution's poster against `directory`
/// ([`may_resolve`]).
pub fn fold_in<'a>(
    events: impl IntoIterator<Item = &'a Event>,
    directory: Option<&TeamDirectory>,
) -> BTreeMap<String, Folded> {
    let events = sorted(events);
    let mut out: BTreeMap<String, Folded> = BTreeMap::new();
    for e in &events {
        if let Some(s) = summary_of(e) {
            out.entry(s.id.clone()).or_insert_with(|| Folded {
                ask: s,
                ns: ns_of(e),
                event_id: e.id.clone(),
                resolution: None,
                resolved_by: None,
                ignored: vec![],
            });
        }
    }
    for e in &events {
        let Some(r) = resolution_of(e) else { continue };
        let Some(f) = out.get_mut(&r.id) else {
            continue;
        };
        let verdict = if f.ns == ns_of(e) {
            may_resolve(&f.ask, r.kind, &f.ns, &e.owner, &e.party, directory)
        } else {
            Err(format!(
                "posted on {}, not on the ask's namespace {}",
                ns_of(e),
                f.ns
            ))
        };
        let ignore = |reason: String| Ignored {
            resolution: r.clone(),
            owner: e.owner.clone(),
            party: e.party.clone(),
            reason,
        };
        match verdict {
            Err(why) => f.ignored.push(ignore(why)),
            Ok(()) if f.resolution.is_some() => {
                f.ignored
                    .push(ignore("the ask was already resolved".into()));
            }
            Ok(()) => {
                f.resolution = Some(r.clone());
                f.resolved_by = Some((e.owner.clone(), e.party.clone()));
            }
        }
    }
    out
}

/// Whether the poster of a resolution (their handle `owner` and their
/// signed `party`) may resolve the ask on namespace `ns`.
///
/// - On `internal` (the asking person's own machines and phone), anyone
///   of the asker's party: the daemons accept nothing else there.
/// - On a shared namespace, the poster's handle must belong to their party
///   in the team directory. An answer must come from someone the ask is
///   addressed to ([`addressed_to`]: the routed person, a holder of the
///   role, any other member for `team`); a dismissal from them or from the
///   asker.
pub fn may_resolve(
    s: &AskSummary,
    kind: Kind,
    ns: &str,
    owner: &str,
    party: &str,
    directory: Option<&TeamDirectory>,
) -> Result<(), String> {
    if ns == INTERNAL {
        return match &s.party {
            Some(p) if !party.is_empty() && party != p => Err(format!(
                "party {party} posted on internal, which belongs to the asker's party {p}"
            )),
            _ => Ok(()),
        };
    }
    let Some(d) = directory else {
        return Err("no team directory to check who posted it".into());
    };
    let Some(person) = d.person(owner) else {
        return Err(format!("{owner:?} is not a member of team {}", d.team));
    };
    if person.party != party {
        return Err(format!(
            "{owner} belongs to party {}, but party {party:?} posted it",
            person.party
        ));
    }
    let me = Reader {
        handle: owner.to_owned(),
        party: party.to_owned(),
        roles: person.roles.clone(),
    };
    let target = addressed_to(s, &me);
    let asker = match (&s.owner, &s.party) {
        (Some(o), _) => o == owner,
        (None, Some(p)) => p == party,
        (None, None) => false,
    };
    match kind {
        Kind::Answer if target => Ok(()),
        Kind::Answer => Err(format!(
            "{owner}@{party} is not who the ask is for ({})",
            s.route
        )),
        Kind::Dismiss if target || asker => Ok(()),
        Kind::Dismiss => Err(format!(
            "{owner}@{party} is neither who the ask is for ({}) nor its asker",
            s.route
        )),
    }
}

/// Put remote resolutions into this machine's own asks: each open ask that
/// a resolution event names is answered or dismissed as if it were done
/// here, so a second resolution is refused exactly as `foremain asks answer`
/// refuses one. A resolution counts only on the namespace the ask was
/// routed to and from a poster who may resolve it ([`may_resolve`]).
/// Returns the ids changed. `now` is used when a resolution's `at` does not
/// parse.
pub fn apply<'a>(
    asks: &mut [Ask],
    events: impl IntoIterator<Item = &'a Event>,
    directory: Option<&TeamDirectory>,
    now: i64,
) -> Vec<String> {
    let mut changed = vec![];
    for e in sorted(events) {
        let Some(r) = resolution_of(e) else { continue };
        let Some(a) = asks.iter_mut().find(|a| a.id == r.id) else {
            continue;
        };
        let on_internal = ns_of(e) == INTERNAL;
        if on_internal != (ns_for(&a.route) == Placement::Own) {
            continue;
        }
        let summary = AskSummary::of(a);
        if may_resolve(&summary, r.kind, &ns_of(e), &e.owner, &e.party, directory).is_err() {
            continue;
        }
        let at = crate::time::Timestamp::parse(&r.at).map_or(now, |t| t.unix);
        let done = match r.kind {
            Kind::Answer => ask::answer(a, &r.text, &r.by, at),
            Kind::Dismiss => ask::dismiss(a, &r.text, &r.by, at),
        };
        if done.is_ok() {
            changed.push(a.id.clone());
        }
    }
    changed
}

/// Where an ask's event goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    /// `internal`: the asking person's own machines.
    Own,
    /// The team space.
    Team,
}

/// `self` stays with the asking person; every other route goes to the team.
pub fn ns_for(route: &Route) -> Placement {
    match route {
        Route::Own => Placement::Own,
        _ => Placement::Team,
    }
}

/// Who is reading: their handle, party and roles (roles from the team
/// directory).
#[derive(Debug, Clone, Default)]
pub struct Reader {
    /// Handle.
    pub handle: String,
    /// Party.
    pub party: String,
    /// Roles.
    pub roles: Vec<String>,
}

/// Whether an ask needs this reader: a `self` ask needs the asking person;
/// `person:<h>` needs `h`; `role:<r>` needs everyone holding `r`; `team`
/// needs everyone but the asker. An ask routed elsewhere never shows on the
/// asker's own queue.
pub fn addressed_to(s: &AskSummary, me: &Reader) -> bool {
    let asker_is_me = match (&s.owner, &s.party) {
        (Some(o), _) => *o == me.handle,
        (None, Some(p)) => *p == me.party,
        (None, None) => true,
    };
    match &s.route {
        Route::Own => asker_is_me,
        Route::Person(h) => *h == me.handle,
        Route::Role(r) => me.roles.contains(r),
        Route::Team => !asker_is_me,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ask::Raise;

    fn raised(route: &str, owner: &str, party: &str) -> Ask {
        ask::raise(
            &Raise {
                harness: "codex".into(),
                session_id: "0193a1b2-c3d4".into(),
                session: "widgets".into(),
                machine: "host-a".into(),
                title: "Ship it?".into(),
                why: "the release needs a person".into(),
                options: vec!["*yes".into(), "no".into()],
                if_silent: "waits".into(),
                attribution: crate::team::Attribution::new(owner, party),
                route: route.into(),
                ..Raise::default()
            },
            1_765_000_000_000,
        )
        .unwrap()
    }

    fn event(id: &str, ts: &str, ns: &str, topic: &str, msg: &str, ref_id: &str) -> Event {
        Event {
            v: 2,
            id: id.into(),
            ts: ts.into(),
            level: "info".into(),
            topic: topic.into(),
            msg: msg.into(),
            ns: ns.into(),
            ref_id: ref_id.into(),
            ..Event::default()
        }
    }

    #[test]
    fn an_ask_event_round_trips_and_fits_one_message() {
        let a = raised("person:teammate-b", "admin-a", "party-a");
        let msg = ask_event(&a);
        let e = event(
            "01A",
            "2026-12-04T10:00:00Z",
            "shared/team-acme",
            TOPIC_ASK,
            &msg,
            &a.id,
        );
        let s = summary_of(&e).unwrap();
        assert_eq!(s, AskSummary::of(&a));
        assert_eq!(s.to_ask().options, a.options);

        let mut long = a.clone();
        long.why = "w".repeat(1900);
        long.if_silent = "s\u{e9}".repeat(600);
        let msg = ask_event(&long);
        assert!(msg.len() <= MAX_MSG_BYTES, "{}", msg.len());
        let s: AskSummary = serde_json::from_str(&msg).unwrap();
        assert!(s.truncated && s.why.ends_with("..."));
        assert_eq!(s.options[0].name, "yes");
    }

    #[test]
    fn the_first_resolution_wins_on_the_asks_namespace() {
        let a = raised("self", "admin-a", "party-a");
        let ns = INTERNAL;
        let ask_ev = event(
            "01A",
            "2026-12-04T10:00:00Z",
            ns,
            TOPIC_ASK,
            &ask_event(&a),
            &a.id,
        );
        let first = event(
            "01C",
            "2026-12-04T10:01:00Z",
            ns,
            TOPIC_RESOLVED,
            &resolution_event(
                &a.id,
                Kind::Answer,
                "yes",
                "phone:dev1",
                "2026-12-04T10:01:00Z",
            ),
            &a.id,
        );
        let second = event(
            "01D",
            "2026-12-04T10:02:00Z",
            ns,
            TOPIC_RESOLVED,
            &resolution_event(
                &a.id,
                Kind::Dismiss,
                "late",
                "terminal",
                "2026-12-04T10:02:00Z",
            ),
            &a.id,
        );
        let elsewhere = event(
            "01B",
            "2026-12-04T10:00:30Z",
            "shared/team-acme",
            TOPIC_RESOLVED,
            &resolution_event(
                &a.id,
                Kind::Answer,
                "no",
                "teammate-x",
                "2026-12-04T10:00:30Z",
            ),
            &a.id,
        );
        // Out of order on purpose: the fold sorts.
        let f = fold([&second, &first, &elsewhere, &ask_ev]);
        let one = &f[&a.id];
        assert_eq!(one.ns, "internal");
        assert_eq!(one.resolution.as_ref().unwrap().by, "phone:dev1");
        assert_eq!(one.ignored.len(), 2, "{:?}", one.ignored);
        assert!(
            one.ignored
                .iter()
                .any(|i| i.reason.contains("not on the ask's namespace"))
        );
        assert!(!one.open());

        let mut mine = vec![a.clone()];
        let changed = apply(&mut mine, [&second, &first], None, 0);
        assert_eq!(changed, std::slice::from_ref(&a.id));
        assert_eq!(mine[0].status, AskStatus::Answered);
        assert_eq!(mine[0].answer.as_deref(), Some("yes"));
        assert_eq!(mine[0].answered_by.as_deref(), Some("phone:dev1"));
    }

    fn team() -> TeamDirectory {
        serde_json::from_value(serde_json::json!({
            "schema_version": 1, "team": "acme", "admins": ["admin-a"],
            "people": [
                {"handle": "admin-a", "party": "party-a", "authority_fingerprint": "sha256:aa"},
                {"handle": "teammate-b", "party": "party-b", "authority_fingerprint": "sha256:bb"},
                {"handle": "teammate-c", "party": "party-c", "authority_fingerprint": "sha256:cc"}
            ],
            "machines": [], "spaces": []
        }))
        .unwrap()
    }

    fn resolution(
        id: &str,
        ts: &str,
        ask: &str,
        kind: Kind,
        text: &str,
        owner: &str,
        party: &str,
    ) -> Event {
        Event {
            owner: owner.into(),
            party: party.into(),
            ..event(
                id,
                ts,
                "shared/team-acme",
                TOPIC_RESOLVED,
                &resolution_event(ask, kind, text, owner, ts),
                ask,
            )
        }
    }

    #[test]
    fn only_who_an_ask_is_for_may_answer_it() {
        let a = raised("person:teammate-b", "admin-a", "party-a");
        let d = team();
        let ask_ev = Event {
            owner: "admin-a".into(),
            party: "party-a".into(),
            ..event(
                "01A",
                "2026-12-04T10:00:00Z",
                "shared/team-acme",
                TOPIC_ASK,
                &ask_event(&a),
                &a.id,
            )
        };
        // Party C answers first, then party C posts as teammate-b, then
        // teammate-b answers: only the last counts.
        let by_c = resolution(
            "01B",
            "2026-12-04T10:01:00Z",
            &a.id,
            Kind::Answer,
            "no",
            "teammate-c",
            "party-c",
        );
        let forged = resolution(
            "01C",
            "2026-12-04T10:02:00Z",
            &a.id,
            Kind::Answer,
            "no",
            "teammate-b",
            "party-c",
        );
        let by_b = resolution(
            "01D",
            "2026-12-04T10:03:00Z",
            &a.id,
            Kind::Answer,
            "yes",
            "teammate-b",
            "party-b",
        );
        let f = &fold_in([&ask_ev, &by_c, &forged, &by_b], Some(&d))[&a.id];
        assert_eq!(f.resolution.as_ref().unwrap().text, "yes");
        assert_eq!(f.resolved_by, Some(("teammate-b".into(), "party-b".into())));
        assert_eq!(f.ignored.len(), 2);
        assert!(
            f.ignored[0].reason.contains("is not who the ask is for"),
            "{:?}",
            f.ignored
        );
        assert!(
            f.ignored[1].reason.contains("belongs to party party-b"),
            "{:?}",
            f.ignored
        );
        // Without a directory nothing on the team space can be checked.
        assert!(fold([&ask_ev, &by_b])[&a.id].open());

        let mut mine = vec![a.clone()];
        let changed = apply(&mut mine, [&by_c, &forged, &by_b], Some(&d), 0);
        assert_eq!(changed, std::slice::from_ref(&a.id));
        assert_eq!(mine[0].answer.as_deref(), Some("yes"));

        // The asker may dismiss; a third party may not.
        let dismiss_c = resolution(
            "01E",
            "2026-12-04T10:04:00Z",
            &a.id,
            Kind::Dismiss,
            "",
            "teammate-c",
            "party-c",
        );
        let dismiss_a = resolution(
            "01F",
            "2026-12-04T10:05:00Z",
            &a.id,
            Kind::Dismiss,
            "moot",
            "admin-a",
            "party-a",
        );
        let f = &fold_in([&ask_ev, &dismiss_c, &dismiss_a], Some(&d))[&a.id];
        assert_eq!(f.resolution.as_ref().unwrap().kind, Kind::Dismiss);
        assert_eq!(f.resolved_by.as_ref().unwrap().0, "admin-a");
    }

    #[test]
    fn a_routed_ask_needs_its_target_and_not_its_asker() {
        let me_a = Reader {
            handle: "admin-a".into(),
            party: "party-a".into(),
            roles: vec![],
        };
        let me_b = Reader {
            handle: "teammate-b".into(),
            party: "party-b".into(),
            roles: vec!["reviewer".into()],
        };
        let s = |route: &str| AskSummary::of(&raised(route, "admin-a", "party-a"));
        assert!(addressed_to(&s("self"), &me_a) && !addressed_to(&s("self"), &me_b));
        let p = s("person:teammate-b");
        assert!(addressed_to(&p, &me_b) && !addressed_to(&p, &me_a));
        assert!(addressed_to(&s("role:reviewer"), &me_b));
        assert!(!addressed_to(&s("role:reviewer"), &me_a));
        assert!(addressed_to(&s("team"), &me_b) && !addressed_to(&s("team"), &me_a));
        assert_eq!(ns_for(&p.route), Placement::Team);
        assert_eq!(ns_for(&Route::Own), Placement::Own);
    }
}
