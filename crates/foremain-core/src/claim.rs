//! Claims on the bus (design 20.2): a `claim` event says a person took or
//! released a track or an issue, so a claim is visible on every teammate's
//! machine before anything is pushed, and `track context` and `pickup` can
//! warn when another person's claim covers the same paths.
//!
//! A subject is a track (`track:<name>`), an issue (`issue:<number or name>`) or a
//! resource lock (`lock:<name>`, such as a shared dev environment), which
//! may carry an `expires` time after which nobody holds it.
//!
//! The event's `msg` is a [`Claim`] (`claim.v1`); who claimed rides on the
//! event's own `owner`, `party` and `session_id`. Claims go on the team space
//! when there is one, else on `internal`. [`fold`] gives who holds each
//! subject now and which subjects two parties hold at once; [`overlaps`]
//! finds other people's held paths that overlap a set of paths.
//!
//! No I/O: the caller reads and posts the events.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::bus::Event;

/// Topic of a claim event.
pub const TOPIC: &str = "claim";
/// `schema` of a claim's `msg`.
pub const SCHEMA: &str = "claim.v1";

/// What a claim event does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Action {
    /// The poster takes the subject.
    Take,
    /// The poster lets it go.
    Release,
    /// Someone reminds the holder that the subject has been idle.
    Nudge,
}

/// The person holding a subject, on a nudge (where the poster is not the
/// holder).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Holder {
    /// Handle.
    pub owner: String,
    /// Party.
    pub party: String,
    /// Session, when known.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub session_id: String,
}

/// `claim.v1`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Claim {
    /// Always [`SCHEMA`].
    pub schema: String,
    /// `track:<name>`, `issue:<number or name>` or `lock:<name>`.
    pub subject: String,
    /// Take, release or nudge.
    pub action: Action,
    /// A title for people.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Paths the claim covers (repository-relative; a directory covers what
    /// is under it).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<String>,
    /// When the holder expects to be done (RFC 3339).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eta: Option<String>,
    /// Why, on a release.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The holder, on a nudge.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub holder: Option<Holder>,
    /// Seconds idle, on a nudge.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idle_secs: Option<u64>,
    /// When a take lapses by itself (RFC 3339); after it, [`fold_at`]
    /// counts nobody as holding it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires: Option<String>,
}

impl Claim {
    /// A claim with only its subject and action set.
    pub fn new(subject: &str, action: Action) -> Claim {
        Claim {
            schema: SCHEMA.into(),
            subject: subject.into(),
            action,
            title: None,
            paths: vec![],
            eta: None,
            reason: None,
            holder: None,
            idle_secs: None,
            expires: None,
        }
    }

    /// Why the subject is malformed, if it is.
    pub fn problem(&self) -> Option<String> {
        let ok = match self.subject.split_once(':') {
            Some(("track", n)) => !n.is_empty() && !n.contains(char::is_whitespace),
            // A forge numbers issues; a plain-git issue has a name.
            Some(("issue", n)) => crate::bus::valid_bus(n),
            Some(("lock", n)) => crate::bus::valid_name(n),
            _ => false,
        };
        if !ok {
            return Some(format!(
                "claim subject {:?} must be track:<name>, issue:<number or name> or lock:<name>",
                self.subject
            ));
        }
        if let Some(e) = &self.expires
            && crate::time::Timestamp::parse(e).is_none()
        {
            return Some(format!("claim expires {e:?} is not an RFC 3339 time"));
        }
        None
    }
}

/// The `msg` of a claim event.
pub fn claim_event(c: &Claim) -> String {
    serde_json::to_string(c).unwrap_or_default()
}

/// Parse a claim event, or `None` for any other event (including today's
/// free-text `claim` lines, which predate `claim.v1`).
pub fn claim_of(e: &Event) -> Option<Claim> {
    if e.topic != TOPIC {
        return None;
    }
    let c: Claim = serde_json::from_str(&e.msg).ok()?;
    (c.schema == SCHEMA && c.problem().is_none()).then_some(c)
}

/// One person holding a subject.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hold {
    /// Handle.
    pub owner: String,
    /// Party.
    pub party: String,
    /// Session.
    pub session_id: String,
    /// The take that holds it.
    pub claim: Claim,
    /// When it was taken.
    pub ts: String,
    /// The take event's id.
    pub event_id: String,
}

/// Who holds one subject now.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Held {
    /// Every person whose latest take has not been released, oldest first.
    /// More than one person is a conflict.
    pub holders: Vec<Hold>,
    /// The latest nudge, if any.
    pub nudged: Option<(Claim, String)>,
}

impl Held {
    /// Two or more people hold it.
    pub fn conflict(&self) -> bool {
        let mut people: Vec<(&str, &str)> = self
            .holders
            .iter()
            .map(|h| (h.owner.as_str(), h.party.as_str()))
            .collect();
        people.dedup();
        people.len() > 1
    }
}

/// Who holds each subject, by subject, from claim events in any order. A
/// person's later take replaces their earlier one; their release ends it. A
/// subject nobody holds is left out. Nothing expires: see [`fold_at`].
pub fn fold<'a>(events: impl IntoIterator<Item = &'a Event>) -> BTreeMap<String, Held> {
    fold_at(events, i64::MIN)
}

/// [`fold`] at `now` (Unix seconds): a take whose `expires` is at or
/// before `now` holds nothing.
pub fn fold_at<'a>(
    events: impl IntoIterator<Item = &'a Event>,
    now: i64,
) -> BTreeMap<String, Held> {
    let mut v: Vec<&Event> = events.into_iter().collect();
    v.sort_by(|a, b| (&a.ts, &a.id).cmp(&(&b.ts, &b.id)));
    let mut out: BTreeMap<String, Held> = BTreeMap::new();
    for e in v {
        let Some(c) = claim_of(e) else { continue };
        let held = out.entry(c.subject.clone()).or_default();
        let same = |h: &Hold| h.owner == e.owner && h.party == e.party;
        match c.action {
            Action::Take => {
                held.holders.retain(|h| !same(h));
                held.holders.push(Hold {
                    owner: e.owner.clone(),
                    party: e.party.clone(),
                    session_id: e.session_id.clone(),
                    claim: c,
                    ts: e.ts.clone(),
                    event_id: e.id.clone(),
                });
            }
            Action::Release => held.holders.retain(|h| !same(h)),
            Action::Nudge => held.nudged = Some((c, e.ts.clone())),
        }
    }
    for h in out.values_mut() {
        h.holders.retain(|x| {
            x.claim
                .expires
                .as_deref()
                .and_then(crate::time::Timestamp::parse)
                .is_none_or(|t| t.unix > now)
        });
    }
    out.retain(|_, h| !h.holders.is_empty());
    out
}

/// Whether two repository paths overlap: equal, or one is a directory that
/// contains the other.
pub fn paths_overlap(a: &str, b: &str) -> bool {
    let a = a.trim_matches('/');
    let b = b.trim_matches('/');
    if a.is_empty() || b.is_empty() {
        return false;
    }
    a == b
        || b.strip_prefix(a).is_some_and(|r| r.starts_with('/'))
        || a.strip_prefix(b).is_some_and(|r| r.starts_with('/'))
}

/// One other person's claim that overlaps the given paths.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Overlap {
    /// The subject (`track:<name>` or `issue:<n>`).
    pub subject: String,
    /// The holder's handle.
    pub owner: String,
    /// The holder's party.
    pub party: String,
    /// The paths that overlap, as the holder claimed them.
    pub paths: Vec<String>,
}

impl Overlap {
    /// The warning `track context` and `pickup` print.
    pub fn warning(&self) -> String {
        format!(
            "{} held by {}@{} claims {}; coordinate before changing these paths",
            self.subject,
            self.owner,
            self.party,
            self.paths.join(", ")
        )
    }
}

/// Other people's held claims that overlap `paths`. Claims held by
/// `me_owner`@`me_party` are left out.
pub fn overlaps(
    held: &BTreeMap<String, Held>,
    paths: &[String],
    me_owner: &str,
    me_party: &str,
) -> Vec<Overlap> {
    let mut out = vec![];
    for (subject, h) in held {
        for hold in &h.holders {
            if hold.owner == me_owner && hold.party == me_party {
                continue;
            }
            let hit: Vec<String> = hold
                .claim
                .paths
                .iter()
                .filter(|p| paths.iter().any(|m| paths_overlap(p, m)))
                .cloned()
                .collect();
            if !hit.is_empty() {
                out.push(Overlap {
                    subject: subject.clone(),
                    owner: hold.owner.clone(),
                    party: hold.party.clone(),
                    paths: hit,
                });
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(id: &str, ts: &str, owner: &str, party: &str, c: &Claim) -> Event {
        Event {
            v: 2,
            id: id.into(),
            ts: ts.into(),
            level: "info".into(),
            topic: TOPIC.into(),
            msg: claim_event(c),
            ns: "shared/team-acme".into(),
            owner: owner.into(),
            party: party.into(),
            ..Event::default()
        }
    }

    fn take(subject: &str, paths: &[&str]) -> Claim {
        let mut c = Claim::new(subject, Action::Take);
        c.paths = paths.iter().map(|p| (*p).to_owned()).collect();
        c
    }

    #[test]
    fn fold_tracks_takes_releases_and_conflicts() {
        let a = ev(
            "01",
            "2026-12-04T10:00:00Z",
            "admin-a",
            "party-a",
            &take("issue:7", &["crates/abusd"]),
        );
        let b = ev(
            "02",
            "2026-12-04T10:01:00Z",
            "teammate-b",
            "party-b",
            &take("issue:7", &[]),
        );
        let t = ev(
            "03",
            "2026-12-04T10:02:00Z",
            "teammate-b",
            "party-b",
            &take("track:docs", &["docs/"]),
        );
        let r = ev(
            "04",
            "2026-12-04T10:03:00Z",
            "teammate-b",
            "party-b",
            &Claim::new("issue:7", Action::Release),
        );
        let free_text = Event {
            topic: TOPIC.into(),
            msg: "TO track x: claim".into(),
            ts: "2026-12-04T09:00:00Z".into(),
            ..Event::default()
        };
        let both = fold([&b, &a, &free_text]);
        assert!(both["issue:7"].conflict());
        assert_eq!(both["issue:7"].holders[0].owner, "admin-a");
        let after = fold([&a, &b, &t, &r]);
        assert!(!after["issue:7"].conflict());
        assert_eq!(after["issue:7"].holders.len(), 1);
        assert_eq!(after["track:docs"].holders[0].party, "party-b");
        let gone = ev(
            "05",
            "2026-12-04T10:04:00Z",
            "admin-a",
            "party-a",
            &Claim::new("issue:7", Action::Release),
        );
        assert!(!fold([&a, &gone]).contains_key("issue:7"));
    }

    #[test]
    fn overlaps_name_other_peoples_claims_on_the_same_paths() {
        let a = ev(
            "01",
            "2026-12-04T10:00:00Z",
            "admin-a",
            "party-a",
            &take("track:bus", &["crates/abusd", "docs/design.md"]),
        );
        let held = fold([&a]);
        let mine = vec!["crates/abusd/src/main.rs".to_owned()];
        let o = overlaps(&held, &mine, "teammate-b", "party-b");
        assert_eq!(o.len(), 1);
        assert_eq!(o[0].paths, ["crates/abusd"]);
        assert!(o[0].warning().contains("track:bus held by admin-a@party-a"));
        assert_eq!(overlaps(&held, &mine, "admin-a", "party-a"), vec![]);
        assert_eq!(
            overlaps(&held, &["crates/abusd2".to_owned()], "x", "y"),
            vec![]
        );
        assert!(paths_overlap("docs/", "docs/a.md") && !paths_overlap("doc", "docs"));
    }

    #[test]
    fn a_lock_lapses_at_its_expiry() {
        let mut c = take("lock:dev-env", &[]);
        c.title = Some("changing the dev environment".into());
        c.expires = Some("2026-12-04T12:00:00Z".into());
        let a = ev("01", "2026-12-04T10:00:00Z", "admin-a", "party-a", &c);
        let before = crate::time::Timestamp::parse("2026-12-04T11:59:59Z")
            .unwrap()
            .unix;
        let after = crate::time::Timestamp::parse("2026-12-04T12:00:00Z")
            .unwrap()
            .unix;
        assert_eq!(
            fold_at([&a], before)["lock:dev-env"].holders[0].owner,
            "admin-a"
        );
        assert!(!fold_at([&a], after).contains_key("lock:dev-env"));
        assert!(fold([&a]).contains_key("lock:dev-env"));
        let mut bad = c.clone();
        bad.expires = Some("soon".into());
        assert!(bad.problem().is_some());
    }

    #[test]
    fn a_bad_subject_is_not_a_claim() {
        assert!(Claim::new("lock:Dev Env", Action::Take).problem().is_some());
        assert!(Claim::new("lock:dev-env", Action::Take).problem().is_none());
        assert!(Claim::new("issue:x y", Action::Take).problem().is_some());
        assert!(Claim::new("issue:", Action::Take).problem().is_some());
        assert!(
            Claim::new("issue:dev-env.fix_2", Action::Take)
                .problem()
                .is_none()
        );
        assert!(Claim::new("pr:1", Action::Take).problem().is_some());
        assert!(Claim::new("issue:12", Action::Take).problem().is_none());
    }
}
