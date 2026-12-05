//! Pull-based operations (design section 22): the desired-state repo's
//! files (`desired-state.v1`), this machine's convergence config and state
//! (`converge-config.v1`, `converge-state.v1`), the allowed-signers format,
//! scope layering with locked keys, and the plan that compares what a
//! verified commit asks for with what was last applied and what is on disk.
//!
//! No I/O: the caller reads the commit's tree, hashes the files on disk and
//! applies the plan. Signature verification runs `git verify-commit` and so
//! lives with the caller too; this module only parses the signer lists it
//! hands to git.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// The file at the root of a desired-state repo.
pub const STATE_FILE: &str = "foremain.state.yaml";
/// The allowed-signers file when `foremain.state.yaml` names none.
pub const DEFAULT_SIGNERS: &str = "allowed_signers";
/// Directories whose files are rendered one-to-one into managed entries.
pub const MANAGED_DIRS: &[&str] = &["skills", "instructions", "policies", "scan-rules"];
/// The managed entry rendered from `adapters/<group>.yaml`.
pub const ADAPTERS_ENTRY: &str = "adapters.yaml";
/// The team directory (design 20.4): applied to the managed entry of the
/// same path, where `abusd`'s `team.directory` points, only when it is a
/// valid `team-directory.v1`.
pub const TEAM_DIRECTORY: &str = "team/directory.json";
/// Paths the layout names that this version reads but does not apply.
pub const NOT_APPLIED_YET: &[&str] = &["team/", "bus/"];
/// Largest desired-state file accepted, in bytes.
pub const MAX_FILE_BYTES: usize = 1024 * 1024;

/// `foremain.state.yaml` (`desired-state.v1`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StateFile {
    /// Always 1.
    pub schema_version: u32,
    /// `person` or `team`.
    pub scope: ScopeKind,
    /// The allowed-signers file, relative to the repo root. Default
    /// `allowed_signers`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signers: Option<String>,
    /// Managed entries a later scope (a person's state, a machine file)
    /// may not override or exclude.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locked: Option<Vec<String>>,
}

/// Whose state a scope is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ScopeKind {
    /// A team's state, layered first.
    Team,
    /// One person's state, layered over the team's.
    Person,
    /// One machine's file, layered last.
    Machine,
}

impl ScopeKind {
    /// Lowercase name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Team => "team",
            Self::Person => "person",
            Self::Machine => "machine",
        }
    }
}

/// `machines/<machine>.yaml`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MachineFile {
    /// Always 1.
    pub schema_version: u32,
    /// Machine groups; default `[default]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub groups: Option<Vec<String>>,
    /// Managed entries not applied on this machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exclude: Option<Vec<String>>,
}

/// `adapters/<group>.yaml`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AdapterGroupFile {
    /// Always 1.
    pub schema_version: u32,
    /// Harnesses machines in this group should have adapters for.
    pub harnesses: Vec<String>,
}

/// This machine's pointer at a desired-state repo (`converge-config.v1`),
/// written by `foremain converge init`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConvergeConfig {
    /// Always 1.
    pub schema_version: u32,
    /// The state repo: a URL or an absolute path.
    pub repo: String,
    /// The branch to follow; `HEAD` follows the remote's default branch.
    pub branch: String,
    /// This machine's name, which picks `machines/<machine>.yaml`.
    pub machine: String,
}

/// What this machine last applied (`converge-state.v1`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConvergeState {
    /// Always 1.
    pub schema_version: u32,
    /// The state repo the applied commit came from.
    pub repo: String,
    /// The last applied commit, verified.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applied_commit: Option<String>,
    /// When it was applied (RFC 3339).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applied_at: Option<String>,
    /// Set while `--to` holds an older commit than the branch head.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held_to: Option<String>,
    /// The last run of any kind (RFC 3339).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_checked_at: Option<String>,
    /// The last successful fetch (RFC 3339).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_fetch_ok_at: Option<String>,
    /// Managed entry → SHA-256 (hex) of the content last applied.
    #[serde(default)]
    pub entries: BTreeMap<String, String>,
    /// Managed entries that differed on disk at the last run.
    #[serde(default)]
    pub drift: Vec<String>,
}

/// SHA-256 of `bytes`, lowercase hex.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let d = Sha256::digest(bytes);
    let mut s = String::with_capacity(64);
    for b in d {
        let _ = write!(s, "{b:02x}");
    }
    s
}

/// One line of an allowed-signers file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signer {
    /// Comma-separated principals (usually email addresses).
    pub principals: String,
    /// Key type (`ssh-ed25519`, ...).
    pub key_type: String,
    /// Base64 public key.
    pub key: String,
}

const KEY_TYPES: &[&str] = &[
    "ssh-ed25519",
    "ssh-rsa",
    "ecdsa-sha2-nistp256",
    "ecdsa-sha2-nistp384",
    "ecdsa-sha2-nistp521",
    "sk-ssh-ed25519@openssh.com", // no-personal: allow (an SSH key type)
    "sk-ecdsa-sha2-nistp256@openssh.com", // no-personal: allow (an SSH key type)
];

/// Split a line on whitespace, keeping double-quoted runs together.
fn tokens(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    for c in line.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                cur.push(c);
            }
            c if c.is_whitespace() && !quoted => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Parse git's SSH allowed-signers format (`principals [options] keytype
/// key`). At least one signer is required: an empty list would let nobody
/// change anything, which is never what a person meant.
pub fn parse_allowed_signers(text: &str) -> Result<Vec<Signer>, String> {
    let mut out = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let t = tokens(line);
        let Some(kt) = t.iter().position(|w| KEY_TYPES.contains(&w.as_str())) else {
            return Err(format!(
                "line {}: no SSH key type ({}) found",
                i + 1,
                KEY_TYPES.join(", ")
            ));
        };
        if kt == 0 {
            return Err(format!("line {}: no principals before the key", i + 1));
        }
        let Some(key) = t.get(kt + 1) else {
            return Err(format!("line {}: key type with no key after it", i + 1));
        };
        if key.len() < 16
            || !key
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '='))
        {
            return Err(format!("line {}: the key is not base64", i + 1));
        }
        out.push(Signer {
            principals: t[0].clone(),
            key_type: t[kt].clone(),
            key: key.clone(),
        });
    }
    if out.is_empty() {
        return Err("no signers listed".to_owned());
    }
    Ok(out)
}

/// What kind of signature a raw commit object carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignatureKind {
    /// No `gpgsig` header.
    Unsigned,
    /// Every `gpgsig` header holds an SSH signature.
    Ssh,
    /// A `gpgsig` header holds an `OpenPGP`, X.509 or unknown signature.
    Other,
}

/// The signature kind of a raw commit object (`git cat-file commit`).
///
/// `git verify-commit` picks its verifier from the signature itself: an
/// `OpenPGP` signature is checked against the machine's GPG keyring, not the
/// allowed-signers file, and a good signature from any key there passes. So
/// a desired-state commit is accepted only when every signature header
/// (`gpgsig`, and `gpgsig-sha256` in a SHA-256 repository) is SSH.
pub fn signature_kind(commit_object: &str) -> SignatureKind {
    let headers = commit_object.split("\n\n").next().unwrap_or("");
    let mut found = false;
    for line in headers.lines() {
        let Some((key, value)) = line.split_once(' ') else {
            continue;
        };
        if key == "gpgsig" || key == "gpgsig-sha256" {
            found = true;
            if value.trim_end() != "-----BEGIN SSH SIGNATURE-----" {
                return SignatureKind::Other;
            }
        }
    }
    if found {
        SignatureKind::Ssh
    } else {
        SignatureKind::Unsigned
    }
}

/// A machine or group name: letters, digits, `.`, `_`, `-`.
pub fn name_ok(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// True when `path` is a managed entry path: under one of
/// [`MANAGED_DIRS`], relative, with no empty, hidden, `.` or `..`
/// components and only safe characters.
pub fn entry_path_ok(path: &str) -> bool {
    let mut parts = path.split('/');
    let Some(top) = parts.next() else {
        return false;
    };
    if !MANAGED_DIRS.contains(&top) {
        return false;
    }
    let rest: Vec<&str> = parts.collect();
    !rest.is_empty() && rest.iter().all(|p| name_ok(p))
}

/// One scope's contribution, in layering order.
#[derive(Debug, Clone)]
pub struct ScopeLayer {
    /// Whose scope.
    pub kind: ScopeKind,
    /// Where it came from, for messages (`foremain.state.yaml`, `machines/a.yaml`).
    pub source: String,
    /// Entries this scope sets.
    pub entries: BTreeMap<String, String>,
    /// Entries this scope removes.
    pub removes: BTreeSet<String>,
    /// Entries later scopes may not change.
    pub locked: BTreeSet<String>,
}

/// The result of layering scopes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Layered {
    /// Entry → content.
    pub entries: BTreeMap<String, String>,
    /// Overrides refused because an earlier scope locked the entry.
    pub violations: Vec<String>,
}

/// Layer scopes in order (team, person, machine): a later scope's entry
/// replaces an earlier one, and a removal drops it, unless an earlier scope
/// locked that entry; then the earlier value stays and the attempt is
/// reported.
pub fn layer(scopes: &[ScopeLayer]) -> Layered {
    let mut out = Layered::default();
    let mut locked: BTreeMap<String, String> = BTreeMap::new();
    for s in scopes {
        for (k, v) in &s.entries {
            if let Some(by) = locked.get(k) {
                if out.entries.get(k) != Some(v) {
                    out.violations.push(format!(
                        "{} sets {k}, which {by} locks; the locked value stays",
                        s.source
                    ));
                }
                continue;
            }
            out.entries.insert(k.clone(), v.clone());
        }
        for k in &s.removes {
            if let Some(by) = locked.get(k) {
                out.violations.push(format!(
                    "{} excludes {k}, which {by} locks; it stays",
                    s.source
                ));
                continue;
            }
            out.entries.remove(k);
        }
        for k in &s.locked {
            locked
                .entry(k.clone())
                .or_insert_with(|| format!("{} ({} scope)", s.source, s.kind.as_str()));
        }
    }
    out
}

/// What a commit's tree asks this machine for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Desired {
    /// The parsed `foremain.state.yaml`.
    pub state: Option<StateFile>,
    /// Managed entry → content.
    pub entries: BTreeMap<String, String>,
    /// Lock violations and missing group files.
    pub notes: Vec<String>,
    /// Paths read but not applied by this version, with why.
    pub ignored: Vec<String>,
}

fn yaml<T: for<'de> Deserialize<'de>>(path: &str, text: &str) -> Result<T, String> {
    serde_norway::from_str(text).map_err(|e| format!("{path}: {e}"))
}

/// The signers file named by a commit's `foremain.state.yaml`, or the
/// default when the file is absent or names none.
pub fn signers_path(state_yaml: Option<&str>) -> Result<String, String> {
    let Some(text) = state_yaml else {
        return Ok(DEFAULT_SIGNERS.to_owned());
    };
    let s: StateFile = yaml(STATE_FILE, text)?;
    Ok(s.signers.unwrap_or_else(|| DEFAULT_SIGNERS.to_owned()))
}

/// Work out the managed entries a commit's files ask for on `machine`.
/// `files` holds every regular file of the commit's tree (path → text).
pub fn desired(files: &BTreeMap<String, String>, machine: &str) -> Result<Desired, String> {
    let Some(state_text) = files.get(STATE_FILE) else {
        return Err(format!("{STATE_FILE} is missing at the repo root"));
    };
    let state: StateFile = yaml(STATE_FILE, state_text)?;
    let version = <StateFile as crate::schema::Versioned>::VERSION;
    if state.schema_version != version {
        return Err(format!(
            "{STATE_FILE}: schema_version {} is not {version}",
            state.schema_version
        ));
    }
    if state.scope == ScopeKind::Machine {
        return Err(format!("{STATE_FILE}: scope must be person or team"));
    }
    let signers = state
        .signers
        .clone()
        .unwrap_or_else(|| DEFAULT_SIGNERS.to_owned());
    let mut d = Desired::default();
    let mut base = BTreeMap::new();
    for (path, text) in files {
        if text.len() > MAX_FILE_BYTES {
            return Err(format!("{path}: larger than {MAX_FILE_BYTES} bytes"));
        }
        if entry_path_ok(path) {
            base.insert(path.clone(), text.clone());
        } else if path == TEAM_DIRECTORY {
            team_directory_ok(text)?;
            base.insert(path.clone(), text.clone());
        } else if path == STATE_FILE
            || *path == signers
            || path.starts_with("machines/")
            || path.starts_with("adapters/")
        {
        } else if NOT_APPLIED_YET.iter().any(|p| path.starts_with(p)) {
            d.ignored
                .push(format!("{path}: designed, not applied by this version"));
        } else {
            d.ignored.push(format!("{path}: not a managed path"));
        }
    }
    let mf_path = format!("machines/{machine}.yaml");
    let mf: MachineFile = match files.get(&mf_path) {
        Some(t) => yaml(&mf_path, t)?,
        None => MachineFile::default(),
    };
    let groups = mf.groups.clone().unwrap_or_else(|| vec!["default".into()]);
    let mut harnesses = BTreeSet::new();
    let mut found = Vec::new();
    for g in &groups {
        if !name_ok(g) {
            return Err(format!("{mf_path}: group {g:?} is not a valid name"));
        }
        let gp = format!("adapters/{g}.yaml");
        if let Some(t) = files.get(&gp) {
            let a: AdapterGroupFile = yaml(&gp, t)?;
            harnesses.extend(a.harnesses);
            found.push(g.clone());
        } else if mf.groups.is_some() {
            d.notes.push(format!("group {g} has no {gp}"));
        }
    }
    if !found.is_empty() {
        let mut r = format!(
            "# Written by foremain converge from adapters/ for groups: {}\nschema_version: 1\nharnesses:\n",
            found.join(", ")
        );
        for h in &harnesses {
            let _ = writeln!(r, "- {h}");
        }
        base.insert(ADAPTERS_ENTRY.to_owned(), r);
    }
    let base_layer = ScopeLayer {
        kind: state.scope,
        source: STATE_FILE.to_owned(),
        entries: base,
        removes: BTreeSet::new(),
        locked: state.locked.iter().flatten().cloned().collect(),
    };
    let machine_layer = ScopeLayer {
        kind: ScopeKind::Machine,
        source: mf_path,
        entries: BTreeMap::new(),
        removes: mf.exclude.iter().flatten().cloned().collect(),
        locked: BTreeSet::new(),
    };
    let l = layer(&[base_layer, machine_layer]);
    d.entries = l.entries;
    d.notes.extend(l.violations);
    d.state = Some(state);
    Ok(d)
}

/// Refuse a team directory that no daemon could apply, so a commit with a
/// broken directory changes nothing on any machine.
fn team_directory_ok(text: &str) -> Result<(), String> {
    let d: crate::team::TeamDirectory = serde_json::from_str(text)
        .map_err(|e| format!("{TEAM_DIRECTORY}: not a team-directory.v1: {e}"))?;
    let problems = d.problems();
    if problems.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "{TEAM_DIRECTORY}: {}; fix the directory in a new signed commit",
            problems.join("; ")
        ))
    }
}

/// What the plan does with one managed entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    /// Write a new entry.
    Add,
    /// Replace an entry's content.
    Change,
    /// Remove an entry the commit no longer asks for.
    Remove,
    /// Already as asked.
    Unchanged,
    /// Changed on disk since the last apply: reported, not overwritten.
    Drift,
    /// A file foremAIn did not write sits where the entry goes: not touched.
    Conflict,
}

/// One step of a plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Step {
    /// Managed entry.
    pub entry: String,
    /// What happens.
    pub action: Action,
    /// For a drift: what the desired change would have been.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub held: Option<Box<Action>>,
}

/// Compare the desired entries with the recorded hashes and the hashes on
/// disk (`None`: absent). Drift wins over every change: an entry whose
/// file no longer matches what was last applied is never written.
pub fn plan(
    desired: &BTreeMap<String, String>,
    recorded: &BTreeMap<String, String>,
    disk: &BTreeMap<String, Option<String>>,
) -> Vec<Step> {
    let mut keys: BTreeSet<&String> = desired.keys().collect();
    keys.extend(recorded.keys());
    let mut out = Vec::new();
    for k in keys {
        let want = desired.get(k).map(|c| sha256_hex(c.as_bytes()));
        let have = disk.get(k).cloned().flatten();
        let rec = recorded.get(k);
        let step = |action| Step {
            entry: k.clone(),
            action,
            held: None,
        };
        let s = match (want, rec) {
            // No longer asked for and already gone from disk: only the
            // record remains, and removing it is all there is to do.
            (None, Some(_)) if have.is_none() => step(Action::Remove),
            (Some(w), None) => match have {
                None => step(Action::Add),
                Some(h) if h == w => step(Action::Unchanged),
                Some(_) => step(Action::Conflict),
            },
            (want, Some(r)) if have.as_ref() != Some(r) => Step {
                entry: k.clone(),
                action: Action::Drift,
                held: Some(Box::new(match want {
                    None => Action::Remove,
                    Some(w) if &w == r => Action::Unchanged,
                    Some(_) => Action::Change,
                })),
            },
            (None, Some(_)) => step(Action::Remove),
            (Some(w), Some(r)) if &w == r => step(Action::Unchanged),
            (Some(_), Some(_)) => step(Action::Change),
            (None, None) => continue,
        };
        out.push(s);
    }
    out
}

/// A line diff of `old` to `new`, `-`/`+`/` ` prefixed, context trimmed to
/// three lines around changes. Large inputs fall back to old-then-new.
#[allow(clippy::many_single_char_names)] // the textbook LCS names
pub fn line_diff(old: &str, new: &str) -> String {
    let a: Vec<&str> = old.lines().collect();
    let b: Vec<&str> = new.lines().collect();
    let mut ops: Vec<(char, &str)> = Vec::new();
    if a.len().saturating_mul(b.len()) > 4_000_000 {
        ops.extend(a.iter().map(|l| ('-', *l)));
        ops.extend(b.iter().map(|l| ('+', *l)));
    } else {
        let (n, m) = (a.len(), b.len());
        let mut lcs = vec![vec![0u32; m + 1]; n + 1];
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                lcs[i][j] = if a[i] == b[j] {
                    lcs[i + 1][j + 1] + 1
                } else {
                    lcs[i + 1][j].max(lcs[i][j + 1])
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < n || j < m {
            if i < n && j < m && a[i] == b[j] {
                ops.push((' ', a[i]));
                i += 1;
                j += 1;
            } else if i < n && (j == m || lcs[i + 1][j] >= lcs[i][j + 1]) {
                ops.push(('-', a[i]));
                i += 1;
            } else {
                ops.push(('+', b[j]));
                j += 1;
            }
        }
    }
    let near: Vec<bool> = (0..ops.len())
        .map(|i| {
            let lo = i.saturating_sub(3);
            let hi = (i + 3).min(ops.len().saturating_sub(1));
            ops[lo..=hi].iter().any(|(c, _)| *c != ' ')
        })
        .collect();
    let mut out = String::new();
    let mut gap = false;
    for (i, (c, l)) in ops.iter().enumerate() {
        if near[i] {
            if gap {
                out.push_str("  ...\n");
                gap = false;
            }
            let _ = writeln!(out, "{c} {l}");
        } else {
            gap = true;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "AAAAC3NzaC1lZDI1NTE5AAAAIGq0cS1oZm9yZW1haW50ZXN0a2V5MDAwMDAwMDAw";

    fn files(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    #[test]
    fn allowed_signers_parse_with_options_and_comments() {
        let t = format!(
            "# team\nalice@example.com ssh-ed25519 {KEY}\nbob@example.com namespaces=\"git,file\" ssh-ed25519 {KEY} bob\n"
        );
        let s = parse_allowed_signers(&t).unwrap();
        assert_eq!(s.len(), 2);
        assert_eq!(s[1].principals, "bob@example.com");
        assert_eq!(s[1].key_type, "ssh-ed25519");
    }

    #[test]
    fn allowed_signers_refuse_empty_and_malformed() {
        assert!(parse_allowed_signers("# none\n\n").is_err());
        assert!(parse_allowed_signers("alice@example.com notakey AAAA\n").is_err());
        assert!(parse_allowed_signers(&format!("ssh-ed25519 {KEY}\n")).is_err());
        assert!(parse_allowed_signers("a@example.com ssh-ed25519 not*base64*at*all*\n").is_err());
    }

    #[test]
    fn only_ssh_signature_headers_count_as_ssh() {
        let ssh = "tree t\nparent p\nauthor a <a@x> 1 +0000\ncommitter a <a@x> 1 +0000\ngpgsig -----BEGIN SSH SIGNATURE-----\n U1NIU0lH\n -----END SSH SIGNATURE-----\n\nmsg\n";
        assert_eq!(signature_kind(ssh), SignatureKind::Ssh);
        let pgp = ssh.replace("SSH SIGNATURE", "PGP SIGNATURE");
        assert_eq!(signature_kind(&pgp), SignatureKind::Other);
        let x509 = ssh.replace("SSH SIGNATURE", "SIGNED MESSAGE");
        assert_eq!(signature_kind(&x509), SignatureKind::Other);
        let both = ssh.replace(
            "\n\nmsg",
            "\ngpgsig-sha256 -----BEGIN PGP SIGNATURE-----\n x\n -----END PGP SIGNATURE-----\n\nmsg",
        );
        assert_eq!(signature_kind(&both), SignatureKind::Other);
        let unsigned = "tree t\nauthor a <a@x> 1 +0000\n\ngpgsig -----BEGIN PGP SIGNATURE----- in the message body\n";
        assert_eq!(signature_kind(unsigned), SignatureKind::Unsigned);
    }

    #[test]
    fn entry_paths_stay_inside_managed_dirs() {
        assert!(entry_path_ok("policies/guards.yaml"));
        assert!(entry_path_ok("instructions/sub/team.md"));
        assert!(!entry_path_ok("policies"));
        assert!(!entry_path_ok("policies/../x"));
        assert!(!entry_path_ok("policies/.hidden"));
        assert!(!entry_path_ok("other/x.yaml"));
        assert!(!entry_path_ok("policies//x"));
        assert!(!entry_path_ok("policies/a b"));
    }

    fn sl(kind: ScopeKind, src: &str, e: &[(&str, &str)], rm: &[&str], lk: &[&str]) -> ScopeLayer {
        ScopeLayer {
            kind,
            source: src.into(),
            entries: files(e),
            removes: rm.iter().map(|s| (*s).to_owned()).collect(),
            locked: lk.iter().map(|s| (*s).to_owned()).collect(),
        }
    }

    #[test]
    fn layering_team_person_machine_honours_locks() {
        let team = sl(
            ScopeKind::Team,
            "team",
            &[("policies/a", "team-a"), ("policies/b", "team-b")],
            &[],
            &["policies/a"],
        );
        let person = sl(
            ScopeKind::Person,
            "person",
            &[("policies/a", "mine-a"), ("policies/b", "mine-b")],
            &[],
            &[],
        );
        let machine = sl(
            ScopeKind::Machine,
            "machine",
            &[],
            &["policies/a", "policies/b"],
            &[],
        );
        let l = layer(&[team, person, machine]);
        assert_eq!(l.entries.get("policies/a").unwrap(), "team-a");
        assert!(!l.entries.contains_key("policies/b"));
        assert_eq!(l.violations.len(), 2, "{:?}", l.violations);
        assert!(l.violations[0].contains("person sets policies/a"));
        assert!(l.violations[1].contains("machine excludes policies/a"));
    }

    #[test]
    fn desired_reads_managed_dirs_machine_file_and_adapters() {
        let f = files(&[
            (
                STATE_FILE,
                "schema_version: 1\nscope: team\nlocked: [policies/base.yaml]\n",
            ),
            ("allowed_signers", "x"),
            ("policies/base.yaml", "a: 1\n"),
            ("policies/extra.yaml", "b: 2\n"),
            ("instructions/team.md", "Be kind.\n"),
            (
                "adapters/laptops.yaml",
                "schema_version: 1\nharnesses: [codex, claude-code]\n",
            ),
            (
                "machines/m1.yaml",
                "schema_version: 1\ngroups: [laptops, missing]\nexclude: [policies/extra.yaml, policies/base.yaml]\n",
            ),
            ("team/roles.yaml", "{}"),
            ("README.md", "hi"),
        ]);
        let d = desired(&f, "m1").unwrap();
        let keys: Vec<&str> = d.entries.keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            [
                "adapters.yaml",
                "instructions/team.md",
                "policies/base.yaml"
            ]
        );
        assert!(d.entries["adapters.yaml"].contains("- claude-code\n- codex\n"));
        assert!(d.notes.iter().any(|n| n.contains("group missing")));
        assert!(
            d.notes
                .iter()
                .any(|n| n.contains("excludes policies/base.yaml"))
        );
        assert!(
            d.ignored
                .iter()
                .any(|n| n.starts_with("team/roles.yaml: designed"))
        );
        assert!(
            d.ignored
                .iter()
                .any(|n| n.starts_with("README.md: not a managed"))
        );
        // Another machine gets the default group, which has no file: no adapters entry.
        let d2 = desired(&f, "m2").unwrap();
        assert!(!d2.entries.contains_key("adapters.yaml"));
        assert!(d2.entries.contains_key("policies/extra.yaml"));
    }

    #[test]
    fn a_valid_team_directory_is_applied_and_a_broken_one_refuses_the_commit() {
        let dir = r#"{"schema_version":1,"team":"acme","admins":["admin-a"],
            "people":[{"handle":"admin-a","party":"party-a","authority_fingerprint":"sha256:00"}],
            "machines":[],"spaces":[]}"#;
        let state = (STATE_FILE, "schema_version: 1\nscope: team\n");
        let d = desired(&files(&[state, (TEAM_DIRECTORY, dir)]), "m").unwrap();
        assert_eq!(d.entries[TEAM_DIRECTORY], dir);
        let broken = dir.replace(r#"["admin-a"]"#, r#"["nobody"]"#);
        let e = desired(&files(&[state, (TEAM_DIRECTORY, &broken)]), "m").unwrap_err();
        assert!(e.contains("admin nobody is not one of the people"), "{e}");
        let e = desired(&files(&[state, (TEAM_DIRECTORY, "{}")]), "m").unwrap_err();
        assert!(e.contains("not a team-directory.v1"), "{e}");
    }

    #[test]
    fn desired_refuses_bad_state_files() {
        assert!(desired(&files(&[]), "m").is_err());
        assert!(
            desired(
                &files(&[(STATE_FILE, "schema_version: 2\nscope: team\n")]),
                "m"
            )
            .is_err()
        );
        assert!(
            desired(
                &files(&[(STATE_FILE, "schema_version: 1\nscope: machine\n")]),
                "m"
            )
            .is_err()
        );
        assert!(
            desired(
                &files(&[(STATE_FILE, "schema_version: 1\nscope: team\nextra: 1\n")]),
                "m"
            )
            .is_err()
        );
        assert!(
            desired(
                &files(&[(
                    STATE_FILE,
                    "schema_version: 1\nscope: team\nscope: person\n"
                )]),
                "m"
            )
            .is_err(),
            "duplicate keys refused"
        );
    }

    #[test]
    fn signers_path_follows_the_state_file() {
        assert_eq!(signers_path(None).unwrap(), "allowed_signers");
        assert_eq!(
            signers_path(Some(
                "schema_version: 1\nscope: team\nsigners: keys/signers\n"
            ))
            .unwrap(),
            "keys/signers"
        );
    }

    #[test]
    fn plan_adds_changes_removes_and_holds_drift() {
        let h = |s: &str| sha256_hex(s.as_bytes());
        let desired = files(&[
            ("policies/new", "n"),
            ("policies/same", "s"),
            ("policies/changed", "c2"),
            ("policies/drifted", "d2"),
            ("policies/theirs", "t"),
            ("policies/adopt", "x"),
            ("policies/vanished", "v"),
        ]);
        let recorded: BTreeMap<String, String> = [
            ("policies/same", h("s")),
            ("policies/changed", h("c1")),
            ("policies/drifted", h("d1")),
            ("policies/gone", h("g")),
            ("policies/deleted", h("z")),
            ("policies/vanished", h("v")),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v))
        .collect();
        let disk: BTreeMap<String, Option<String>> = [
            ("policies/new", None),
            ("policies/same", Some(h("s"))),
            ("policies/changed", Some(h("c1"))),
            ("policies/drifted", Some(h("edited"))),
            ("policies/gone", Some(h("g"))),
            ("policies/deleted", None),
            ("policies/vanished", None),
            ("policies/theirs", Some(h("other"))),
            ("policies/adopt", Some(h("x"))),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v))
        .collect();
        let p = plan(&desired, &recorded, &disk);
        let get = |e: &str| p.iter().find(|s| s.entry == e).unwrap().clone();
        assert_eq!(get("policies/new").action, Action::Add);
        assert_eq!(get("policies/same").action, Action::Unchanged);
        assert_eq!(get("policies/changed").action, Action::Change);
        assert_eq!(get("policies/drifted").action, Action::Drift);
        assert_eq!(*get("policies/drifted").held.unwrap(), Action::Change);
        assert_eq!(get("policies/gone").action, Action::Remove);
        // Removed from the commit and already deleted on disk: just forgotten.
        assert_eq!(get("policies/deleted").action, Action::Remove);
        // Still asked for but deleted on disk: drift, held.
        assert_eq!(get("policies/vanished").action, Action::Drift);
        assert_eq!(*get("policies/vanished").held.unwrap(), Action::Unchanged);
        assert_eq!(get("policies/theirs").action, Action::Conflict);
        assert_eq!(get("policies/adopt").action, Action::Unchanged);
    }

    #[test]
    fn line_diff_marks_changes_with_context() {
        let d = line_diff("a\nb\nc\n", "a\nB\nc\nd\n");
        assert_eq!(d, "  a\n- b\n+ B\n  c\n+ d\n");
        let long_old = (0..20).fold(String::new(), |mut s, i| {
            let _ = writeln!(s, "{i}");
            s
        });
        let long_new = long_old.replace("10\n", "ten\n");
        let d = line_diff(&long_old, &long_new);
        assert!(d.starts_with("  ...\n"));
        assert!(d.contains("- 10\n+ ten\n"));
    }
}
