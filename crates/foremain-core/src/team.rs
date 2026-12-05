//! The team data model (design 20, phase T0): the identity fields every
//! track record, bus event, ask, session and audit line carries, ask
//! routing, and the team directory format.
//!
//! Phase T0 defined the fields. Phase T1 adds what reads the directory:
//! [`TeamDirectory::problems`] checks one, and [`TeamDirectory::view`]
//! works out what one party's bus daemon trusts, links to and carries.

use std::collections::{BTreeMap, BTreeSet};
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

/// The signed team directory, `team-directory.v1` (design 20.4). It reaches
/// a machine through convergence (design 22), which applies it only from a
/// verified commit; `abusd` reads the applied file and reloads it when it
/// changes.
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
    /// The organization whose members alone may join (design 39.9). When
    /// set, `team admit` refuses a person whose login on its forge is not
    /// an active member, and `team check-members` lists those who no
    /// longer are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub organization: Option<Organization>,
    /// How long every member's machine keeps what foremAIn stores (design
    /// 39.10). When set, each member's keeper removes what is older once a
    /// day, and `abusd`'s catch-up asks for nothing older.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retention: Option<Retention>,
}

/// The team's retention period.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Retention {
    /// Days, 1 or more.
    pub days: u32,
}

/// An organization on a forge, which holds the identity: GitHub with its
/// SAML or OIDC single sign-on, or a Forgejo or Gitea whose sign-in is the
/// organization's identity provider.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Organization {
    /// `github`, `forgejo` or `gitea`; also the key of each person's
    /// `forge_logins` that is checked.
    pub forge: String,
    /// The forge's web address, for a Forgejo or Gitea, or a GitHub
    /// Enterprise host; none for github.com.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// The organization's name on that forge.
    pub name: String,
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
    pub forge_logins: BTreeMap<String, String>,
    /// Roles used for ask routing and approvals (`reviewer`).
    #[serde(default)]
    pub roles: Vec<String>,
    /// That authority's certificate (PEM), which teammates' daemons trust
    /// for the team's link session. Its SHA-256 must be
    /// `authority_fingerprint`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authority_certificate: Option<String>,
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
    /// The machine's ed25519 public key (base64), whose key ID is `key_id`:
    /// what teammates' daemons verify this machine's event signatures with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public: Option<String>,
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

/// `sha256:<hex>` of the first certificate in a PEM text (SHA-256 over its
/// DER bytes), the form of `authority_fingerprint`. `None` when the text
/// holds no certificate.
pub fn pem_fingerprint(pem: &str) -> Option<String> {
    use base64::Engine;
    use sha2::{Digest, Sha256};
    let body = pem
        .split("-----BEGIN CERTIFICATE-----")
        .nth(1)?
        .split("-----END CERTIFICATE-----")
        .next()?;
    let b64: String = body.chars().filter(|c| !c.is_whitespace()).collect();
    let der = base64::engine::general_purpose::STANDARD.decode(b64).ok()?;
    let mut out = String::from("sha256:");
    for b in Sha256::digest(&der) {
        out.push_str(&format!("{b:02x}"));
    }
    Some(out)
}

/// What one party's bus daemon takes from a team directory: the team space,
/// its member parties, the machine keys it trusts, and the link session to
/// every other member's machines (design 20.6).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TeamView {
    /// The team's name.
    pub team: String,
    /// The team space, `team-<name>`.
    pub space: String,
    /// Whether the viewing party is a member of the team space. When it is
    /// not (never admitted, or removed), the daemon carries nothing for the
    /// team and every field below is empty.
    pub member: bool,
    /// Parties allowed to sign events in the team space, the viewer's own
    /// included, sorted.
    pub parties: Vec<String>,
    /// Signing keys of every member machine that lists one, by key ID.
    pub trust: BTreeMap<String, crate::bus::TrustEntry>,
    /// Every other member party, by party: what the link session needs.
    pub others: BTreeMap<String, OtherParty>,
    /// Members as `(handle, party)`, sorted by handle.
    pub people: Vec<(String, String)>,
}

/// Another member party, as the link session sees it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OtherParty {
    /// The person's handle.
    pub handle: String,
    /// Their authority's fingerprint, `sha256:<hex>`.
    pub fingerprint: String,
    /// Their authority's certificate (PEM), when the directory carries it.
    pub authority: Option<String>,
    /// Their machines' endpoints, which the link connects to.
    pub endpoints: Vec<String>,
    /// Their machines' certificate names, the only names the link's access
    /// control admits.
    pub subjects: Vec<String>,
}

impl TeamView {
    /// Every other party's endpoints, sorted.
    pub fn connect(&self) -> Vec<String> {
        let mut v: Vec<String> = self
            .others
            .values()
            .flat_map(|o| o.endpoints.iter().cloned())
            .collect();
        v.sort();
        v.dedup();
        v
    }

    /// Every other party's certificate names, sorted.
    pub fn subjects(&self) -> Vec<String> {
        let mut v: Vec<String> = self
            .others
            .values()
            .flat_map(|o| o.subjects.iter().cloned())
            .collect();
        v.sort();
        v
    }

    /// The handle of a member party's person.
    pub fn handle_of(&self, party: &str) -> Option<&str> {
        self.people
            .iter()
            .find(|(_, p)| p == party)
            .map(|(h, _)| h.as_str())
    }
}

impl TeamDirectory {
    /// The team's own bus space, `team-<name>`.
    pub fn space_name(&self) -> String {
        format!("team-{}", self.team)
    }

    /// Everything wrong with this directory, each with what to change. An
    /// empty list means a daemon may apply it.
    pub fn problems(&self) -> Vec<String> {
        let mut out = vec![];
        if self.schema_version != DIRECTORY_SCHEMA_VERSION {
            out.push(format!(
                "schema_version is {}, this version reads {DIRECTORY_SCHEMA_VERSION}",
                self.schema_version
            ));
        }
        if self.retention.is_some_and(|r| r.days == 0) {
            out.push("retention.days is 0; it must be 1 or more".into());
        }
        if !valid_party(&self.space_name()) {
            out.push(format!(
                "team name {:?}: team-<name> must match ^[a-z0-9][a-z0-9._-]{{0,62}}$",
                self.team
            ));
        }
        let mut handles = BTreeSet::new();
        let mut parties = BTreeSet::new();
        for p in &self.people {
            if !valid_handle(&p.handle) {
                out.push(format!("person {:?}: not a handle", p.handle));
            }
            if !valid_party(&p.party) {
                out.push(format!(
                    "person {}: party {:?} must match ^[a-z0-9][a-z0-9._-]{{0,62}}$",
                    p.handle, p.party
                ));
            }
            if !handles.insert(p.handle.as_str()) {
                out.push(format!("handle {} is listed twice", p.handle));
            }
            if !parties.insert(p.party.as_str()) {
                out.push(format!(
                    "party {} is listed for two people; each person has their own party",
                    p.party
                ));
            }
            if !p.authority_fingerprint.starts_with("sha256:") {
                out.push(format!(
                    "person {}: authority_fingerprint must be sha256:<hex>",
                    p.handle
                ));
            }
        }
        for a in &self.admins {
            if !handles.contains(a.as_str()) {
                out.push(format!("admin {a} is not one of the people"));
            }
        }
        let mut kids = BTreeSet::new();
        for m in &self.machines {
            if !parties.contains(m.party.as_str()) {
                out.push(format!(
                    "machine {}: party {} is not one of the people's",
                    m.certificate_name, m.party
                ));
            }
            match m.certificate_name.split_once('.') {
                Some((p, mach)) if p == m.party && !mach.is_empty() && valid_party(mach) => {}
                _ => out.push(format!(
                    "machine {}: certificate_name must be {}.<machine>",
                    m.certificate_name, m.party
                )),
            }
            if !kids.insert(m.key_id.as_str()) {
                out.push(format!("key {} is listed twice", m.key_id));
            }
            if let Some(public) = &m.public {
                match crate::bus::envelope::decode_public(public) {
                    Ok(vk) if crate::bus::key_id(&vk) == m.key_id => {}
                    Ok(_) => out.push(format!(
                        "machine {}: key_id {} is not the ID of its public key",
                        m.certificate_name, m.key_id
                    )),
                    Err(e) => out.push(format!("machine {}: {e}", m.certificate_name)),
                }
            }
        }
        for s in &self.spaces {
            if !valid_party(&s.name) {
                out.push(format!("space {:?}: not a valid space name", s.name));
            }
            for p in &s.parties {
                if !parties.contains(p.as_str()) {
                    out.push(format!(
                        "space {}: party {p} is not one of the people's",
                        s.name
                    ));
                }
            }
        }
        out
    }

    /// What `own_party`'s daemon trusts, links to and carries. The team
    /// space's members are its entry in `spaces`, or every person's party
    /// when `spaces` does not list it.
    pub fn view(&self, own_party: &str) -> TeamView {
        let space = self.space_name();
        let mut parties: Vec<String> = match self.spaces.iter().find(|s| s.name == space) {
            Some(s) => s.parties.clone(),
            None => self.people.iter().map(|p| p.party.clone()).collect(),
        };
        parties.sort();
        parties.dedup();
        let mut v = TeamView {
            team: self.team.clone(),
            space,
            member: parties.iter().any(|p| p == own_party),
            ..TeamView::default()
        };
        if !v.member {
            return v;
        }
        for p in &self.people {
            if !parties.contains(&p.party) {
                continue;
            }
            v.people.push((p.handle.clone(), p.party.clone()));
            if p.party != own_party {
                v.others.insert(
                    p.party.clone(),
                    OtherParty {
                        handle: p.handle.clone(),
                        fingerprint: p.authority_fingerprint.clone(),
                        authority: p.authority_certificate.clone(),
                        ..OtherParty::default()
                    },
                );
            }
        }
        v.people.sort();
        for m in &self.machines {
            if !parties.contains(&m.party) {
                continue;
            }
            if let Some(public) = &m.public {
                let machine = m
                    .certificate_name
                    .strip_prefix(&format!("{}.", m.party))
                    .unwrap_or(&m.certificate_name);
                v.trust.insert(
                    m.key_id.clone(),
                    crate::bus::TrustEntry {
                        party: m.party.clone(),
                        machine: machine.to_owned(),
                        public: public.clone(),
                    },
                );
            }
            if let Some(o) = v.others.get_mut(&m.party) {
                o.endpoints.extend(m.endpoints.iter().cloned());
                o.subjects.push(m.certificate_name.clone());
            }
        }
        v.parties = parties;
        v
    }

    /// The person with a handle.
    pub fn person(&self, handle: &str) -> Option<&Person> {
        self.people.iter().find(|p| p.handle == handle)
    }

    /// The handle of a party's person.
    pub fn handle_of(&self, party: &str) -> Option<&str> {
        self.people
            .iter()
            .find(|p| p.party == party)
            .map(|p| p.handle.as_str())
    }
}

/// An invitation (`team-invite.v1`): what an admin sends a new teammate
/// through any channel. It names the team, the team's desired-state repo
/// and the allowed signers its commits are verified against (design 22.4:
/// the first signer list comes out of band).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Invite {
    /// Always 1.
    pub schema_version: u32,
    /// The team's name.
    pub team: String,
    /// The handle the invite is for.
    pub handle: String,
    /// The team's desired-state repo (URL or path).
    pub state: String,
    /// The allowed-signers file's text at the time of the invite.
    pub signers: String,
}

/// A join request (`team-join.v1`): what the new teammate sends back to
/// an admin. It carries only public material: the person's handle, party,
/// authority certificate and fingerprint, and their machine's key and
/// certificate name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JoinRequest {
    /// Always 1.
    pub schema_version: u32,
    /// The team asked to join.
    pub team: String,
    /// The person.
    pub person: Person,
    /// Their machine.
    pub machine: Machine,
}

impl TeamDirectory {
    /// A new team with its creator as the first person and admin.
    pub fn create(team: &str, admin: Person, machine: Machine) -> TeamDirectory {
        TeamDirectory {
            schema_version: DIRECTORY_SCHEMA_VERSION,
            team: team.to_owned(),
            admins: vec![admin.handle.clone()],
            people: vec![admin],
            machines: vec![machine],
            spaces: vec![],
            organization: None,
            retention: None,
        }
    }

    /// Add the person and machine of a join request. A request for a
    /// handle already in the team adds the machine, when it is that
    /// person's party; a party or key already taken by someone else is
    /// refused. The result must have no problems.
    pub fn admit(&mut self, req: &JoinRequest) -> Result<(), String> {
        if req.team != self.team {
            return Err(format!(
                "the request is to join team {:?}, this directory is team {:?}",
                req.team, self.team
            ));
        }
        let name = req
            .machine
            .certificate_name
            .strip_prefix(&format!("{}.", req.machine.party))
            .unwrap_or_default();
        if !valid_party(name) {
            return Err(format!(
                "the request's machine {:?} has no valid machine name; it must be {}.<machine>",
                req.machine.certificate_name, req.machine.party
            ));
        }
        if req.machine.party != req.person.party {
            return Err(format!(
                "the request's machine is party {}'s, its person is party {}",
                req.machine.party, req.person.party
            ));
        }
        match self.person(&req.person.handle) {
            Some(p) if p.party != req.person.party => {
                return Err(format!(
                    "{} is already in the team as party {}; a person keeps one party",
                    p.handle, p.party
                ));
            }
            Some(_) => {}
            None => {
                if let Some(h) = self.handle_of(&req.person.party) {
                    return Err(format!(
                        "party {} already belongs to {h}; each person has their own party",
                        req.person.party
                    ));
                }
                self.people.push(req.person.clone());
            }
        }
        if self.machines.iter().any(|m| m.key_id == req.machine.key_id) {
            return Err(format!(
                "machine key {} is already listed",
                req.machine.key_id
            ));
        }
        self.machines.push(req.machine.clone());
        for s in &mut self.spaces {
            if s.name == format!("team-{}", self.team) && !s.parties.contains(&req.person.party) {
                s.parties.push(req.person.party.clone());
            }
        }
        let problems = self.problems();
        if problems.is_empty() {
            Ok(())
        } else {
            Err(problems.join("; "))
        }
    }

    /// Remove a person: their entry, their machines, their party from every
    /// space and their admin role. The last admin cannot be removed.
    pub fn remove(&mut self, handle: &str) -> Result<Person, String> {
        let Some(i) = self.people.iter().position(|p| p.handle == handle) else {
            return Err(format!("{handle} is not in team {}", self.team));
        };
        if self.admins == [handle] {
            return Err(format!(
                "{handle} is the team's only admin; make someone else an admin first"
            ));
        }
        let gone = self.people.remove(i);
        self.machines.retain(|m| m.party != gone.party);
        for s in &mut self.spaces {
            s.parties.retain(|p| *p != gone.party);
        }
        self.admins.retain(|a| a != handle);
        Ok(gone)
    }
}

// ---------- allowed signers from the forge ----------

/// The first line of an allowed-signers file `foremain team signers`
/// built (design 39.9). While a state repo's file starts with it, `team
/// admit` and `team remove` keep it in step with the directory.
pub const SIGNERS_HEADER: &str = "# Built by foremain team signers from the SSH signing keys the team directory's people publish on their forge (design 39.9). team admit and team remove keep it current; change the directory, not this file.";

/// Whether an allowed-signers file is one `foremain team signers` built.
pub fn signers_generated(text: &str) -> bool {
    text.starts_with(SIGNERS_HEADER)
}

/// One person's line in a built allowed-signers file: the handle as the
/// principal, valid for git signatures only.
fn signer_line(handle: &str, key: &str) -> String {
    format!("{handle} namespaces=\"git\" {key}\n")
}

/// An allowed-signers file listing each person's published keys, in the
/// order given.
pub fn signers_text(people: &[(String, Vec<String>)]) -> String {
    let mut t = format!("{SIGNERS_HEADER}\n");
    for (handle, keys) in people {
        for k in keys {
            t.push_str(&signer_line(handle, k));
        }
    }
    t
}

/// `text` without `handle`'s lines, then with `keys` for them (none to
/// remove the person).
pub fn signers_with(text: &str, handle: &str, keys: &[String]) -> String {
    let mut t = String::new();
    for l in text
        .lines()
        .filter(|l| l.split_whitespace().next() != Some(handle))
    {
        t.push_str(l);
        t.push('\n');
    }
    for k in keys {
        t.push_str(&signer_line(handle, k));
    }
    t
}

/// Each principal's keys (`<type> <base64>`) in an allowed-signers file.
pub fn signer_keys(text: &str) -> BTreeMap<String, BTreeSet<String>> {
    let mut out: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for l in text.lines().map(str::trim) {
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        let f: Vec<&str> = l.split_whitespace().collect();
        let Some(i) = f.iter().position(|w| {
            w.starts_with("ssh-") || w.starts_with("ecdsa-sha2-") || w.starts_with("sk-")
        }) else {
            continue;
        };
        if let (Some(p), Some(body)) = (f.first(), f.get(i + 1)) {
            out.entry((*p).to_owned())
                .or_default()
                .insert(format!("{} {body}", f[i]));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn built_signers_follow_membership() {
        let k = |n: &str| format!("ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAA{n}");
        let t = signers_text(&[
            ("alice".into(), vec![k("A1"), k("A2")]),
            ("bob".into(), vec![k("B1")]),
        ]);
        assert!(signers_generated(&t));
        assert!(t.contains(&format!("alice namespaces=\"git\" {}\n", k("A1"))));
        crate::converge::parse_allowed_signers(&t).unwrap();
        let without_bob = signers_with(&t, "bob", &[]);
        assert!(!without_bob.contains(&k("B1")));
        assert!(signers_generated(&without_bob));
        let with_carol = signers_with(&without_bob, "carol", &[k("C1")]);
        let keys = signer_keys(&with_carol);
        assert_eq!(keys["alice"].len(), 2);
        assert!(keys["carol"].contains(&k("C1")));
        assert!(!keys.contains_key("bob"));
    }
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
                public: None,
            }],
            spaces: vec![Space {
                name: "team-acme".into(),
                parties: vec!["acme".into()],
            }],
            organization: None,
            retention: None,
        };
        let j = serde_json::to_string(&d).unwrap();
        assert_eq!(serde_json::from_str::<TeamDirectory>(&j).unwrap(), d);
        let bad = j.replacen("\"team\"", "\"extra\":1,\"team\"", 1);
        assert!(serde_json::from_str::<TeamDirectory>(&bad).is_err());
    }

    fn machine(party: &str, name: &str, seed: u8, endpoint: &str) -> Machine {
        let key = ed25519_dalek::SigningKey::from_bytes(&[seed; 32]);
        let (kid, e) = crate::bus::Trust::entry_for(&key, party, name);
        Machine {
            party: party.into(),
            key_id: kid,
            certificate_name: format!("{party}.{name}"),
            endpoints: vec![endpoint.into()],
            public: Some(e.public),
        }
    }

    fn person(handle: &str, party: &str) -> Person {
        Person {
            handle: handle.into(),
            party: party.into(),
            authority_fingerprint: format!("sha256:{party}"),
            authority_certificate: Some(format!("PEM of {party}")),
            ..Person::default()
        }
    }

    fn three() -> TeamDirectory {
        TeamDirectory {
            schema_version: DIRECTORY_SCHEMA_VERSION,
            team: "acme".into(),
            admins: vec!["admin-a".into()],
            people: vec![
                person("admin-a", "party-a"),
                person("teammate-b", "party-b"),
                person("teammate-c", "party-c"),
            ],
            machines: vec![
                machine("party-a", "host-a", 1, "tls/host-a:7448"),
                machine("party-b", "host-b", 2, "tls/host-b:7448"),
                machine("party-c", "host-c", 3, "tls/host-c:7448"),
            ],
            spaces: vec![],
            organization: None,
            retention: None,
        }
    }

    #[test]
    fn a_view_trusts_members_and_links_to_the_others() {
        let d = three();
        assert_eq!(d.problems(), Vec::<String>::new());
        let v = d.view("party-a");
        assert!(v.member);
        assert_eq!(v.space, "team-acme");
        assert_eq!(v.parties, ["party-a", "party-b", "party-c"]);
        assert_eq!(v.trust.len(), 3, "own machines are trusted too");
        assert_eq!(v.connect(), ["tls/host-b:7448", "tls/host-c:7448"]);
        assert_eq!(v.subjects(), ["party-b.host-b", "party-c.host-c"]);
        assert_eq!(v.others.keys().collect::<Vec<_>>(), ["party-b", "party-c"]);
        assert_eq!(
            v.others["party-b"].authority.as_deref(),
            Some("PEM of party-b")
        );
        assert_eq!(d.handle_of("party-b"), Some("teammate-b"));
        assert_eq!(v.handle_of("party-c"), Some("teammate-c"));
    }

    #[test]
    fn a_removed_party_leaves_every_view() {
        let mut d = three();
        d.spaces = vec![Space {
            name: "team-acme".into(),
            parties: vec!["party-a".into(), "party-b".into()],
        }];
        let v = d.view("party-a");
        assert_eq!(v.parties, ["party-a", "party-b"]);
        assert!(v.trust.values().all(|e| e.party != "party-c"));
        assert!(!v.connect().iter().any(|e| e.contains("host-c")));
        let c = d.view("party-c");
        assert!(!c.member);
        assert!(c.trust.is_empty() && c.others.is_empty() && c.parties.is_empty());
    }

    #[test]
    fn admit_and_remove_keep_the_directory_valid() {
        let mut d = TeamDirectory::create(
            "acme",
            person("admin-a", "party-a"),
            machine("party-a", "host-a", 1, "tls/host-a:7448"),
        );
        let req = |h: &str, p: &str, seed: u8| JoinRequest {
            schema_version: 1,
            team: "acme".into(),
            person: person(h, p),
            machine: machine(p, "host-x", seed, "tls/host-x:7448"),
        };
        d.admit(&req("teammate-b", "party-b", 2)).unwrap();
        assert_eq!(d.view("party-a").parties, ["party-a", "party-b"]);
        // A second machine for the same person.
        d.admit(&JoinRequest {
            machine: machine("party-b", "host-y", 3, "tls/host-y:7448"),
            ..req("teammate-b", "party-b", 3)
        })
        .unwrap();
        assert_eq!(d.machines.len(), 3);
        let e = d.admit(&req("teammate-z", "party-b", 4)).unwrap_err();
        assert!(e.contains("already belongs to teammate-b"), "{e}");
        let e = d.admit(&req("teammate-c", "party-c", 2)).unwrap_err();
        assert!(e.contains("already listed"), "{e}");
        let e = d
            .admit(&JoinRequest {
                team: "other".into(),
                ..req("c", "party-c", 5)
            })
            .unwrap_err();
        assert!(e.contains("team \"other\""), "{e}");
        // A join request with no machine name is refused before anything is added.
        let before = d.clone();
        let mut nameless = req("teammate-c", "party-c", 6);
        nameless.machine.certificate_name = "party-c.".into();
        let e = d.admit(&nameless).unwrap_err();
        assert!(e.contains("no valid machine name"), "{e}");
        assert_eq!(d, before);

        let gone = d.remove("teammate-b").unwrap();
        assert_eq!(gone.party, "party-b");
        assert!(d.machines.iter().all(|m| m.party != "party-b"));
        assert_eq!(d.problems(), Vec::<String>::new());
        assert!(d.remove("admin-a").unwrap_err().contains("only admin"));
    }

    #[test]
    fn fingerprint_is_over_the_der_bytes() {
        let pem = "-----BEGIN CERTIFICATE-----\nAAEC\nAw==\n-----END CERTIFICATE-----\n";
        // SHA-256 of the bytes 00 01 02 03.
        assert_eq!(
            pem_fingerprint(pem).as_deref(),
            Some("sha256:054edec1d0211f624fed0cbca9d4f9400b0e491c43742af2c5b0abebf0c990d8")
        );
        assert_eq!(pem_fingerprint("no certificate"), None);
    }

    #[test]
    fn problems_say_what_to_change() {
        let mut d = three();
        d.admins.push("nobody".into());
        d.people.push(person("teammate-b", "party-d"));
        d.machines[1].key_id = "k_0000000000000000".into();
        d.machines[2].certificate_name = "party-a.host-c".into();
        d.spaces = vec![Space {
            name: "team-acme".into(),
            parties: vec!["party-z".into()],
        }];
        let p = d.problems().join("\n");
        for want in [
            "admin nobody is not one of the people",
            "handle teammate-b is listed twice",
            "key_id k_0000000000000000 is not the ID of its public key",
            "certificate_name must be party-c.<machine>",
            "party party-z is not one of the people's",
        ] {
            assert!(p.contains(want), "{want} missing from:\n{p}");
        }
    }
}
