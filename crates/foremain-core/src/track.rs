//! Track records: the model and its canonical serializer (design 12).
//!
//! One record per piece of work, one file per record, keyed by file stem:
//! `<tracker_dir>/tracks/<name>.yaml` while the work is active and
//! `<tracker_dir>/recently_completed/<name>.yaml` once released.
//!
//! The rules this module keeps:
//! - **Byte-identical with today's `work` tool.** A record foremAIn writes is
//!   the bytes `work` writes for the same record ([`crate::yaml`]).
//! - **Unknown fields are kept**, after the known ones, in the order they were
//!   read. (`work` drops them; that is a deliberate change.)
//! - **Keyed by file stem.** A record whose `name` is missing or differs from
//!   its file name is reported by [`check_key`], never written under another
//!   name and never deleted.
//! - **Duplicate keys are rejected** at parse time, anywhere in the record.
//!
//! Parsing uses `serde_norway`, the maintained fork of `serde_yaml`. It was
//! chosen in phase 1 by the two tests the design names: it rejects duplicate
//! keys (`parser_rejects_duplicate_keys`), and with this module's serializer
//! an unchanged record round-trips byte for byte
//! (`unchanged_records_round_trip_byte_for_byte` over the corpus generated
//! from `work`'s own encoder). Its own emitter is not used: it indents
//! sequences and quotes strings differently from `work`.
//!
//! No I/O: bytes in, bytes out.

use schemars::JsonSchema;
use serde::Deserialize;

use crate::time::Timestamp;
use crate::yaml::{self, Node};

/// The `_schema_version` sentinel `work` keeps in the tracker directory.
pub const TRACKER_LAYOUT_VERSION: u32 = 2;

/// Directory of active records under the tracker directory.
pub const ACTIVE_DIR: &str = "tracks";
/// Directory of released records under the tracker directory.
pub const COMPLETED_DIR: &str = "recently_completed";

/// Fields a record does not know, in the order they were read.
pub type Extra = Vec<(String, Node)>;

/// One commit swept into a track or a release.
#[derive(Debug, Clone, Default, PartialEq, JsonSchema)]
#[schemars(default)]
pub struct SweepEntry {
    /// The commit.
    pub commit: String,
    /// Free-form annotation.
    pub annotation: String,
    /// Direction of the sweep.
    pub direction: String,
    /// A note.
    pub note: String,
    /// Unknown fields, kept.
    #[schemars(skip)]
    pub extra: Extra,
}

/// One done-when item of a track and the evidence that it is met (design
/// 15.10). `track release` refuses while any item has no evidence.
#[derive(Debug, Clone, Default, PartialEq, Eq, JsonSchema)]
pub struct DoneWhen {
    /// What must be true for the track to be done.
    pub item: String,
    /// The evidence: `ran: <command> -> <output>`, `test: <name>`,
    /// `read: <path>:<line>` or `` code: <path>:<line> `<quote>` <what it does> ``.
    /// Empty until the item is met.
    #[serde(default)]
    pub evidence: String,
}

/// An active track: `<tracker_dir>/tracks/<name>.yaml` (`track-record.v2`:
/// version 1 plus `party` and `paths`, both omitted when empty, so a version
/// 1 record reads and writes back byte for byte).
/// Readers accept any field missing but `name`; writers always write
/// `name`, `owner`, `picked_up_at`, `last_activity_at` and `status`.
#[derive(Debug, Clone, Default, PartialEq, JsonSchema)]
#[schemars(default, transform = require_name)]
pub struct Track {
    /// The track's name; equals the file stem.
    pub name: String,
    /// Who holds the track (a handle, never an email address).
    pub owner: String,
    /// When the track was picked up (RFC 3339).
    #[schemars(with = "String")]
    pub picked_up_at: Timestamp,
    /// Last recorded activity (RFC 3339).
    #[schemars(with = "String")]
    pub last_activity_at: Timestamp,
    /// Paths or areas the track covers.
    pub scope: Vec<String>,
    /// `active`, `review`, `blocked:<reason>`, ...
    pub status: String,
    /// Expected time to finish, free form.
    pub eta: String,
    /// Notes.
    pub notes: String,
    /// Related tracks, PRs or documents.
    pub cross_refs: Vec<String>,
    /// Cluster the track belonged to (kept; clusters are no longer managed).
    pub cluster: String,
    /// Commits swept into the track.
    pub commits_swept: Vec<SweepEntry>,
    /// `worktree` or `master`.
    pub mode: String,
    /// Worktree path relative to the main worktree, or `<master>`.
    pub worktree_path: String,
    /// Branch the work is on.
    pub branch: String,
    /// Host the work happens on.
    pub host: String,
    /// The owner's party (design 20.1); empty outside team mode. Record v2.
    pub party: String,
    /// Paths the track claims, for overlap checks between people (design
    /// 20.2). Record v2.
    pub paths: Vec<String>,
    /// What must be true for the track to be done, each with its evidence.
    /// Record v2; omitted when empty.
    pub done_when: Vec<DoneWhen>,
    /// Unknown fields, kept.
    #[schemars(skip)]
    pub extra: Extra,
}

/// A released track: `<tracker_dir>/recently_completed/<name>.yaml`.
/// Readers accept any field missing but `name`; writers always write
/// `name`, `owner`, `picked_up_at` and `released_at`.
#[derive(Debug, Clone, Default, PartialEq, JsonSchema)]
#[schemars(default, transform = require_name)]
pub struct Completed {
    /// The track's name; equals the file stem.
    pub name: String,
    /// Who held the track.
    pub owner: String,
    /// When the track was picked up (RFC 3339).
    #[schemars(with = "String")]
    pub picked_up_at: Timestamp,
    /// When it was released (RFC 3339).
    #[schemars(with = "String")]
    pub released_at: Timestamp,
    /// The commit that finished it.
    pub final_commit: String,
    /// The commits that finished it, when there were several.
    pub final_commits: Vec<String>,
    /// Notes, including any `--allow-unmerged` record.
    pub notes: String,
    /// Plain-English goal, work and result, written for a cold reader.
    pub summary: String,
    /// Cluster the track belonged to.
    pub cluster: String,
    /// Commits swept into the release.
    pub commits_swept: Vec<SweepEntry>,
    /// The owner's party (design 20.1); empty outside team mode. Record v2.
    pub party: String,
    /// The done-when items and their evidence, as released. Record v2;
    /// omitted when empty.
    pub done_when: Vec<DoneWhen>,
    /// Unknown fields, kept.
    #[schemars(skip)]
    pub extra: Extra,
}

/// Schema transform: a record file must have `name`; every other field may
/// be missing.
fn require_name(schema: &mut schemars::Schema) {
    schema.insert("required".to_owned(), serde_json::json!(["name"]));
}

/// Why a record file could not be turned into a record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    /// The parser's message, verbatim.
    pub message: String,
}

impl ParseError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    /// True when the cause is a key defined twice.
    pub fn is_duplicate_key(&self) -> bool {
        self.message.contains("duplicate")
    }
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// A record whose `name` does not match its file name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyError {
    /// The record has no `name`.
    Missing {
        /// The file stem, which is what `name` should be.
        stem: String,
    },
    /// The record's `name` differs from its file stem.
    Mismatch {
        /// The record's `name`.
        name: String,
        /// The file stem.
        stem: String,
    },
}

impl std::fmt::Display for KeyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            KeyError::Missing { stem } => write!(
                f,
                "record has no name (expected {stem:?}, the file name); add `name: {stem}`"
            ),
            KeyError::Mismatch { name, stem } => write!(
                f,
                "record name {name:?} does not match its file name {stem:?}; make them agree (edit the name or rename the file)"
            ),
        }
    }
}

/// Check that a record's `name` equals the stem of the file it was read from.
pub fn check_key(name: &str, stem: &str) -> Result<(), KeyError> {
    if name == stem {
        Ok(())
    } else if name.is_empty() {
        Err(KeyError::Missing {
            stem: stem.to_owned(),
        })
    } else {
        Err(KeyError::Mismatch {
            name: name.to_owned(),
            stem: stem.to_owned(),
        })
    }
}

/// Why a name cannot be a record file name.
pub fn invalid_name(name: &str) -> Option<&'static str> {
    if name.is_empty() {
        Some("the name is empty")
    } else if name == "." || name == ".." {
        Some("the name is a path component")
    } else if name.contains(['/', '\\', '\0']) {
        Some("the name contains a path separator or NUL")
    } else if name.starts_with('_') || name.starts_with('.') {
        Some("names starting with `_` or `.` are reserved for tracker metadata")
    } else {
        None
    }
}

// ---------------------------------------------------------------- parsing

/// Raw known fields as text: `serde_norway` hands a `String` field the
/// scalar's own text (`12345678` stays `12345678`, `540e1234` is not a
/// float), as `work`'s reader does.
#[derive(Deserialize, Default)]
#[serde(default)]
struct SweepRaw {
    commit: Option<String>,
    annotation: Option<String>,
    direction: Option<String>,
    note: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct TrackRaw {
    name: Option<String>,
    owner: Option<String>,
    picked_up_at: Option<String>,
    last_activity_at: Option<String>,
    scope: Option<Vec<Option<String>>>,
    status: Option<String>,
    eta: Option<String>,
    notes: Option<String>,
    cross_refs: Option<Vec<Option<String>>>,
    cluster: Option<String>,
    commits_swept: Option<Vec<Option<SweepRaw>>>,
    mode: Option<String>,
    worktree_path: Option<String>,
    branch: Option<String>,
    host: Option<String>,
    party: Option<String>,
    paths: Option<Vec<Option<String>>>,
    done_when: Option<Vec<Option<DoneRaw>>>,
}

/// A done-when item as written: a bare string (no evidence yet), or a
/// mapping with `item` and `evidence`.
#[derive(Deserialize)]
#[serde(untagged)]
enum DoneRaw {
    Bare(String),
    Full(DoneMap),
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct DoneMap {
    item: Option<String>,
    evidence: Option<String>,
}

fn done_items(raw: Option<Vec<Option<DoneRaw>>>) -> Vec<DoneWhen> {
    raw.unwrap_or_default()
        .into_iter()
        .flatten()
        .map(|d| match d {
            DoneRaw::Bare(item) => DoneWhen {
                item,
                evidence: String::new(),
            },
            DoneRaw::Full(m) => DoneWhen {
                item: m.item.unwrap_or_default(),
                evidence: m.evidence.unwrap_or_default(),
            },
        })
        .collect()
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct CompletedRaw {
    name: Option<String>,
    owner: Option<String>,
    picked_up_at: Option<String>,
    released_at: Option<String>,
    final_commit: Option<String>,
    final_commits: Option<Vec<Option<String>>>,
    notes: Option<String>,
    summary: Option<String>,
    cluster: Option<String>,
    commits_swept: Option<Vec<Option<SweepRaw>>>,
    party: Option<String>,
    done_when: Option<Vec<Option<DoneRaw>>>,
}

const SWEEP_FIELDS: &[&str] = &["commit", "annotation", "direction", "note"];
const TRACK_FIELDS: &[&str] = &[
    "name",
    "owner",
    "picked_up_at",
    "last_activity_at",
    "scope",
    "status",
    "eta",
    "notes",
    "cross_refs",
    "cluster",
    "commits_swept",
    "mode",
    "worktree_path",
    "branch",
    "host",
    "party",
    "paths",
    "done_when",
];
const COMPLETED_FIELDS: &[&str] = &[
    "name",
    "owner",
    "picked_up_at",
    "released_at",
    "final_commit",
    "final_commits",
    "notes",
    "summary",
    "cluster",
    "commits_swept",
    "party",
    "done_when",
];

/// A YAML value as read for keeping: mappings in order with duplicate keys
/// refused, numbers of any size kept as text, tags refused.
#[derive(Debug, Clone, PartialEq)]
enum Loose {
    Null,
    Bool(bool),
    Num(String),
    Str(String),
    Seq(Vec<Loose>),
    Map(Vec<(Loose, Loose)>),
}

impl<'de> Deserialize<'de> for Loose {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_any(LooseVisitor)
    }
}

struct LooseVisitor;

impl<'de> serde::de::Visitor<'de> for LooseVisitor {
    type Value = Loose;

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("any YAML value")
    }
    fn visit_bool<E>(self, v: bool) -> Result<Loose, E> {
        Ok(Loose::Bool(v))
    }
    fn visit_i64<E>(self, v: i64) -> Result<Loose, E> {
        Ok(Loose::Num(v.to_string()))
    }
    fn visit_u64<E>(self, v: u64) -> Result<Loose, E> {
        Ok(Loose::Num(v.to_string()))
    }
    fn visit_i128<E>(self, v: i128) -> Result<Loose, E> {
        Ok(Loose::Num(v.to_string()))
    }
    fn visit_u128<E>(self, v: u128) -> Result<Loose, E> {
        Ok(Loose::Num(v.to_string()))
    }
    fn visit_f64<E>(self, v: f64) -> Result<Loose, E> {
        Ok(Loose::Num(serde_norway::Number::from(v).to_string()))
    }
    fn visit_str<E>(self, v: &str) -> Result<Loose, E> {
        Ok(Loose::Str(v.to_owned()))
    }
    fn visit_string<E>(self, v: String) -> Result<Loose, E> {
        Ok(Loose::Str(v))
    }
    fn visit_unit<E>(self) -> Result<Loose, E> {
        Ok(Loose::Null)
    }
    fn visit_none<E>(self) -> Result<Loose, E> {
        Ok(Loose::Null)
    }
    fn visit_some<D: serde::Deserializer<'de>>(self, d: D) -> Result<Loose, D::Error> {
        Loose::deserialize(d)
    }
    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut a: A) -> Result<Loose, A::Error> {
        let mut out = Vec::new();
        while let Some(v) = a.next_element()? {
            out.push(v);
        }
        Ok(Loose::Seq(out))
    }
    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut a: A) -> Result<Loose, A::Error> {
        let mut out: Vec<(Loose, Loose)> = Vec::new();
        while let Some(k) = a.next_key::<Loose>()? {
            if out.iter().any(|(seen, _)| *seen == k) {
                return Err(serde::de::Error::custom(format!(
                    "duplicate entry with key {}",
                    k.describe()
                )));
            }
            let v = a.next_value()?;
            out.push((k, v));
        }
        Ok(Loose::Map(out))
    }
    fn visit_enum<A: serde::de::EnumAccess<'de>>(self, _: A) -> Result<Loose, A::Error> {
        Err(serde::de::Error::custom(
            "tagged values (`!tag`) are not supported in track records",
        ))
    }
}

impl Loose {
    fn scalar_text(&self) -> Option<String> {
        match self {
            Loose::Null => Some("null".to_owned()),
            Loose::Bool(b) => Some(b.to_string()),
            Loose::Num(n) | Loose::Str(n) => Some(n.clone()),
            Loose::Seq(_) | Loose::Map(_) => None,
        }
    }

    fn describe(&self) -> String {
        self.scalar_text()
            .map_or_else(|| "(a collection)".to_owned(), |t| format!("{t:?}"))
    }

    /// The value as a node to write back.
    fn to_node(&self, key: &str) -> Result<Node, ParseError> {
        Ok(match self {
            Loose::Str(s) => Node::Str(s.clone()),
            Loose::Seq(items) => Node::Seq(
                items
                    .iter()
                    .map(|i| i.to_node(key))
                    .collect::<Result<_, _>>()?,
            ),
            Loose::Map(m) => Node::Map(
                m.iter()
                    .map(|(k, v)| {
                        if matches!(k, Loose::Str(s) if s == "<<") {
                            return Err(ParseError::new(format!(
                                "field {key:?}: merge keys (`<<`) are not supported in track records"
                            )));
                        }
                        Ok((k.to_node(key)?, v.to_node(key)?))
                    })
                    .collect::<Result<_, _>>()?,
            ),
            other => Node::Plain(other.scalar_text().unwrap_or_default()),
        })
    }
}

/// The document as an ordered mapping of string keys; duplicate keys anywhere
/// are refused.
fn top_mapping(bytes: &[u8]) -> Result<Vec<(String, Loose)>, ParseError> {
    let v: Loose = serde_norway::from_slice(bytes).map_err(|e| ParseError::new(e.to_string()))?;
    match v {
        Loose::Null => Ok(Vec::new()),
        Loose::Map(m) => m
            .into_iter()
            .map(|(k, v)| match k {
                Loose::Str(s) => Ok((s, v)),
                other => Err(ParseError::new(format!(
                    "top-level key {} is not a string",
                    other.describe()
                ))),
            })
            .collect(),
        _ => Err(ParseError::new("the top level is not a mapping")),
    }
}

fn extras(top: &[(String, Loose)], known: &[&str]) -> Result<Extra, ParseError> {
    top.iter()
        .filter(|(k, _)| !known.contains(&k.as_str()))
        .map(|(k, v)| {
            if k == "<<" {
                return Err(ParseError::new(
                    "merge keys (`<<`) are not supported in track records",
                ));
            }
            Ok((k.clone(), v.to_node(k)?))
        })
        .collect()
}

/// Check a record of a kind foremAIn does not model (queued items, clusters,
/// file claims, decisions written by older tools): it must be a mapping
/// without duplicate keys and, when `keyed` and it has a `name`, the name
/// must equal its file stem.
pub fn check_other_record(bytes: &[u8], stem: &str, keyed: bool) -> Result<(), String> {
    let top = top_mapping(bytes).map_err(|e| e.message)?;
    if keyed && let Some(Loose::Str(name)) = lookup(&top, "name") {
        check_key(name, stem).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn time_field(field: &str, raw: Option<String>) -> Result<Timestamp, ParseError> {
    match raw {
        None => Ok(Timestamp::ZERO),
        Some(s) => Timestamp::parse(&s).ok_or_else(|| {
            ParseError::new(format!(
                "{field}: {s:?} is not a timestamp (expected RFC 3339, for example 2026-05-21T13:00:00Z)"
            ))
        }),
    }
}

/// A list of strings; null items are dropped, as `work`'s reader drops them.
fn list(raw: Option<Vec<Option<String>>>) -> Vec<String> {
    raw.unwrap_or_default().into_iter().flatten().collect()
}

fn sweeps(
    raw: Option<Vec<Option<SweepRaw>>>,
    value: Option<&Loose>,
) -> Result<Vec<SweepEntry>, ParseError> {
    let items: Vec<&Loose> = match value {
        Some(Loose::Seq(s)) => s.iter().collect(),
        _ => Vec::new(),
    };
    let mut out = Vec::new();
    for (i, entry) in raw.unwrap_or_default().into_iter().enumerate() {
        let Some(e) = entry else { continue };
        let extra = match items.get(i) {
            Some(Loose::Map(m)) => {
                let pairs: Vec<(String, Loose)> = m
                    .iter()
                    .filter_map(|(k, v)| match k {
                        Loose::Str(s) => Some((s.clone(), v.clone())),
                        _ => None,
                    })
                    .collect();
                extras(&pairs, SWEEP_FIELDS)?
            }
            _ => Vec::new(),
        };
        out.push(SweepEntry {
            commit: e.commit.unwrap_or_default(),
            annotation: e.annotation.unwrap_or_default(),
            direction: e.direction.unwrap_or_default(),
            note: e.note.unwrap_or_default(),
            extra,
        });
    }
    Ok(out)
}

fn lookup<'a>(top: &'a [(String, Loose)], key: &str) -> Option<&'a Loose> {
    top.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

impl Track {
    /// Parse a record file's bytes. Duplicate keys, type errors and values
    /// that are not timestamps in time fields are errors.
    pub fn parse(bytes: &[u8]) -> Result<Self, ParseError> {
        let top = top_mapping(bytes)?;
        let raw: TrackRaw = if top.is_empty() {
            TrackRaw::default()
        } else {
            serde_norway::from_slice(bytes).map_err(|e| ParseError::new(e.to_string()))?
        };
        Ok(Self {
            name: raw.name.unwrap_or_default(),
            owner: raw.owner.unwrap_or_default(),
            picked_up_at: time_field("picked_up_at", raw.picked_up_at)?,
            last_activity_at: time_field("last_activity_at", raw.last_activity_at)?,
            scope: list(raw.scope),
            status: raw.status.unwrap_or_default(),
            eta: raw.eta.unwrap_or_default(),
            notes: raw.notes.unwrap_or_default(),
            cross_refs: list(raw.cross_refs),
            cluster: raw.cluster.unwrap_or_default(),
            commits_swept: sweeps(raw.commits_swept, lookup(&top, "commits_swept"))?,
            mode: raw.mode.unwrap_or_default(),
            worktree_path: raw.worktree_path.unwrap_or_default(),
            branch: raw.branch.unwrap_or_default(),
            host: raw.host.unwrap_or_default(),
            party: raw.party.unwrap_or_default(),
            paths: list(raw.paths),
            done_when: done_items(raw.done_when),
            extra: extras(&top, TRACK_FIELDS)?,
        })
    }

    /// The record as a YAML node, fields in canonical order.
    pub fn to_node(&self) -> Node {
        let mut m = Fields::default();
        m.req("name", &self.name);
        m.req("owner", &self.owner);
        m.time("picked_up_at", self.picked_up_at);
        m.time("last_activity_at", self.last_activity_at);
        m.list("scope", &self.scope);
        m.req("status", &self.status);
        m.opt("eta", &self.eta);
        m.opt("notes", &self.notes);
        m.list("cross_refs", &self.cross_refs);
        m.opt("cluster", &self.cluster);
        m.sweeps(&self.commits_swept);
        m.opt("mode", &self.mode);
        m.opt("worktree_path", &self.worktree_path);
        m.opt("branch", &self.branch);
        m.opt("host", &self.host);
        m.opt("party", &self.party);
        m.list("paths", &self.paths);
        m.done_when(&self.done_when);
        m.extra(&self.extra);
        Node::Map(m.0)
    }

    /// The canonical bytes of the record.
    pub fn to_yaml(&self) -> String {
        yaml::to_string(&self.to_node())
    }
}

impl Completed {
    /// Parse a record file's bytes. See [`Track::parse`].
    pub fn parse(bytes: &[u8]) -> Result<Self, ParseError> {
        let top = top_mapping(bytes)?;
        let raw: CompletedRaw = if top.is_empty() {
            CompletedRaw::default()
        } else {
            serde_norway::from_slice(bytes).map_err(|e| ParseError::new(e.to_string()))?
        };
        Ok(Self {
            name: raw.name.unwrap_or_default(),
            owner: raw.owner.unwrap_or_default(),
            picked_up_at: time_field("picked_up_at", raw.picked_up_at)?,
            released_at: time_field("released_at", raw.released_at)?,
            final_commit: raw.final_commit.unwrap_or_default(),
            final_commits: list(raw.final_commits),
            notes: raw.notes.unwrap_or_default(),
            summary: raw.summary.unwrap_or_default(),
            cluster: raw.cluster.unwrap_or_default(),
            commits_swept: sweeps(raw.commits_swept, lookup(&top, "commits_swept"))?,
            party: raw.party.unwrap_or_default(),
            done_when: done_items(raw.done_when),
            extra: extras(&top, COMPLETED_FIELDS)?,
        })
    }

    /// The record as a YAML node, fields in canonical order.
    pub fn to_node(&self) -> Node {
        let mut m = Fields::default();
        m.req("name", &self.name);
        m.req("owner", &self.owner);
        m.time("picked_up_at", self.picked_up_at);
        m.time("released_at", self.released_at);
        m.opt("final_commit", &self.final_commit);
        m.list("final_commits", &self.final_commits);
        m.opt("notes", &self.notes);
        m.opt("summary", &self.summary);
        m.opt("cluster", &self.cluster);
        m.sweeps(&self.commits_swept);
        m.opt("party", &self.party);
        m.done_when(&self.done_when);
        m.extra(&self.extra);
        Node::Map(m.0)
    }

    /// The canonical bytes of the record.
    pub fn to_yaml(&self) -> String {
        yaml::to_string(&self.to_node())
    }
}

/// Builds a record mapping with the omit-when-empty rules of `work`'s
/// structs: required fields always, optional ones only when set.
#[derive(Default)]
struct Fields(Vec<(Node, Node)>);

impl Fields {
    fn req(&mut self, k: &str, v: &str) {
        self.0.push((Node::str(k), Node::str(v)));
    }
    fn opt(&mut self, k: &str, v: &str) {
        if !v.is_empty() {
            self.req(k, v);
        }
    }
    fn time(&mut self, k: &str, t: Timestamp) {
        self.0.push((Node::str(k), Node::Plain(t.to_string())));
    }
    fn list(&mut self, k: &str, v: &[String]) {
        if !v.is_empty() {
            self.0.push((
                Node::str(k),
                Node::Seq(v.iter().map(|s| Node::str(s.as_str())).collect()),
            ));
        }
    }
    fn sweeps(&mut self, v: &[SweepEntry]) {
        if v.is_empty() {
            return;
        }
        let items = v
            .iter()
            .map(|e| {
                let mut f = Fields::default();
                f.req("commit", &e.commit);
                f.opt("annotation", &e.annotation);
                f.opt("direction", &e.direction);
                f.opt("note", &e.note);
                f.extra(&e.extra);
                Node::Map(f.0)
            })
            .collect();
        self.0.push((Node::str("commits_swept"), Node::Seq(items)));
    }
    fn done_when(&mut self, v: &[DoneWhen]) {
        if v.is_empty() {
            return;
        }
        let items = v
            .iter()
            .map(|d| {
                let mut f = Fields::default();
                f.req("item", &d.item);
                f.opt("evidence", &d.evidence);
                Node::Map(f.0)
            })
            .collect();
        self.0.push((Node::str("done_when"), Node::Seq(items)));
    }
    fn extra(&mut self, extra: &Extra) {
        for (k, v) in extra {
            self.0.push((Node::str(k.as_str()), v.clone()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DUP: &str = "name: budget\nowner: someone\nstatus: active\nnotes: first\nmode: master\nnotes: 'HANDOFF: second'\n";

    #[test]
    fn done_when_reads_bare_and_full_items_and_round_trips() {
        let text = "name: k\nowner: a\npicked_up_at: 2026-05-21T13:00:00Z\nlast_activity_at: 2026-05-21T13:00:00Z\nstatus: active\ndone_when:\n  - item: tests pass\n    evidence: 'test: verify::knob'\n  - docs updated\n";
        let t = Track::parse(text.as_bytes()).unwrap();
        assert_eq!(t.done_when.len(), 2);
        assert_eq!(t.done_when[0].evidence, "test: verify::knob");
        assert_eq!(
            (
                t.done_when[1].item.as_str(),
                t.done_when[1].evidence.as_str()
            ),
            ("docs updated", "")
        );
        let again = Track::parse(t.to_yaml().as_bytes()).unwrap();
        assert_eq!(again, t);
        assert!(
            !t.to_yaml().contains("evidence: ''"),
            "a bare item writes no evidence"
        );
        let none = "name: k\nstatus: active\n";
        assert!(
            !Track::parse(none.as_bytes())
                .unwrap()
                .to_yaml()
                .contains("done_when")
        );
        assert!(
            Track::parse(b"name: k\ndone_when:\n  - item: a\n    proof: b\n").is_err(),
            "unknown keys in an item are refused"
        );
    }

    #[test]
    fn parser_rejects_duplicate_keys() {
        let e = Track::parse(DUP.as_bytes()).unwrap_err();
        assert!(e.is_duplicate_key(), "{e}");
        assert!(e.message.contains("notes"), "{e}");
        let nested = "name: n\ncommits_swept:\n  - commit: a\n    commit: b\n";
        assert!(
            Track::parse(nested.as_bytes())
                .unwrap_err()
                .is_duplicate_key()
        );
        let nested_extra = "name: n\nbaseline:\n  result: pass\n  result: fail\n";
        assert!(
            Track::parse(nested_extra.as_bytes())
                .unwrap_err()
                .is_duplicate_key()
        );
    }

    #[test]
    fn unknown_fields_are_kept_after_known_ones() {
        let src = "harness: codex\nname: k\nbaseline:\n  result: pass\n  commit: 540e1234\nowner: alice\nstatus: active\npicked_up_at: 2026-05-21T13:00:00Z\nlast_activity_at: 2026-05-21T13:00:00Z\n";
        let t = Track::parse(src.as_bytes()).unwrap();
        assert_eq!(
            t.to_yaml(),
            "name: k\nowner: alice\npicked_up_at: 2026-05-21T13:00:00Z\nlast_activity_at: 2026-05-21T13:00:00Z\nstatus: active\nharness: codex\nbaseline:\n  result: pass\n  commit: 540e1234\n"
        );
        let again = Track::parse(t.to_yaml().as_bytes()).unwrap();
        assert_eq!(again, t);
    }

    #[test]
    fn unknown_tags_and_merge_keys_are_refused_not_dropped() {
        assert!(Track::parse(b"name: t\nx: !custom 1\n").is_err());
        assert!(Track::parse(b"name: t\nx:\n  <<: {a: 1}\n").is_err());
    }

    #[test]
    fn key_check_names_both_cases() {
        assert_eq!(check_key("a", "a"), Ok(()));
        let missing = check_key("", "handwritten").unwrap_err().to_string();
        assert!(missing.contains("no name") && missing.contains("handwritten"));
        let mismatch = check_key("original", "copy-of-original")
            .unwrap_err()
            .to_string();
        assert!(mismatch.contains("does not match") && mismatch.contains("copy-of-original"));
    }

    #[test]
    fn names_that_cannot_be_files_are_refused() {
        for bad in ["", ".", "..", "a/b", "a\\b", "_schema_version", ".hidden"] {
            assert!(invalid_name(bad).is_some(), "{bad:?}");
        }
        for good in ["demo", "track-1.2", "a_b"] {
            assert_eq!(invalid_name(good), None, "{good:?}");
        }
    }

    #[test]
    fn v2_party_and_paths_round_trip_and_v1_records_are_unchanged() {
        let v1 = "name: k\nowner: alice\npicked_up_at: 2026-05-21T13:00:00Z\nlast_activity_at: 2026-05-21T13:00:00Z\nstatus: active\n";
        let t = Track::parse(v1.as_bytes()).unwrap();
        assert_eq!((t.party.as_str(), t.paths.len()), ("", 0));
        assert_eq!(t.to_yaml(), v1);
        let v2 = "name: k\nowner: alice\npicked_up_at: 2026-05-21T13:00:00Z\nlast_activity_at: 2026-05-21T13:00:00Z\nstatus: active\nparty: acme\npaths:\n  - crates/a\n  - docs/b.md\n";
        let t = Track::parse(v2.as_bytes()).unwrap();
        assert_eq!(t.party, "acme");
        assert_eq!(t.paths, vec!["crates/a".to_owned(), "docs/b.md".to_owned()]);
        assert_eq!(t.to_yaml(), v2);
        assert!(t.extra.is_empty(), "typed, not kept as unknown");
        let done = "name: k\nowner: alice\npicked_up_at: 2026-05-21T13:00:00Z\nreleased_at: 2026-05-22T13:00:00Z\nparty: acme\n";
        let c = Completed::parse(done.as_bytes()).unwrap();
        assert_eq!(c.party, "acme");
        assert_eq!(c.to_yaml(), done);
    }
}
