//! The team data model (design 20, phase T0): the identity fields every
//! track record, bus event, ask, session and audit line carries, ask
//! routing, and the team directory format.
//!
//! Phase T0 defines and carries these; nothing decides on them yet. The
//! team commands (design 20.3) and the code that reads the directory come
//! with the team phases.

use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The team directory format version.
pub const DIRECTORY_SCHEMA_VERSION: u32 = 1;

/// A party name: `^[a-z0-9][a-z0-9._-]{0,62}$`, the bus's rule, because a
/// party is also the first chunk of a machine's certificate name
/// (`<party>.<machine>`).
pub fn valid_party(s: &str) -> bool {
    crate::bus::valid_name(s)
}

/// A person's handle (`owner`): 1 to 64 characters of `A-Z a-z 0-9 . _ -`,
/// not starting with `.` or `-`, and never an email address.
pub fn valid_handle(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && !s.starts_with(['.', '-'])
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// Who an action is for: the person's handle and their party (design 20.1).
/// Both are optional on the wire, so a record written before team mode
/// reads unchanged; serialize it flattened into the record that carries it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Attribution {
    /// The person's handle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    /// The person's party.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub party: Option<String>,
}

impl Attribution {
    /// From possibly empty strings (empty means absent).
    pub fn new(owner: &str, party: &str) -> Self {
        let some = |s: &str| (!s.is_empty()).then(|| s.to_owned());
        Self {
            owner: some(owner),
            party: some(party),
        }
    }

    /// Why the fields are malformed, if they are.
    pub fn problem(&self) -> Option<String> {
        if let Some(o) = &self.owner
            && !valid_handle(o)
        {
            return Some(format!(
                "owner {o:?} is not a handle (letters, digits, '.', '_', '-'; not an email address)"
            ));
        }
        if let Some(p) = &self.party
            && !valid_party(p)
        {
            return Some(format!(
                "party {p:?} must match ^[a-z0-9][a-z0-9._-]{{0,62}}$"
            ));
        }
        None
    }

    /// `owner@party`, `owner`, or empty, for one-line displays.
    pub fn display(&self) -> String {
        match (&self.owner, &self.party) {
            (Some(o), Some(p)) => format!("{o}@{p}"),
            (Some(o), None) => o.clone(),
            (None, Some(p)) => format!("@{p}"),
            (None, None) => String::new(),
        }
    }
}

/// Where an ask goes (design 20.2): the asking session's own person by
/// default, a named person, everyone holding a role, or the whole team.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub enum Route {
    /// The session's own person.
    #[default]
    Own,
    /// `person:<handle>`.
    Person(String),
    /// `role:<name>` (roles come from the team directory).
    Role(String),
    /// `team`.
    Team,
}

impl Route {
    /// Parse `self`, `person:<handle>`, `role:<name>` or `team`.
    pub fn parse(s: &str) -> Result<Self, String> {
        match s {
            "" | "self" => return Ok(Route::Own),
            "team" => return Ok(Route::Team),
            _ => {}
        }
        if let Some(h) = s.strip_prefix("person:") {
            return if valid_handle(h) {
                Ok(Route::Person(h.to_owned()))
            } else {
                Err(format!("route {s:?}: {h:?} is not a handle"))
            };
        }
        if let Some(r) = s.strip_prefix("role:") {
            return if valid_party(r) {
                Ok(Route::Role(r.to_owned()))
            } else {
                Err(format!(
                    "route {s:?}: role names match ^[a-z0-9][a-z0-9._-]{{0,62}}$"
                ))
            };
        }
        Err(format!(
            "route {s:?} is not one of self, person:<handle>, role:<name>, team"
        ))
    }
}

impl fmt::Display for Route {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Route::Own => f.write_str("self"),
            Route::Person(h) => write!(f, "person:{h}"),
            Route::Role(r) => write!(f, "role:{r}"),
            Route::Team => f.write_str("team"),
        }
    }
}

impl Serialize for Route {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for Route {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Route::parse(&s).map_err(serde::de::Error::custom)
    }
}

impl JsonSchema for Route {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Route".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "string",
            "description": "self, person:<handle>, role:<name> or team",
            "pattern": "^(self|team|person:[A-Za-z0-9_][A-Za-z0-9._-]{0,63}|role:[a-z0-9][a-z0-9._-]{0,62})$"
        })
    }
}

/// The signed team directory, `team-directory.v1` (design 20.4). Defined in
/// phase T0 so its format is fixed before launch; no code reads it yet.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TeamDirectory {
    /// Always 1.
    pub schema_version: u32,
    /// The team's name.
    pub team: String,
    /// Handles of the people who may change the directory.
    pub admins: Vec<String>,
    /// Members.
    pub people: Vec<Person>,
    /// Members' machines.
    pub machines: Vec<Machine>,
    /// Shared bus spaces and their member parties.
    pub spaces: Vec<Space>,
}

/// One person in a team directory.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Person {
    /// Handle (`owner` on everything they and their agents write).
    pub handle: String,
    /// Party: their own certificate authority's name.
    pub party: String,
    /// SHA-256 fingerprint of that authority's certificate.
    pub authority_fingerprint: String,
    /// Logins on forges, by forge (`github: alice`).
    #[serde(default)]
    pub forge_logins: std::collections::BTreeMap<String, String>,
    /// Roles used for ask routing and approvals (`reviewer`).
    #[serde(default)]
    pub roles: Vec<String>,
}

/// One machine in a team directory.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Machine {
    /// The owning person's party.
    pub party: String,
    /// The machine's ed25519 key ID (`k_...`).
    pub key_id: String,
    /// The machine's TLS certificate name, `<party>.<machine>`.
    pub certificate_name: String,
    /// Addresses the bus daemon listens on (`tcp/host-a:7447`).
    #[serde(default)]
    pub endpoints: Vec<String>,
}

/// One shared bus space in a team directory.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Space {
    /// The space name (`team-<name>` for the team's own space).
    pub name: String,
    /// Member parties.
    pub parties: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert!(valid_party("acme") && valid_party("a.b-c_1"));
        assert!(!valid_party("Acme") && !valid_party("") && !valid_party("-a"));
        assert!(valid_handle("alice") && valid_handle("Alice.B"));
        assert!(!valid_handle("alice@example.com") && !valid_handle(".x") && !valid_handle(""));
    }

    #[test]
    fn attribution_is_optional_on_the_wire() {
        let a = Attribution::default();
        assert_eq!(serde_json::to_string(&a).unwrap(), "{}");
        let a: Attribution = serde_json::from_str("{}").unwrap();
        assert_eq!(a, Attribution::default());
        let a = Attribution::new("alice", "acme");
        assert_eq!(a.display(), "alice@acme");
        assert_eq!(a.problem(), None);
        assert!(Attribution::new("a@b", "").problem().is_some());
        assert!(Attribution::new("", "Bad").problem().is_some());
    }

    #[test]
    fn routes_round_trip() {
        for s in ["self", "team", "person:alice", "role:reviewer"] {
            let r = Route::parse(s).unwrap();
            assert_eq!(r.to_string(), s);
            let j = serde_json::to_string(&r).unwrap();
            assert_eq!(serde_json::from_str::<Route>(&j).unwrap(), r);
        }
        assert_eq!(Route::parse("").unwrap(), Route::Own);
        assert!(Route::parse("everyone").is_err());
        assert!(Route::parse("person:a@b").is_err());
    }

    #[test]
    fn directory_round_trips_and_refuses_unknown_keys() {
        let d = TeamDirectory {
            schema_version: DIRECTORY_SCHEMA_VERSION,
            team: "acme".into(),
            admins: vec!["alice".into()],
            people: vec![Person {
                handle: "alice".into(),
                party: "acme".into(),
                authority_fingerprint: "sha256:00".into(),
                roles: vec!["reviewer".into()],
                ..Person::default()
            }],
            machines: vec![Machine {
                party: "acme".into(),
                key_id: "k_1".into(),
                certificate_name: "acme.host-a".into(),
                endpoints: vec!["tcp/host-a:7447".into()],
            }],
            spaces: vec![Space {
                name: "team-acme".into(),
                parties: vec!["acme".into()],
            }],
        };
        let j = serde_json::to_string(&d).unwrap();
        assert_eq!(serde_json::from_str::<TeamDirectory>(&j).unwrap(), d);
        let bad = j.replacen("\"team\"", "\"extra\":1,\"team\"", 1);
        assert!(serde_json::from_str::<TeamDirectory>(&bad).is_err());
    }
}
