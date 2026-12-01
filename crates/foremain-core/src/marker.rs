//! The repo marker (design 8.2): `.foremain.yaml` (`marker.v2`), and the
//! version 1 marker `.claude/agent-workflow.yaml` that today's tools read,
//! which foremAIn reads until 1.0 and converts with `foremain config migrate`.
//!
//! A marker that does not parse, a path that leaves the repo, or a bus name
//! with characters other than letters, digits, `.`, `_` and `-` is refused,
//! never replaced by defaults: writing records to the wrong directory is
//! worse than stopping. No I/O.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::track_rules::parse_duration;

/// The marker file at the repo root.
pub const MARKER_V2: &str = ".foremain.yaml";
/// The version 1 marker.
pub const MARKER_V1: &str = ".claude/agent-workflow.yaml";

/// Defaults of a version 2 marker (and of a repo with no marker).
pub mod v2_defaults {
    /// Trunk branch.
    pub const TRUNK: &str = "main";
    /// Track records.
    pub const TRACKER_DIR: &str = ".foremain/tracks";
    /// Per-track worktrees.
    pub const WORKTREES_DIR: &str = ".foremain/worktrees";
    /// Seconds `check:` may run.
    pub const CHECK_TIMEOUT: &str = "10m";
}

/// Defaults of a version 1 marker, the layout today's `work` tool uses.
pub mod v1_defaults {
    /// Track records.
    pub const TRACKER_DIR: &str = "docs/project/active-work";
    /// Per-session worktrees.
    pub const WORKTREES_DIR: &str = ".claude/worktrees";
}

/// `.foremain.yaml`, as written (`marker.v2`). Every key but
/// `schema_version` is optional.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MarkerV2 {
    /// Always 2.
    pub schema_version: u32,
    /// The branch work merges into. Default `main`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trunk: Option<String>,
    /// Track records, relative to the repo root. Default `.foremain/tracks`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tracker_dir: Option<String>,
    /// Per-track worktrees, relative to the repo root. Default
    /// `.foremain/worktrees`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktrees_dir: Option<String>,
    /// A named bus shared with sibling repos; unset means one bus per clone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bus: Option<String>,
    /// The command that must pass before an agent ends its turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<String>,
    /// How long `check` may run, as a duration (`10m`). Default `10m`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check_timeout: Option<String>,
    /// Refuse writes and mutating git in the main worktree. Default `true`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub master_readonly: Option<bool>,
    /// Record directories by kind (`adr: docs/adr`), opt-in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub records: Option<BTreeMap<String, String>>,
    /// Commands an autonomous worktree may run without asking. No default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub autonomous_allowlist: Option<Vec<String>>,
    /// Opt-in guards (`container_vm: refuse`, `agent_refs: refuse`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policies: Option<BTreeMap<String, String>>,
    /// Which harness adapters the repo expects.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harnesses: Option<Vec<String>>,
    /// The repo's forge (design 21.3); detected from the remote when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forge: Option<ForgeSetting>,
}

/// The forge kinds a marker may name.
pub const FORGE_KINDS: &[&str] = &["github", "forgejo", "gitea", "gitlab", "none"];

/// The `forge:` key of `.foremain.yaml`. Credentials are never values here:
/// `token_env` names the environment variable a token arrives in (placed
/// there by the person's `secrets` provider, design 14.3).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ForgeSetting {
    /// `github`, `forgejo`, `gitea`, `gitlab` or `none` (plain git).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// The forge's web address (`https://forge.example.com`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// `owner/name` on the forge; read from the remote URL when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    /// The environment variable holding the API token (Forgejo and Gitea).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_env: Option<String>,
}

/// `.claude/agent-workflow.yaml`, as today's tools read it. Unknown keys are
/// ignored, as they are today.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct MarkerV1 {
    /// `1`.
    pub version: Option<serde_norway::Value>,
    /// Track records.
    pub tracker_dir: Option<String>,
    /// Role prompts (roles are not carried into foremAIn).
    pub roles_dir: Option<String>,
    /// Per-session worktrees.
    pub worktrees_dir: Option<String>,
    /// Trunk branch.
    pub trunk: Option<String>,
    /// Named bus.
    pub bus: Option<String>,
    /// Main-worktree guards.
    pub master_readonly: Option<bool>,
    /// `warn` or `revert` for the post-checkout hook.
    pub master_guard: Option<String>,
    /// ADR directory (read as `records.adr_dir`).
    pub adr_dir: Option<String>,
    /// Findings directory (read as `records.findings_dir`).
    pub findings_dir: Option<String>,
    /// The container-VM guard, `on`/`off` (read as `policies.container_vm`).
    pub container_vm_guard: Option<serde_norway::Value>,
    /// The agent-reference guard, `on`/`refuse`/`strict`/`off` (read as
    /// `policies.agent_refs`).
    pub agent_refs: Option<serde_norway::Value>,
}

/// Refuse a `forge:` key that names an unknown kind, a malformed repo, or
/// something other than a variable name as `token_env`.
fn validate_forge(m: &str, v: &ForgeSetting) -> Result<(), MarkerError> {
    if let Some(k) = v.kind.as_deref()
        && !FORGE_KINDS.contains(&k)
    {
        return Err(err(
            m,
            format!("forge.kind {k:?} is not one of {}", FORGE_KINDS.join(", ")),
            "set forge.kind to one of those, or remove it to detect the forge from the remote",
        ));
    }
    if let Some(r) = v.repo.as_deref()
        && r.split('/').filter(|p| !p.is_empty()).count() != 2
    {
        return Err(err(
            m,
            format!("forge.repo {r:?} is not owner/name"),
            "write it as owner/name, or remove it to read it from the remote URL",
        ));
    }
    if let Some(t) = v.token_env.as_deref()
        && (t.is_empty() || !t.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
    {
        return Err(err(
            m,
            format!("forge.token_env {t:?} is not an environment variable name"),
            "name the variable your secrets provider sets (letters, digits and _), never the token itself",
        ));
    }
    Ok(())
}

/// A version 1 scalar as lowercase text (`on` may arrive as a bool).
fn v1_word(v: &serde_norway::Value) -> Option<String> {
    match v {
        serde_norway::Value::String(s) => Some(s.trim().to_ascii_lowercase()),
        serde_norway::Value::Bool(b) => Some(if *b { "on" } else { "off" }.to_owned()),
        serde_norway::Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// The version 1 guard keys as version 2 `policies` entries.
fn v1_policies(raw: &MarkerV1) -> BTreeMap<String, String> {
    let on = |w: &str| matches!(w, "on" | "1" | "true" | "yes" | "refuse");
    let mut p = BTreeMap::new();
    if let Some(w) = raw.container_vm_guard.as_ref().and_then(v1_word) {
        let v = if on(&w) { "refuse" } else { "off" };
        p.insert("container_vm".to_owned(), v.to_owned());
    }
    if let Some(w) = raw.agent_refs.as_ref().and_then(v1_word) {
        let v = match w.as_str() {
            "strict" => "strict",
            w if on(w) => "refuse",
            _ => "off",
        };
        p.insert("agent_refs".to_owned(), v.to_owned());
    }
    p
}

/// Which file the effective configuration came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Source {
    /// `.foremain.yaml`.
    V2,
    /// `.claude/agent-workflow.yaml`.
    V1,
    /// No marker: defaults.
    None,
    /// No marker, but the version 1 tracker directory holds track records:
    /// version 1 defaults, read without writing anything into the repo.
    InferredV1,
}

/// Whether the file names of a version 1 tracker's `tracks/` or
/// `recently_completed/` directory include a track record (`<name>.yaml`;
/// sentinel and hidden files do not count). The caller lists the directory.
pub fn holds_track_records<'a>(names: impl IntoIterator<Item = &'a str>) -> bool {
    names.into_iter().any(|n| {
        n.strip_suffix(".yaml")
            .is_some_and(|stem| !stem.is_empty() && !stem.starts_with(['.', '_']))
    })
}

/// The one line a command prints when it reads a repo as version 1 by
/// inference.
pub const INFERRED_V1_NOTICE: &str = "foremain: no repo marker; reading track records from docs/project/active-work as a version 1 repo. fix: `foremain config migrate` writes .foremain.yaml with these paths (optional)";

/// The configuration foremAIn acts on.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct Effective {
    /// Where it came from.
    pub source: Source,
    /// The marker's path relative to the repo root, when there is one.
    pub marker: Option<String>,
    /// Trunk branch.
    pub trunk: String,
    /// Track records, relative to the repo root.
    pub tracker_dir: String,
    /// Per-track worktrees, relative to the repo root.
    pub worktrees_dir: String,
    /// Named bus, empty for one bus per clone.
    pub bus: String,
    /// The check command, empty for none.
    pub check: String,
    /// The check timeout.
    pub check_timeout: String,
    /// Main-worktree guards.
    pub master_readonly: bool,
    /// Record directories by kind.
    pub records: BTreeMap<String, String>,
    /// Autonomous allow-list.
    pub autonomous_allowlist: Vec<String>,
    /// Opt-in guards.
    pub policies: BTreeMap<String, String>,
    /// Expected harnesses.
    pub harnesses: Vec<String>,
    /// The declared forge; every field empty when the marker names none.
    pub forge: ForgeSetting,
    /// Keys whose value came from the marker (the rest are defaults).
    pub set: Vec<String>,
}

/// A marker that cannot be used, with what to do about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkerError {
    /// The marker's path relative to the repo root.
    pub marker: String,
    /// What is wrong.
    pub what: String,
    /// How to fix it.
    pub fix: String,
}

impl std::fmt::Display for MarkerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}: {}\n  why: foremAIn refuses rather than fall back to defaults, which could write records to the wrong place\n  fix: {}",
            self.marker, self.what, self.fix
        )
    }
}

fn err(marker: &str, what: impl Into<String>, fix: impl Into<String>) -> MarkerError {
    MarkerError {
        marker: marker.to_owned(),
        what: what.into(),
        fix: fix.into(),
    }
}

/// True for a bus name of letters, digits, `.`, `_` and `-`.
pub fn valid_bus_name(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// Normalize a repo-relative directory: no absolute path, no `..` escape;
/// `.` segments and trailing slashes removed.
fn relative_dir(marker: &str, key: &str, raw: &str) -> Result<String, MarkerError> {
    let fix = format!("set {key} to a path inside the repo, relative to its root");
    if raw.starts_with('/') || raw.starts_with('\\') || raw.get(1..3) == Some(":\\") {
        return Err(err(marker, format!("{key} {raw:?} is absolute"), fix));
    }
    let mut parts: Vec<&str> = Vec::new();
    for seg in raw.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                if parts.pop().is_none() {
                    return Err(err(marker, format!("{key} {raw:?} leaves the repo"), fix));
                }
            }
            s => parts.push(s),
        }
    }
    if parts.is_empty() {
        return Err(err(
            marker,
            format!("{key} {raw:?} names the repo root"),
            fix,
        ));
    }
    Ok(parts.join("/"))
}

fn parse_err(marker: &str, e: &serde_norway::Error) -> MarkerError {
    let msg = e.to_string();
    let fix = if msg.contains("duplicate") {
        "a key is defined twice; keep one".to_owned()
    } else if msg.contains("unknown field") {
        format!(
            "remove or correct the key; `foremain config show` lists the keys {MARKER_V2} takes"
        )
    } else {
        format!("correct the YAML in {marker}")
    };
    err(marker, format!("does not parse: {msg}"), fix)
}

impl Effective {
    /// The configuration of a repo with no marker.
    pub fn defaults() -> Self {
        Self {
            source: Source::None,
            marker: None,
            trunk: v2_defaults::TRUNK.into(),
            tracker_dir: v2_defaults::TRACKER_DIR.into(),
            worktrees_dir: v2_defaults::WORKTREES_DIR.into(),
            bus: String::new(),
            check: String::new(),
            check_timeout: v2_defaults::CHECK_TIMEOUT.into(),
            master_readonly: true,
            records: BTreeMap::new(),
            autonomous_allowlist: Vec::new(),
            policies: BTreeMap::new(),
            harnesses: Vec::new(),
            forge: ForgeSetting::default(),
            set: Vec::new(),
        }
    }

    /// Read a `.foremain.yaml`.
    pub fn from_v2(text: &str) -> Result<Self, MarkerError> {
        let m = MARKER_V2;
        let raw: MarkerV2 = serde_norway::from_str(text).map_err(|e| parse_err(m, &e))?;
        match raw.schema_version {
            2 => {}
            0 => {
                return Err(err(
                    m,
                    "schema_version is missing",
                    "add `schema_version: 2` as the first line",
                ));
            }
            v if v > 2 => {
                return Err(err(
                    m,
                    format!("schema_version {v} is newer than this foremAIn reads (2)"),
                    "upgrade foremain",
                ));
            }
            v => {
                return Err(err(
                    m,
                    format!("schema_version {v} is not a .foremain.yaml version"),
                    "set `schema_version: 2`",
                ));
            }
        }
        let mut e = Self::defaults();
        e.source = Source::V2;
        e.marker = Some(m.into());
        let mut set = Vec::new();
        if let Some(v) = raw.trunk.filter(|v| !v.is_empty()) {
            e.trunk = v;
            set.push("trunk");
        }
        if let Some(v) = raw.tracker_dir.filter(|v| !v.is_empty()) {
            e.tracker_dir = relative_dir(m, "tracker_dir", &v)?;
            set.push("tracker_dir");
        }
        if let Some(v) = raw.worktrees_dir.filter(|v| !v.is_empty()) {
            e.worktrees_dir = relative_dir(m, "worktrees_dir", &v)?;
            set.push("worktrees_dir");
        }
        if let Some(v) = raw.bus.filter(|v| !v.is_empty()) {
            if !valid_bus_name(&v) {
                return Err(err(
                    m,
                    format!(
                        "bus name {v:?} has characters other than letters, digits, '.', '_' and '-'"
                    ),
                    "rename the bus",
                ));
            }
            e.bus = v;
            set.push("bus");
        }
        if let Some(v) = raw.check.filter(|v| !v.trim().is_empty()) {
            e.check = v;
            set.push("check");
        }
        if let Some(v) = raw.check_timeout {
            if parse_duration(&v).is_none_or(|s| s <= 0) {
                return Err(err(
                    m,
                    format!("check_timeout {v:?} is not a positive duration"),
                    "write it like 90s, 10m or 1h",
                ));
            }
            e.check_timeout = v;
            set.push("check_timeout");
        }
        if let Some(v) = raw.master_readonly {
            e.master_readonly = v;
            set.push("master_readonly");
        }
        if let Some(v) = raw.records {
            for (kind, dir) in &v {
                relative_dir(m, &format!("records.{kind}"), dir)?;
            }
            e.records = v;
            set.push("records");
        }
        if let Some(v) = raw.autonomous_allowlist {
            e.autonomous_allowlist = v;
            set.push("autonomous_allowlist");
        }
        if let Some(v) = raw.policies {
            e.policies = v;
            set.push("policies");
        }
        if let Some(v) = raw.harnesses {
            e.harnesses = v;
            set.push("harnesses");
        }
        if let Some(v) = raw.forge {
            validate_forge(m, &v)?;
            e.forge = v;
            set.push("forge");
        }
        e.set = set.into_iter().map(str::to_owned).collect();
        Ok(e)
    }

    /// Read a `.foremain.yaml` for a hook. Top-level keys this version does
    /// not know (a newer foremAIn added them) are dropped and returned, and
    /// the keys it knows still apply; strict [`Effective::from_v2`] would
    /// refuse the whole marker, and a hook would fall back to every default,
    /// silently dropping the repo's opt-ins. Anything else that does not
    /// parse is still an error.
    pub fn from_v2_lenient(text: &str) -> Result<(Self, Vec<String>), MarkerError> {
        let strict = match Self::from_v2(text) {
            Ok(e) => return Ok((e, Vec::new())),
            Err(e) => e,
        };
        let Ok(serde_norway::Value::Mapping(mut map)) =
            serde_norway::from_str::<serde_norway::Value>(text)
        else {
            return Err(strict);
        };
        let unknown: Vec<String> = map
            .keys()
            .filter_map(serde_norway::Value::as_str)
            .filter(|k| !V2_KEYS.contains(k))
            .map(str::to_owned)
            .collect();
        if unknown.is_empty() {
            return Err(strict);
        }
        for k in &unknown {
            map.remove(k.as_str());
        }
        let known = serde_norway::to_string(&serde_norway::Value::Mapping(map))
            .map_err(|_| strict.clone())?;
        Self::from_v2(&known).map(|e| (e, unknown))
    }

    /// The configuration of a repo with no marker whose version 1 tracker
    /// directory holds track records ([`holds_track_records`]): the version 1
    /// defaults, with no marker file.
    pub fn inferred_v1() -> Self {
        let mut e = Self::from_v1("").unwrap_or_else(|_| Self::defaults());
        e.source = Source::InferredV1;
        e.marker = None;
        e
    }

    /// Read a `.claude/agent-workflow.yaml`, with the defaults today's
    /// tools use for the keys it leaves out.
    pub fn from_v1(text: &str) -> Result<Self, MarkerError> {
        let m = MARKER_V1;
        let raw: MarkerV1 = serde_norway::from_str::<Option<MarkerV1>>(text)
            .map_err(|e| parse_err(m, &e))?
            .unwrap_or_default();
        let policies = v1_policies(&raw);
        let mut e = Self::defaults();
        e.source = Source::V1;
        e.marker = Some(m.into());
        e.tracker_dir = v1_defaults::TRACKER_DIR.into();
        e.worktrees_dir = v1_defaults::WORKTREES_DIR.into();
        let mut set = Vec::new();
        if let Some(v) = raw.tracker_dir.filter(|v| !v.is_empty()) {
            e.tracker_dir = relative_dir(m, "tracker_dir", &v)?;
            set.push("tracker_dir");
        }
        if let Some(v) = raw.roles_dir.filter(|v| !v.is_empty()) {
            relative_dir(m, "roles_dir", &v)?;
        }
        if let Some(v) = raw.worktrees_dir.filter(|v| !v.is_empty()) {
            e.worktrees_dir = relative_dir(m, "worktrees_dir", &v)?;
            set.push("worktrees_dir");
        }
        if let Some(v) = raw.trunk.filter(|v| !v.is_empty()) {
            e.trunk = v;
            set.push("trunk");
        }
        if let Some(v) = raw.bus.filter(|v| !v.is_empty()) {
            if !valid_bus_name(&v) {
                return Err(err(
                    m,
                    format!(
                        "bus name {v:?} has characters other than letters, digits, '.', '_' and '-'"
                    ),
                    "rename the bus",
                ));
            }
            e.bus = v;
            set.push("bus");
        }
        if let Some(v) = raw.master_readonly {
            e.master_readonly = v;
            set.push("master_readonly");
        }
        for (key, raw_dir) in [
            ("adr_dir", &raw.adr_dir),
            ("findings_dir", &raw.findings_dir),
        ] {
            if let Some(v) = raw_dir.as_deref().filter(|v| !v.is_empty()) {
                let dir = relative_dir(m, key, v)?;
                e.records.insert(key.to_owned(), dir);
            }
        }
        if !e.records.is_empty() {
            set.push("records");
        }
        e.policies = policies;
        if !e.policies.is_empty() {
            set.push("policies");
        }
        e.set = set.into_iter().map(str::to_owned).collect();
        Ok(e)
    }

    /// The value of one key, as `config get` prints it: scalars as text,
    /// lists one item per line, maps as `key: value` lines. `None` for an
    /// unknown key.
    pub fn get(&self, key: &str) -> Option<String> {
        let lines = |v: &[String]| v.join("\n");
        let pairs = |m: &BTreeMap<String, String>| {
            m.iter()
                .map(|(k, v)| format!("{k}: {v}"))
                .collect::<Vec<_>>()
                .join("\n")
        };
        Some(match key {
            "trunk" => self.trunk.clone(),
            "tracker_dir" => self.tracker_dir.clone(),
            "worktrees_dir" => self.worktrees_dir.clone(),
            "bus" => self.bus.clone(),
            "check" => self.check.clone(),
            "check_timeout" => self.check_timeout.clone(),
            "master_readonly" => self.master_readonly.to_string(),
            "records" => pairs(&self.records),
            "autonomous_allowlist" => lines(&self.autonomous_allowlist),
            "policies" => pairs(&self.policies),
            "harnesses" => lines(&self.harnesses),
            "forge" => {
                let f = &self.forge;
                [
                    ("kind", &f.kind),
                    ("url", &f.url),
                    ("repo", &f.repo),
                    ("token_env", &f.token_env),
                ]
                .iter()
                .filter_map(|(k, v)| v.as_ref().map(|v| format!("{k}: {v}")))
                .collect::<Vec<_>>()
                .join("\n")
            }
            "forge.kind" => self.forge.kind.clone().unwrap_or_default(),
            "forge.url" => self.forge.url.clone().unwrap_or_default(),
            "forge.repo" => self.forge.repo.clone().unwrap_or_default(),
            "forge.token_env" => self.forge.token_env.clone().unwrap_or_default(),
            "marker" => self.marker.clone().unwrap_or_default(),
            "schema_version" => match self.source {
                Source::V1 | Source::InferredV1 => "1".into(),
                _ => "2".into(),
            },
            _ => {
                if let Some(kind) = key.strip_prefix("records.") {
                    return self.records.get(kind).cloned();
                }
                if let Some(p) = key.strip_prefix("policies.") {
                    return self.policies.get(p).cloned();
                }
                return None;
            }
        })
    }
}

/// The top-level keys of `.foremain.yaml` (`marker.v2`) this version reads.
pub const V2_KEYS: &[&str] = &[
    "schema_version",
    "trunk",
    "tracker_dir",
    "worktrees_dir",
    "bus",
    "check",
    "check_timeout",
    "master_readonly",
    "records",
    "autonomous_allowlist",
    "policies",
    "harnesses",
    "forge",
];

/// The keys `config get` answers.
pub const KEYS: &[&str] = &[
    "trunk",
    "tracker_dir",
    "worktrees_dir",
    "bus",
    "check",
    "check_timeout",
    "master_readonly",
    "records",
    "autonomous_allowlist",
    "policies",
    "harnesses",
    "forge",
    "marker",
    "schema_version",
];

/// The result of converting a version 1 marker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Migration {
    /// The `.foremain.yaml` text.
    pub text: String,
    /// Version 1 keys not carried over, each with the reason.
    pub dropped: Vec<String>,
}

/// Convert a version 1 marker to `.foremain.yaml` text. Paths are written
/// out even when they were version 1 defaults, because version 2 defaults
/// differ: the records stay exactly where they are.
pub fn migrate(v1_text: &str) -> Result<Migration, MarkerError> {
    let e = Effective::from_v1(v1_text)?;
    let raw: MarkerV1 = serde_norway::from_str::<Option<MarkerV1>>(v1_text)
        .map_err(|er| parse_err(MARKER_V1, &er))?
        .unwrap_or_default();
    let mut dropped = Vec::new();
    if raw.roles_dir.is_some() {
        dropped.push(
            "roles_dir: role prompts are not part of foremAIn (`work role` was dropped)".to_owned(),
        );
    }
    if let Some(g) = &raw.master_guard {
        dropped.push(format!(
            "master_guard: {g}: foremAIn's post-checkout hook only warns; hooks never change the working tree"
        ));
    }
    let mut text = String::from(
        "# foremAIn repo marker; see `foremain config show` for every key and its default.\n",
    );
    text.push_str("schema_version: 2\n");
    text.push_str(&format!("trunk: {}\n", yaml_scalar(&e.trunk)));
    text.push_str(&format!("tracker_dir: {}\n", yaml_scalar(&e.tracker_dir)));
    text.push_str(&format!(
        "worktrees_dir: {}\n",
        yaml_scalar(&e.worktrees_dir)
    ));
    if !e.bus.is_empty() {
        text.push_str(&format!("bus: {}\n", yaml_scalar(&e.bus)));
    }
    text.push_str(&format!("master_readonly: {}\n", e.master_readonly));
    if !e.records.is_empty() {
        text.push_str("records:\n");
        for (kind, dir) in &e.records {
            text.push_str(&format!("  {kind}: {}\n", yaml_scalar(dir)));
        }
    }
    if !e.policies.is_empty() {
        text.push_str("policies:\n");
        for (name, value) in &e.policies {
            text.push_str(&format!("  {name}: {}\n", yaml_scalar(value)));
        }
    }
    Ok(Migration { text, dropped })
}

/// A string as a YAML scalar, quoted only when it must be.
pub fn yaml_scalar(s: &str) -> String {
    let doc = crate::yaml::to_string(&crate::yaml::Node::Map(vec![(
        crate::yaml::Node::str("k"),
        crate::yaml::Node::str(s),
    )]));
    doc.trim_end_matches('\n')
        .strip_prefix("k: ")
        .unwrap_or(s)
        .to_owned()
}

/// Inputs to the `.foremain.yaml` that `foremain adopt` writes.
#[derive(Debug, Clone, Default)]
pub struct AdoptOptions {
    /// Trunk (detected from `origin/HEAD` by the caller), default `main`.
    pub trunk: Option<String>,
    /// Named bus.
    pub bus: Option<String>,
    /// Main-worktree guards on.
    pub master_readonly: bool,
}

/// The `.foremain.yaml` that `foremain adopt` writes.
pub fn adopt_marker(o: &AdoptOptions) -> String {
    let mut text = String::from(
        "# foremAIn repo marker; see `foremain config show` for every key and its default.\n",
    );
    text.push_str("schema_version: 2\n");
    text.push_str(&format!(
        "trunk: {}\n",
        yaml_scalar(o.trunk.as_deref().unwrap_or(v2_defaults::TRUNK))
    ));
    text.push_str(&format!("tracker_dir: {}\n", v2_defaults::TRACKER_DIR));
    text.push_str(&format!("worktrees_dir: {}\n", v2_defaults::WORKTREES_DIR));
    if let Some(b) = &o.bus {
        text.push_str(&format!("bus: {}\n", yaml_scalar(b)));
    }
    text.push_str(&format!("master_readonly: {}\n", o.master_readonly));
    text
}

/// The lines `foremain adopt` adds to `.gitignore` (or `.git/info/exclude`
/// with `--local`): runtime state foremAIn writes inside a repo.
pub fn ignore_lines(e: &Effective) -> Vec<String> {
    vec![format!("{}/", e.worktrees_dir)]
}

#[cfg(test)]
mod tests {
    #[test]
    fn v2_keys_match_the_model() {
        let schema = serde_json::to_value(schemars::schema_for!(MarkerV2)).unwrap();
        let mut props: Vec<&str> = schema["properties"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        props.sort_unstable();
        let mut keys = V2_KEYS.to_vec();
        keys.sort_unstable();
        assert_eq!(props, keys);
    }

    #[test]
    fn hooks_read_a_newer_marker_leniently() {
        let text = "schema_version: 2\nmaster_readonly: false\npolicies:\n  container_vm: refuse\nfuture_key: 1\nanother: {a: b}\n";
        assert!(Effective::from_v2(text).is_err(), "strict refuses");
        let (e, ignored) = Effective::from_v2_lenient(text).unwrap();
        assert!(!e.master_readonly);
        assert_eq!(
            e.policies.get("container_vm").map(String::as_str),
            Some("refuse")
        );
        assert_eq!(ignored, ["future_key", "another"]);
        // Errors in known keys, a newer version and duplicate keys still refuse.
        assert!(
            Effective::from_v2_lenient("schema_version: 2\nmaster_readonly: maybe\nx: 1\n")
                .is_err()
        );
        assert!(Effective::from_v2_lenient("schema_version: 3\nx: 1\n").is_err());
        assert!(Effective::from_v2_lenient("schema_version: 2\ntrunk: a\ntrunk: b\n").is_err());
        // A marker that parses strictly ignores nothing.
        let (_, ignored) = Effective::from_v2_lenient("schema_version: 2\n").unwrap();
        assert_eq!(ignored, Vec::<String>::new());
    }

    use super::*;

    #[test]
    fn a_v1_tracker_with_records_is_inferred() {
        assert!(holds_track_records(["_schema_version", "parser.yaml"]));
        assert!(!holds_track_records([
            "_schema_version",
            ".x.yaml",
            "notes.md"
        ]));
        assert!(!holds_track_records(std::iter::empty()));
        let e = Effective::inferred_v1();
        assert_eq!(e.source, Source::InferredV1);
        assert_eq!(e.tracker_dir, v1_defaults::TRACKER_DIR);
        assert_eq!(e.worktrees_dir, v1_defaults::WORKTREES_DIR);
        assert_eq!(e.marker, None);
        assert_eq!(e.get("schema_version").as_deref(), Some("1"));
    }

    #[test]
    fn no_marker_means_v2_defaults() {
        let e = Effective::defaults();
        assert_eq!(e.tracker_dir, ".foremain/tracks");
        assert_eq!(e.trunk, "main");
        assert!(e.master_readonly);
    }

    #[test]
    fn v1_defaults_are_todays_layout() {
        let e = Effective::from_v1("version: 1\n").unwrap();
        assert_eq!(e.tracker_dir, "docs/project/active-work");
        assert_eq!(e.worktrees_dir, ".claude/worktrees");
        assert_eq!(e.source, Source::V1);
        assert!(Effective::from_v1("").is_ok());
        let e = Effective::from_v1(
            "version: 1\ntracker_dir: .agents/tracks\nroles_dir: .agents/roles\nworktrees_dir: wt\ntrunk: trunk\nunknown_key: kept-quiet\n",
        )
        .unwrap();
        assert_eq!(
            (
                e.tracker_dir.as_str(),
                e.worktrees_dir.as_str(),
                e.trunk.as_str()
            ),
            (".agents/tracks", "wt", "trunk")
        );
    }

    #[test]
    fn escaping_paths_and_bad_bus_names_are_refused() {
        for body in [
            "tracker_dir: ../outside\n",
            "roles_dir: /etc\n",
            "bus: has space\n",
            "bus: a/b\n",
            "tracker_dir: [unclosed\n",
            "tracker_dir: a/../..\n",
        ] {
            assert!(Effective::from_v1(body).is_err(), "v1 {body:?}");
        }
        for body in [
            "schema_version: 2\ntracker_dir: ../outside\n",
            "schema_version: 2\nworktrees_dir: /abs\n",
            "schema_version: 2\nbus: has space\n",
            "schema_version: 2\ncheck_timeout: soon\n",
            "schema_version: 2\nrecords: {adr: ../x}\n",
            "schema_version: 2\ntrunk: a\ntrunk: b\n",
            "schema_version: 2\ntypo_key: 1\n",
            "schema_version: 3\n",
            "trunk: main\n",
        ] {
            let e = Effective::from_v2(body).unwrap_err();
            assert!(!e.fix.is_empty(), "{body:?}");
        }
    }

    #[test]
    fn v2_reads_every_key() {
        let e = Effective::from_v2(
            "schema_version: 2\ntrunk: develop\ntracker_dir: ./tracks/\nbus: team-x\ncheck: cargo test\ncheck_timeout: 20m\nmaster_readonly: false\nrecords: {adr: docs/adr}\npolicies: {agent_refs: refuse}\nharnesses: [claude-code, codex]\nautonomous_allowlist: [cargo test]\n",
        )
        .unwrap();
        assert_eq!(e.tracker_dir, "tracks");
        assert_eq!(e.get("records.adr").as_deref(), Some("docs/adr"));
        assert_eq!(e.get("harnesses").as_deref(), Some("claude-code\ncodex"));
        assert_eq!(e.get("master_readonly").as_deref(), Some("false"));
        assert_eq!(e.get("nope"), None);
        assert!(e.set.contains(&"check".to_owned()));
    }

    #[test]
    fn migration_keeps_records_where_they_are() {
        let m = migrate("version: 1\nroles_dir: ops/roles\nbus: team-x\nmaster_guard: revert\nmaster_readonly: true\n").unwrap();
        assert_eq!(
            m.text,
            "# foremAIn repo marker; see `foremain config show` for every key and its default.\nschema_version: 2\ntrunk: main\ntracker_dir: docs/project/active-work\nworktrees_dir: .claude/worktrees\nbus: team-x\nmaster_readonly: true\n"
        );
        assert_eq!(m.dropped.len(), 2);
        let e = Effective::from_v2(&m.text).unwrap();
        let v1 = Effective::from_v1("version: 1\nbus: team-x\n").unwrap();
        assert_eq!(
            (e.tracker_dir, e.worktrees_dir, e.bus, e.trunk),
            (v1.tracker_dir, v1.worktrees_dir, v1.bus, v1.trunk)
        );
    }

    #[test]
    fn v1_record_dirs_are_read_as_records_and_migrated() {
        let v1 = "version: 1\nadr_dir: decisions\nfindings_dir: ./notes/f/\n";
        let e = Effective::from_v1(v1).unwrap();
        assert_eq!(e.get("records.adr_dir").as_deref(), Some("decisions"));
        assert_eq!(e.get("records.findings_dir").as_deref(), Some("notes/f"));
        assert!(e.set.contains(&"records".to_owned()));
        assert!(Effective::from_v1("adr_dir: ../out\n").is_err());
        assert_eq!(
            Effective::from_v1("version: 1\n")
                .unwrap()
                .get("records.adr_dir"),
            None
        );
        let m = migrate(v1).unwrap();
        assert!(
            m.text
                .ends_with("records:\n  adr_dir: decisions\n  findings_dir: notes/f\n"),
            "{}",
            m.text
        );
        let v2 = Effective::from_v2(&m.text).unwrap();
        assert_eq!(v2.records, e.records);
    }

    #[test]
    fn adopt_marker_parses_back() {
        let text = adopt_marker(&AdoptOptions {
            trunk: Some("trunk".into()),
            bus: Some("b".into()),
            master_readonly: true,
        });
        let e = Effective::from_v2(&text).unwrap();
        assert_eq!((e.trunk.as_str(), e.bus.as_str()), ("trunk", "b"));
        assert_eq!(ignore_lines(&e), vec![".foremain/worktrees/".to_owned()]);
        assert_eq!(yaml_scalar("yes"), "\"yes\"");
    }

    #[test]
    fn v1_guard_keys_map_to_policies_and_migrate() {
        let e =
            Effective::from_v1("version: 1\ncontainer_vm_guard: on\nagent_refs: strict\n").unwrap();
        assert_eq!(e.get("policies.container_vm").as_deref(), Some("refuse"));
        assert_eq!(e.get("policies.agent_refs").as_deref(), Some("strict"));
        assert!(e.set.iter().any(|k| k == "policies"));
        let e = Effective::from_v1("container_vm_guard: true\nagent_refs: refuse\n").unwrap();
        assert_eq!(e.get("policies.container_vm").as_deref(), Some("refuse"));
        assert_eq!(e.get("policies.agent_refs").as_deref(), Some("refuse"));
        let e = Effective::from_v1("container_vm_guard: off\nagent_refs: off\n").unwrap();
        assert_eq!(e.get("policies.container_vm").as_deref(), Some("off"));
        assert_eq!(e.get("policies.agent_refs").as_deref(), Some("off"));
        let m = migrate("version: 1\ncontainer_vm_guard: on\n").unwrap();
        assert!(
            m.text.contains("policies:\n  container_vm: refuse\n"),
            "{}",
            m.text
        );
        // The migrated text loads as version 2 with the same policy.
        let v2 = Effective::from_v2(&m.text).unwrap();
        assert_eq!(v2.get("policies.container_vm").as_deref(), Some("refuse"));
    }
    #[test]
    fn forge_key_is_read_and_checked() {
        let e = Effective::from_v2(
            "schema_version: 2\nforge: {kind: forgejo, url: https://forge.example.com, repo: team/app, token_env: TEAM_FORGE_TOKEN}\n",
        )
        .unwrap();
        assert_eq!(e.forge.kind.as_deref(), Some("forgejo"));
        assert_eq!(e.get("forge.repo").as_deref(), Some("team/app"));
        assert!(
            e.get("forge")
                .unwrap()
                .contains("token_env: TEAM_FORGE_TOKEN")
        );
        assert!(e.set.contains(&"forge".to_owned()));
        for (bad, says) in [
            ("{kind: svn}", "forge.kind"),
            ("{repo: justone}", "owner/name"),
            ("{token_env: \"ghp abc\"}", "never the token itself"),
            ("{kind: github, password: x}", "unknown field"),
        ] {
            let err =
                Effective::from_v2(&format!("schema_version: 2\nforge: {bad}\n")).unwrap_err();
            assert!(
                format!("{} {}", err.what, err.fix).contains(says),
                "{bad}: {err:?}"
            );
        }
    }
}
