//! Who holds an issue (design 21.5): the decisions behind `foremain issue
//! take|release|list|check`, kept free of the forge and the clock so every
//! case is a unit test.
//!
//! One issue has one holder. On a forge the holder is the issue's assignee,
//! the person's forge login (an agent's take assigns its person). Without a
//! forge the holder is a claim file on the `foremain/claims` branch
//! ([`ClaimFile`]). A closed issue is released: a pull request that closes it
//! releases the claim with it.

use serde::{Deserialize, Serialize};

/// The branch claim files live on when there is no forge.
pub const CLAIMS_BRANCH: &str = "foremain/claims";

/// A claim idle this long is stale: its holder is nudged, and a takeover
/// can be asked for. `policies.issue_stale_after` changes it.
pub const DEFAULT_STALE_AFTER: &str = "48h";

/// The `policies` key for the stale window.
pub const STALE_POLICY: &str = "issue_stale_after";

/// The `policies` key for what the agent hooks do on an issue held by
/// someone else: `refuse` (default), `warn` or `off`.
pub const CHECK_POLICY: &str = "issue_check";

/// The `policies` key naming the bus namespace claims are posted on
/// (`shared/team-<name>` in a team); `internal` when unset.
pub const NS_POLICY: &str = "issue_bus_ns";

/// What the agent hooks do about an issue held by someone else.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckMode {
    /// Refuse file writes, `git commit` and `git push` on the issue's track.
    Refuse,
    /// Say so in the session, refuse nothing.
    Warn,
    /// Do nothing.
    Off,
}

impl CheckMode {
    /// Parse `policies.issue_check`; anything unknown is the default.
    pub fn parse(s: Option<&str>) -> Self {
        match s.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
            Some("warn") => Self::Warn,
            Some("off" | "false" | "0" | "no") => Self::Off,
            _ => Self::Refuse,
        }
    }
}

/// A reference to an issue: a number on a forge, a name without one.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum IssueRef {
    /// A forge issue number.
    Number(u64),
    /// A plain-git claim name (`login-timeout`).
    Name(String),
}

impl IssueRef {
    /// Parse `42`, `#42`, an issue URL ending in `/issues/42`, or a claim
    /// name of lowercase letters, digits, `.`, `_` and `-`.
    pub fn parse(s: &str) -> Result<Self, String> {
        let t = s.trim().trim_end_matches('/');
        let tail = t
            .rsplit_once("/issues/")
            .map_or(t, |(_, n)| n)
            .trim_start_matches('#');
        if let Ok(n) = tail.parse::<u64>() {
            return if n == 0 {
                Err("issue 0 does not exist".into())
            } else {
                Ok(Self::Number(n))
            };
        }
        if crate::bus::valid_name(t) {
            return Ok(Self::Name(t.to_owned()));
        }
        Err(format!(
            "{s:?} is not an issue: give a number (42, #42, or the issue's URL) or, without a forge, a name of lowercase letters, digits, '.', '_' and '-'"
        ))
    }

    /// The number, on a forge.
    pub fn number(&self) -> Option<u64> {
        match self {
            Self::Number(n) => Some(*n),
            Self::Name(_) => None,
        }
    }

    /// The claim file's stem and the `issue:` cross-reference value.
    pub fn key(&self) -> String {
        match self {
            Self::Number(n) => n.to_string(),
            Self::Name(s) => s.clone(),
        }
    }

    /// The track a take starts by default: `issue-<key>`.
    pub fn track_name(&self) -> String {
        format!("issue-{}", self.key())
    }
}

impl std::fmt::Display for IssueRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Number(n) => write!(f, "#{n}"),
            Self::Name(s) => f.write_str(s),
        }
    }
}

/// Who is acting: the person, and the session when an agent acts for them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Claimant {
    /// The holder identity compared against the issue's: the forge login,
    /// or without a forge the owner handle.
    pub login: String,
    /// The person's handle (`owner`).
    pub owner: String,
    /// The person's party; empty outside team mode.
    pub party: String,
    /// The harness, when an agent acts.
    pub harness: String,
    /// The session id, when an agent acts.
    pub session: String,
}

impl Claimant {
    /// `owner@party (login)`, the person as a teammate reads it.
    pub fn who(&self) -> String {
        let person = crate::team::Attribution::new(&self.owner, &self.party).display();
        match (
            person.is_empty(),
            self.login == self.owner || self.login.is_empty(),
        ) {
            (true, _) => self.login.clone(),
            (false, true) => person,
            (false, false) => format!("{person} ({})", self.login),
        }
    }

    /// The take comment: `taking: <who>, session <harness> <id>, expected <eta>`
    /// (the session part only when an agent acts).
    pub fn taking_comment(&self, eta: &str) -> String {
        let mut s = format!("taking: {}", self.who());
        if !self.session.is_empty() {
            s.push_str(", session ");
            if !self.harness.is_empty() {
                s.push_str(&format!("{} ", self.harness));
            }
            s.push_str(&self.session);
        }
        s.push_str(&format!(", expected {eta}"));
        s
    }

    /// The release comment.
    pub fn release_comment(&self, note: &str) -> String {
        let mut s = format!("released: {}", self.who());
        if !note.trim().is_empty() {
            s.push_str(&format!(": {}", note.trim()));
        }
        s
    }
}

/// A plain-git claim file, `<key>.yaml` on [`CLAIMS_BRANCH`]. The holder
/// is `claim.v1`'s [`Holder`](crate::claim::Holder), flattened, so the file
/// and a claim event name a person the same way. The file adds what a
/// durable record needs and an event does not: when it was taken and last
/// active (for staleness), the harness and track, and `expected` as the
/// person wrote it (claim.v1's `eta` is an RFC 3339 time).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClaimFile {
    /// Always 1.
    pub v: u32,
    /// The claim name.
    pub issue: String,
    /// The holder; `owner` is what [`Claimant::login`] is compared with.
    #[serde(flatten)]
    pub holder: crate::claim::Holder,
    /// The harness, when an agent took it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub harness: String,
    /// The track working on it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub track: String,
    /// Expected done, free form.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub expected: String,
    /// When it was taken (RFC 3339 UTC).
    pub taken_at: String,
    /// Last activity (RFC 3339 UTC); a take by the holder refreshes it.
    pub last_activity_at: String,
}

impl ClaimFile {
    /// A new claim by `c` at `now`.
    pub fn new(key: &str, c: &Claimant, track: &str, expected: &str, now: i64) -> Self {
        let at = crate::time::utc_seconds(now);
        Self {
            v: 1,
            issue: key.to_owned(),
            holder: crate::claim::Holder {
                owner: c.login.clone(),
                party: c.party.clone(),
                session_id: c.session.clone(),
            },
            harness: c.harness.clone(),
            track: track.to_owned(),
            expected: expected.to_owned(),
            taken_at: at.clone(),
            last_activity_at: at,
        }
    }

    /// The file text.
    pub fn to_yaml(&self) -> String {
        serde_norway::to_string(self).unwrap_or_default()
    }

    /// Read a claim file.
    pub fn parse(text: &str) -> Result<Self, String> {
        let c: Self = serde_norway::from_str(text).map_err(|e| e.to_string())?;
        if c.v != 1 {
            return Err(format!("claim version {} is not 1", c.v));
        }
        Ok(c)
    }

    /// What [`decide`] needs.
    pub fn seen(&self) -> Seen {
        Seen {
            open: true,
            holders: vec![self.holder.owner.clone()],
            last_activity: parse_rfc3339(&self.last_activity_at),
        }
    }
}

/// What is known about an issue's holder.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Seen {
    /// The issue is open (a missing claim file is an open, free issue).
    pub open: bool,
    /// Assignee logins, or the claim's owner.
    pub holders: Vec<String>,
    /// Unix seconds of the last activity, when known.
    pub last_activity: Option<i64>,
}

/// Who holds an issue, from the caller's side.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// Nobody holds it.
    Free,
    /// Closed: released (a pull request that closes an issue releases it).
    Closed,
    /// The caller holds it; `others` are further assignees a take removes.
    Mine {
        /// Other assignees.
        others: Vec<String>,
    },
    /// Someone else holds it.
    Held {
        /// Their logins.
        holders: Vec<String>,
        /// Seconds since the last activity, when known.
        idle: Option<i64>,
        /// Idle past the stale window.
        stale: bool,
    },
}

/// Decide who holds an issue for `me` at `now`.
pub fn decide(seen: &Seen, me: &str, now: i64, stale_after: i64) -> Decision {
    if !seen.open {
        return Decision::Closed;
    }
    if seen.holders.is_empty() {
        return Decision::Free;
    }
    if seen.holders.iter().any(|h| h.eq_ignore_ascii_case(me)) {
        return Decision::Mine {
            others: seen
                .holders
                .iter()
                .filter(|h| !h.eq_ignore_ascii_case(me))
                .cloned()
                .collect(),
        };
    }
    let idle = seen.last_activity.map(|t| (now - t).max(0));
    Decision::Held {
        holders: seen.holders.clone(),
        idle,
        stale: idle.is_some_and(|i| i >= stale_after),
    }
}

/// `3d 4h`, `5h 2m`, `12m`, `40s`: an idle time for a message.
pub fn age(secs: i64) -> String {
    let (d, h, m) = (secs / 86_400, secs % 86_400 / 3600, secs % 3600 / 60);
    match (d, h, m) {
        (0, 0, 0) => format!("{secs}s"),
        (0, 0, m) => format!("{m}m"),
        (0, h, m) => format!("{h}h {m}m"),
        (d, h, _) => format!("{d}d {h}h"),
    }
}

/// The refusal for an issue someone else holds (design 15.9): what, why,
/// and the fix with the holder named. `action` is what was refused
/// (`take`, `work on`).
pub fn held_message(
    issue: &IssueRef,
    action: &str,
    holders: &[String],
    idle: Option<i64>,
    stale: bool,
    stale_after: i64,
) -> String {
    let who = holders.join(", ");
    let idle_s = idle.map_or_else(String::new, |i| format!(", idle {}", age(i)));
    let mut s = format!("{action} issue {issue} refused: it is held by {who}{idle_s}\n");
    s.push_str(
        "  why: an issue has one holder, so two people or their agents never do the same work\n",
    );
    if stale {
        s.push_str(&format!(
            "  stale: no activity for longer than {}; {who} has been nudged on the bus\n",
            age(stale_after)
        ));
    }
    s.push_str(&format!(
        "  fix: ask {who} to release it (`foremain issue release {}` on their side), then take it; or pick a free one with `foremain issue list --free`",
        issue.key()
    ));
    s
}

/// Unix seconds of an RFC 3339 time (`2026-12-04T14:48:54Z`,
/// `2026-12-04T15:48:54.123+01:00`).
pub fn parse_rfc3339(s: &str) -> Option<i64> {
    crate::time::Timestamp::parse(s.trim()).map(|t| t.unix)
}

/// The issue a track record names: its `issue` field.
pub fn track_issue(extra: &crate::track::Extra) -> Option<IssueRef> {
    extra
        .iter()
        .find(|(k, _)| k == "issue")
        .and_then(|(_, v)| match v {
            crate::yaml::Node::Str(s) | crate::yaml::Node::Plain(s) => IssueRef::parse(s).ok(),
            _ => None,
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    const H: i64 = 3600;

    fn seen(open: bool, holders: &[&str], last: Option<i64>) -> Seen {
        Seen {
            open,
            holders: holders.iter().map(|s| (*s).to_owned()).collect(),
            last_activity: last,
        }
    }

    #[test]
    fn one_holder_decides() {
        let now = 1_000 * H;
        assert_eq!(
            decide(&seen(true, &[], None), "a", now, 48 * H),
            Decision::Free
        );
        assert_eq!(
            decide(&seen(false, &["b"], None), "a", now, 48 * H),
            Decision::Closed,
            "a closed issue is released, whoever was assigned"
        );
        assert_eq!(
            decide(&seen(true, &["A"], None), "a", now, 48 * H),
            Decision::Mine { others: vec![] },
            "logins compare without case"
        );
        assert_eq!(
            decide(&seen(true, &["a", "b"], None), "a", now, 48 * H),
            Decision::Mine {
                others: vec!["b".into()]
            }
        );
        assert_eq!(
            decide(&seen(true, &["b"], Some(now - 3 * H)), "a", now, 48 * H),
            Decision::Held {
                holders: vec!["b".into()],
                idle: Some(3 * H),
                stale: false
            }
        );
        assert_eq!(
            decide(&seen(true, &["b"], Some(now - 48 * H)), "a", now, 48 * H),
            Decision::Held {
                holders: vec!["b".into()],
                idle: Some(48 * H),
                stale: true
            },
            "idle exactly the window is stale"
        );
        assert!(
            matches!(
                decide(&seen(true, &["b"], None), "a", now, 48 * H),
                Decision::Held { stale: false, .. }
            ),
            "unknown activity is never stale"
        );
    }

    #[test]
    fn issue_refs_parse() {
        assert_eq!(IssueRef::parse("42"), Ok(IssueRef::Number(42)));
        assert_eq!(IssueRef::parse("#42"), Ok(IssueRef::Number(42)));
        assert_eq!(
            IssueRef::parse("https://forge.example.com/o/r/issues/42/"),
            Ok(IssueRef::Number(42))
        );
        assert_eq!(
            IssueRef::parse("login-timeout"),
            Ok(IssueRef::Name("login-timeout".into()))
        );
        assert!(IssueRef::parse("0").is_err());
        assert!(IssueRef::parse("Has Space").is_err());
        assert!(IssueRef::parse("../x").is_err());
        assert_eq!(IssueRef::Number(7).track_name(), "issue-7");
    }

    #[test]
    fn comments_name_the_person_and_the_session() {
        let person = Claimant {
            login: "login-a".into(),
            owner: "teammate-a".into(),
            party: "party-a".into(),
            ..Claimant::default()
        };
        assert_eq!(
            person.taking_comment("Friday"),
            "taking: teammate-a@party-a (login-a), expected Friday"
        );
        let agent = Claimant {
            harness: "codex".into(),
            session: "s-1".into(),
            ..person.clone()
        };
        assert_eq!(
            agent.taking_comment("within 48h"),
            "taking: teammate-a@party-a (login-a), session codex s-1, expected within 48h"
        );
        assert_eq!(
            agent.release_comment(" done elsewhere "),
            "released: teammate-a@party-a (login-a): done elsewhere"
        );
        let plain = Claimant {
            login: "teammate-a".into(),
            owner: "teammate-a".into(),
            ..Claimant::default()
        };
        assert_eq!(plain.who(), "teammate-a");
    }

    #[test]
    fn the_refusal_names_the_holder_and_the_fix() {
        let m = held_message(
            &IssueRef::Number(42),
            "take",
            &["login-a".into()],
            Some(50 * H),
            true,
            48 * H,
        );
        assert!(
            m.starts_with("take issue #42 refused: it is held by login-a, idle 2d 2h"),
            "{m}"
        );
        assert!(m.contains("why: "), "{m}");
        assert!(
            m.contains("stale: no activity for longer than 2d 0h"),
            "{m}"
        );
        assert!(
            m.contains("fix: ask login-a to release it (`foremain issue release 42`"),
            "{m}"
        );
    }

    #[test]
    fn claims_round_trip() {
        let c = Claimant {
            login: "teammate-b".into(),
            owner: "teammate-b".into(),
            party: "party-b".into(),
            harness: "claude-code".into(),
            session: "s".into(),
        };
        let claim = ClaimFile::new(
            "login-timeout",
            &c,
            "issue-login-timeout",
            "Friday",
            1_000 * H,
        );
        let back = ClaimFile::parse(&claim.to_yaml()).unwrap();
        assert_eq!(back, claim);
        assert_eq!(back.seen().last_activity, Some(1_000 * H));
        assert_eq!(back.seen().holders, ["teammate-b"]);
        assert!(
            ClaimFile::parse("v: 2\nissue: x\nowner: y\ntaken_at: a\nlast_activity_at: b\n")
                .is_err()
        );
    }

    #[test]
    fn times_and_ages() {
        assert_eq!(parse_rfc3339("1970-01-01T01:00:00Z"), Some(H));
        assert_eq!(parse_rfc3339("1970-01-01T02:00:00.5+01:00"), Some(H));
        assert_eq!(parse_rfc3339("1970-01-01T00:00:00-01:00"), Some(H));
        assert_eq!(parse_rfc3339("yesterday"), None);
        assert_eq!(age(40), "40s");
        assert_eq!(age(12 * 60), "12m");
        assert_eq!(age(5 * H + 120), "5h 2m");
        assert_eq!(age(3 * 86_400 + 4 * H), "3d 4h");
    }

    #[test]
    fn check_modes() {
        assert_eq!(CheckMode::parse(None), CheckMode::Refuse);
        assert_eq!(CheckMode::parse(Some("warn")), CheckMode::Warn);
        assert_eq!(CheckMode::parse(Some("Off")), CheckMode::Off);
        assert_eq!(CheckMode::parse(Some("refuse")), CheckMode::Refuse);
    }
}
