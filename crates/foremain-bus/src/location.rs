//! Which bus a repository uses, the machine configuration, and the version 1
//! per-clone files.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Result, anyhow, bail};
use foremain_core::bus::valid_bus;
use foremain_core::bus::valid_name;
use sha2::{Digest, Sha256};

use crate::env::Env;

/// The untracked file in a main worktree that declares a bus.
pub const BUS_FILE: &str = ".agent-bus.yaml";
/// foremAIn's repo marker; its `bus:` key declares a bus too.
pub const REPO_MARKER: &str = ".foremain.yaml";
/// The version 1 repo marker, read by the version 1 delivery hook.
pub const LEGACY_MARKER: &str = ".claude/agent-workflow.yaml";
/// The Claude Code settings files under `.claude/` that can wire the version 1 hook.
pub const V1_SETTINGS: [&str; 2] = ["settings.json", "settings.local.json"]; // no-personal: allow (file names)
/// The version 1 delivery hook a clone can wire in its own settings.
pub const V1_HOOK_SCRIPT: &str = "session-bus-tail.sh";

/// Where a bus name came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// `--bus`, `FOREMAIN_BUS` or `AGENT_BUS`.
    Explicit,
    /// `bus:` in `.foremain.yaml` or `.agent-bus.yaml`.
    Declared,
    /// `bus:` in `.claude/agent-workflow.yaml` only.
    LegacyMarker,
    /// Nothing named one: the hash of the main worktree path.
    PathHash,
}

impl Source {
    /// Whether the repository opted in: delivery speaks only then.
    pub fn declared(self) -> bool {
        matches!(self, Source::Explicit | Source::Declared)
    }
}

const NAME_RULE: &str = "^[A-Za-z0-9._-]+$";
const GIT_TIMEOUT: Duration = Duration::from_secs(10);

/// Reads a top-level scalar from a flat `key: value` file: the first
/// matching line wins, a trailing ` #` comment is removed, and one pair of
/// quotes is removed. The same rules as today's Go `ReadFlatKey` and the
/// version 1 hook.
pub fn read_flat_key(path: &Path, key: &str) -> Option<String> {
    let text = fs::read_to_string(path).ok()?;
    let prefix = format!("{key}:");
    let line = text.lines().find(|l| l.starts_with(&prefix))?;
    let mut v = line[prefix.len()..].trim().to_string();
    if let Some(i) = v.find(" #").or_else(|| v.find("\t#")) {
        v.truncate(i);
    }
    let v = v.trim();
    let v = v
        .strip_prefix('"')
        .or_else(|| v.strip_prefix('\''))
        .unwrap_or(v);
    let v = v
        .strip_suffix('"')
        .or_else(|| v.strip_suffix('\''))
        .unwrap_or(v);
    Some(v.trim().to_string())
}

fn parse_bool(s: &str, def: bool) -> bool {
    match s.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => true,
        "0" | "false" | "no" | "off" => false,
        _ => def,
    }
}

/// Machine configuration: `config.yaml` in the bus configuration directory,
/// then the environment.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Config {
    /// This computer's party, required for shared namespaces.
    pub party: String,
    /// This computer's name.
    pub machine: String,
    /// Version 1 file layout: the internal file is
    /// `~/.claude/state/session-bus-<bus>.jsonl`. Off unless asked for.
    pub legacy: bool,
}

/// Load `config.yaml` (`party`, `machine`, `legacy`) and apply
/// `FOREMAIN_BUS_PARTY`/`AGENT_BUS_PARTY` and
/// `FOREMAIN_BUS_LEGACY`/`AGENT_BUS_LEGACY`.
pub fn load_config(env: &Env) -> Result<Config> {
    let p = env.config_dir()?.join("config.yaml");
    let mut c = Config::default();
    if p.exists() {
        c.party = read_flat_key(&p, "party").unwrap_or_default();
        c.machine = read_flat_key(&p, "machine").unwrap_or_default();
        c.legacy = read_flat_key(&p, "legacy").is_some_and(|v| parse_bool(&v, false));
    }
    if let Some(v) = env.first(&["FOREMAIN_BUS_PARTY", "AGENT_BUS_PARTY"]) {
        c.party = v.into();
    }
    if let Some(v) = env.first(&["FOREMAIN_BUS_LEGACY", "AGENT_BUS_LEGACY"]) {
        c.legacy = parse_bool(v, false);
    }
    if !c.party.is_empty() && !valid_name(&c.party) {
        bail!(
            "party {:?} must match ^[a-z0-9][a-z0-9._-]{{0,62}}$; fix party: in {}",
            c.party,
            p.display()
        );
    }
    Ok(c)
}

fn git_out(dir: &Path, args: &[&str]) -> Option<String> {
    match foremain_git::git(args, Some(dir), GIT_TIMEOUT) {
        foremain_git::Outcome::Success(o) => Some(o.stdout.trim().to_string()),
        _ => None,
    }
}

/// The current worktree's top level and the main worktree (the parent of
/// the common git directory). `None` outside a git repository.
pub fn git_roots(dir: &Path) -> Option<(PathBuf, PathBuf)> {
    // A hook asks several questions about one directory; ask git once.
    thread_local! {
        static MEMO: std::cell::RefCell<std::collections::HashMap<PathBuf, Option<(PathBuf, PathBuf)>>> =
            std::cell::RefCell::default();
    }
    if let Some(hit) = MEMO.with(|m| m.borrow().get(dir).cloned()) {
        return hit;
    }
    let r = git_roots_uncached(dir);
    MEMO.with(|m| m.borrow_mut().insert(dir.to_path_buf(), r.clone()));
    r
}

fn git_roots_uncached(dir: &Path) -> Option<(PathBuf, PathBuf)> {
    let top = PathBuf::from(git_out(dir, &["rev-parse", "--show-toplevel"])?);
    let mut master = top.clone();
    if let Some(common) = git_out(dir, &["rev-parse", "--git-common-dir"]) {
        let mut common = PathBuf::from(common);
        if !common.is_absolute() {
            common = dir.join(common);
        }
        let common = clean(&common);
        if common.file_name().is_some_and(|n| n == ".git")
            && let Some(parent) = common.parent()
        {
            master = parent.to_path_buf();
        }
    }
    Some((top, master))
}

/// Lexical cleaning: removes `.` and resolves `..` against earlier parts.
fn clean(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            c => out.push(c),
        }
    }
    out
}

fn roots_of(top: &Path, master: &Path) -> Vec<PathBuf> {
    let mut v = vec![top.to_path_buf()];
    if master != top {
        v.push(master.to_path_buf());
    }
    v
}

/// `key` from the first root that has the file `rel`, and whether the file
/// exists in any root.
fn read_key_first(roots: &[PathBuf], rel: &str, key: &str) -> (String, bool) {
    for r in roots {
        let p = r.join(rel);
        if p.exists() {
            return (read_flat_key(&p, key).unwrap_or_default(), true);
        }
    }
    (String::new(), false)
}

/// The version 1 default bus name: the first 12 hex characters of the
/// SHA-256 of the main worktree path.
pub fn path_hash(master: &Path) -> String {
    let h = Sha256::digest(master.to_string_lossy().as_bytes());
    h[..6].iter().fold(String::with_capacity(12), |mut s, b| {
        use std::fmt::Write as _;
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// Find the bus for the repository containing `dir`. `explicit` is the
/// `--bus` value; when empty, `FOREMAIN_BUS` then `AGENT_BUS` are read.
pub fn resolve_bus(env: &Env, dir: &Path, explicit: Option<&str>) -> Result<(String, Source)> {
    let explicit = explicit
        .filter(|s| !s.is_empty())
        .or_else(|| env.first(&["FOREMAIN_BUS", "AGENT_BUS"]));
    if let Some(name) = explicit {
        if !valid_bus(name) {
            bail!("bus name {name:?} must match {NAME_RULE}");
        }
        return Ok((name.to_string(), Source::Explicit));
    }
    let (top, master) = git_roots(dir).ok_or_else(|| {
        anyhow!(
            "{} is not in a git repository and no bus is named; pass --bus <name> or set FOREMAIN_BUS",
            dir.display()
        )
    })?;
    let roots = roots_of(&top, &master);
    let (repo_name, _) = read_key_first(&roots, REPO_MARKER, "bus");
    let (file_name, _) = read_key_first(&roots, BUS_FILE, "bus");
    let (marker_name, marker_found) = read_key_first(&roots, LEGACY_MARKER, "bus");
    for n in [&repo_name, &file_name, &marker_name] {
        if !n.is_empty() && !valid_bus(n) {
            bail!("bus name {n:?} must match {NAME_RULE}");
        }
    }
    if !repo_name.is_empty() && !file_name.is_empty() && repo_name != file_name {
        bail!(
            "{REPO_MARKER} names bus {repo_name:?} but {BUS_FILE} names bus {file_name:?}; make them match, or remove {BUS_FILE}"
        );
    }
    let declared = if repo_name.is_empty() {
        (file_name, BUS_FILE)
    } else {
        (repo_name, REPO_MARKER)
    };
    let (name, from) = declared;
    if !name.is_empty() && !marker_name.is_empty() && name != marker_name {
        bail!(
            "{from} names bus {name:?} but {LEGACY_MARKER} names bus {marker_name:?}; they must match"
        );
    }
    if !name.is_empty() && marker_found && marker_name.is_empty() {
        bail!(
            "{from} names bus {name:?} but {LEGACY_MARKER} has no bus: key, so the version 1 delivery hook reads a different bus; add `bus: {name}` to {LEGACY_MARKER}"
        );
    }
    if !name.is_empty() {
        return Ok((name, Source::Declared));
    }
    if !marker_name.is_empty() {
        return Ok((marker_name, Source::LegacyMarker));
    }
    Ok((path_hash(&master), Source::PathHash))
}

/// The bus the version 1 delivery hook reads for the repository containing
/// `dir`, when that hook is active there (the repository carries the
/// version 1 marker).
pub fn legacy_hook_bus(dir: &Path) -> Option<String> {
    let (top, master) = git_roots(dir)?;
    let (name, found) = read_key_first(&roots_of(&top, &master), LEGACY_MARKER, "bus");
    if !found {
        return None;
    }
    Some(if name.is_empty() {
        path_hash(&master)
    } else {
        name
    })
}

/// Whether the repository containing `dir` declares a bus in a file
/// (`.foremain.yaml` with a `bus:` key, or `.agent-bus.yaml`).
pub fn has_bus_file(dir: &Path) -> bool {
    let Some((top, master)) = git_roots(dir) else {
        return false;
    };
    let roots = [top, master];
    read_key_first(&roots, BUS_FILE, "bus").1
        || !read_key_first(&roots, REPO_MARKER, "bus").0.is_empty()
}

/// The version 1 bus file `~/.claude/state/session-bus-<bus>.jsonl`.
pub fn legacy_file(env: &Env, bus: &str) -> Result<PathBuf> {
    Ok(env
        .home()?
        .join(".claude")
        .join("state")
        .join(format!("session-bus-{bus}.jsonl")))
}

/// The version 1 per-clone file of the repository containing `dir`: the
/// file an older `work bus` writes there.
pub fn clone_legacy_file(env: &Env, dir: &Path) -> Result<PathBuf> {
    let (_, master) =
        git_roots(dir).ok_or_else(|| anyhow!("{} is not in a git repository", dir.display()))?;
    legacy_file(env, &path_hash(&master))
}

/// Whether the repository containing `dir` wires the version 1 delivery
/// hook in its Claude Code settings files under `.claude/` ([`V1_SETTINGS`]).
pub fn wires_v1_hook(dir: &Path) -> bool {
    let Some((top, master)) = git_roots(dir) else {
        return false;
    };
    [top, master].iter().any(|root| {
        V1_SETTINGS.iter().any(|name| {
            fs::read_to_string(root.join(".claude").join(name))
                .ok()
                .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
                .and_then(|v| v.get("hooks").cloned())
                .is_some_and(|h| mentions(&h, V1_HOOK_SCRIPT))
        })
    })
}

fn mentions(v: &serde_json::Value, s: &str) -> bool {
    match v {
        serde_json::Value::String(x) => x.contains(s),
        serde_json::Value::Array(a) => a.iter().any(|e| mentions(e, s)),
        serde_json::Value::Object(o) => o.values().any(|e| mentions(e, s)),
        _ => false,
    }
}

/// The lines (exact text, no newline) of a version 1 file and its monthly
/// archives `<file>-YYYY-MM`. A missing file gives an empty set.
pub fn legacy_lines(path: &Path) -> Result<HashSet<String>> {
    let mut set = HashSet::new();
    let mut files = vec![path.to_path_buf()];
    if let (Some(dir), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str()))
        && let Ok(rd) = fs::read_dir(dir)
    {
        {
            for e in rd.flatten() {
                let n = e.file_name().to_string_lossy().into_owned();
                if let Some(rest) = n.strip_prefix(&format!("{name}-"))
                    && rest.len() == 7
                    && rest.as_bytes()[4] == b'-'
                    && rest
                        .bytes()
                        .enumerate()
                        .all(|(i, c)| i == 4 || c.is_ascii_digit())
                {
                    files.push(e.path());
                }
            }
        }
    }
    for p in files {
        match fs::read_to_string(&p) {
            Ok(t) => set.extend(
                t.split('\n')
                    .map(|l| l.trim_end_matches('\r'))
                    .filter(|l| !l.is_empty())
                    .map(String::from),
            ),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(set)
}
