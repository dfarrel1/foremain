//! Peripheral awareness (design 30): what a session on one machine, VM or
//! container starts with, per harness, so two places can be compared.
//!
//! A fingerprint names files and settings and carries hashes, sizes and
//! headings; it never carries a file's body, a hook's command text or an
//! environment value. The model is pure: reading the filesystem is the
//! command's work (`foremain peripheral fingerprint`).

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::memory::{DEFAULT_CAP_BYTES, DEFAULT_CAP_LINES};

/// Version of `peripheral-fingerprint`.
pub const SCHEMA_VERSION: u32 = 1;

/// Hex digits of a SHA-256 kept in a fingerprint: enough to tell files
/// apart, short enough to read in a table.
pub const HASH_LEN: usize = 16;

/// The first [`HASH_LEN`] hex digits of the SHA-256 of `bytes`.
pub fn short_hash(bytes: &[u8]) -> String {
    let d = Sha256::digest(bytes);
    let mut s = String::with_capacity(HASH_LEN);
    for b in d.iter().take(HASH_LEN / 2) {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

/// One file, by name, hash and size.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FileSig {
    /// Where it is, with the home directory written `~`.
    pub path: String,
    /// [`short_hash`] of its bytes.
    pub sha: String,
    /// Size in bytes.
    pub bytes: u64,
    /// Lines.
    pub lines: u64,
    /// Last modified, Unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified: Option<i64>,
    /// Its Markdown headings (`#` to `###`), in order, as written.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub headings: Vec<String>,
}

impl FileSig {
    /// The signature of `text` found at `path`.
    pub fn of(path: &str, text: &str, modified: Option<i64>) -> Self {
        Self {
            path: path.to_owned(),
            sha: short_hash(text.as_bytes()),
            bytes: text.len() as u64,
            lines: text.lines().count() as u64,
            modified,
            headings: headings(text),
        }
    }
}

/// Markdown headings of levels one to three, outside fenced code blocks.
pub fn headings(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut fenced = false;
    for line in text.lines() {
        let t = line.trim_end();
        if t.starts_with("```") || t.starts_with("~~~") {
            fenced = !fenced;
            continue;
        }
        if fenced {
            continue;
        }
        let level = t.chars().take_while(|c| *c == '#').count();
        if (1..=3).contains(&level) && t[level..].starts_with(' ') {
            out.push(t.to_owned());
        }
    }
    out
}

/// A plugin a harness knows about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Plugin {
    /// `<name>@<marketplace>`.
    pub id: String,
    /// Enabled in the settings.
    pub enabled: bool,
    /// Installed version, where recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// The commit it was installed from, where recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
}

/// One skill a harness loads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Skill {
    /// Its name (the folder).
    pub name: String,
    /// `user`, or `plugin:<id>` for a plugin's skill.
    pub source: String,
    /// `version:` from its front matter, else the plugin's version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// [`short_hash`] of its `SKILL.md`.
    pub sha: String,
}

/// The handlers of one hook event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct HookEvent {
    /// Handlers registered.
    pub handlers: u32,
    /// Where they come from: `settings`, or `plugin:<id>`.
    pub sources: Vec<String>,
    /// [`short_hash`] of the handlers' commands, joined in order.
    pub sha: String,
}

/// One harness's user-level context, for one config directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Default)]
pub struct HarnessContext {
    /// `claude-code`, `codex`, `gemini`, `pi`, `hermes`.
    pub harness: String,
    /// The account a Claude Code config directory serves (`default` for
    /// `~/.claude`, `<name>` for `~/.claude-acct-<name>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// The config directory, `~`-relative.
    pub config_dir: String,
    /// The config directory exists.
    pub present: bool,
    /// `<harness> --version`, first line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// The configured model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The configured effort or reasoning level.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// User instruction files (`CLAUDE.md`, `AGENTS.md`, `GEMINI.md`).
    #[serde(default)]
    pub instructions: Vec<FileSig>,
    /// Plugins and extensions.
    #[serde(default)]
    pub plugins: Vec<Plugin>,
    /// Marketplaces the harness knows.
    #[serde(default)]
    pub marketplaces: Vec<String>,
    /// Skills.
    #[serde(default)]
    pub skills: Vec<Skill>,
    /// Hooks per event.
    #[serde(default)]
    pub hooks: BTreeMap<String, HookEvent>,
    /// MCP server names.
    #[serde(default)]
    pub mcp_servers: Vec<String>,
}

/// A memory directory: how many entries and how much of its index loads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct MemorySig {
    /// The directory, `~`-relative.
    pub dir: String,
    /// Memory files, the index not counted.
    pub files: u64,
    /// The index's size in bytes (0 when there is none).
    pub index_bytes: u64,
    /// The index's lines.
    pub index_lines: u64,
    /// The index is longer than the harness loads, so its tail is dropped.
    pub truncated: bool,
    /// [`short_hash`] over every file's name and hash, sorted: equal when
    /// the two sets are the same.
    pub sha: String,
    /// Each memory file's name and [`short_hash`], for a merge by file.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub entries: BTreeMap<String, String>,
}

/// True when an index of `lines` lines and `bytes` bytes is longer than
/// Claude Code loads.
pub fn index_truncated(lines: u64, bytes: u64) -> bool {
    lines > DEFAULT_CAP_LINES as u64 || bytes > DEFAULT_CAP_BYTES as u64
}

impl MemorySig {
    /// The signature of a memory directory from its index text and its
    /// entries' names and hashes.
    pub fn of(dir: &str, index: Option<&str>, entries: BTreeMap<String, String>) -> Self {
        let (index_bytes, index_lines) =
            index.map_or((0, 0), |t| (t.len() as u64, t.lines().count() as u64));
        let mut all = String::new();
        for (k, v) in &entries {
            all.push_str(k);
            all.push(' ');
            all.push_str(v);
            all.push('\n');
        }
        if let Some(t) = index {
            all.push_str("MEMORY.md ");
            all.push_str(&short_hash(t.as_bytes()));
        }
        Self {
            dir: dir.to_owned(),
            files: entries.len() as u64,
            index_bytes,
            index_lines,
            truncated: index_truncated(index_lines, index_bytes),
            sha: short_hash(all.as_bytes()),
            entries,
        }
    }
}

/// What a session starting in one folder loads, beyond the user level.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ProjectContext {
    /// The folder, `~`-relative.
    pub cwd: String,
    /// The harness.
    pub harness: String,
    /// The Claude Code account, where there is more than one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// Instruction files found from the folder up to the filesystem root.
    #[serde(default)]
    pub instructions: Vec<FileSig>,
    /// The project memory directory, when it exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<MemorySig>,
}

impl ProjectContext {
    /// A session here loads neither project instructions nor memory.
    pub fn is_bare(&self) -> bool {
        self.instructions.is_empty() && self.memory.as_ref().is_none_or(|m| m.files == 0)
    }
}

/// A session and the folder it runs in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionCwd {
    /// The harness.
    pub harness: String,
    /// The session id.
    pub session_id: String,
    /// The folder, `~`-relative.
    pub cwd: String,
    /// The Claude Code account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// Its process is alive.
    pub live: bool,
}

/// Everything sessions on one machine start with.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Fingerprint {
    /// `peripheral-fingerprint`.
    pub schema: String,
    /// [`SCHEMA_VERSION`].
    pub schema_version: u32,
    /// The machine, VM or container's name.
    pub machine: String,
    /// When it was taken, RFC 3339 UTC.
    pub taken_at: String,
    /// The foremAIn that took it.
    pub foremain_version: String,
    /// User-level context per harness and config directory.
    pub harnesses: Vec<HarnessContext>,
    /// Per-folder context for every folder a session runs in.
    pub projects: Vec<ProjectContext>,
    /// Sessions and their folders.
    pub sessions: Vec<SessionCwd>,
    /// CPU, memory and disk when it was taken (30.8).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resources: Option<crate::peripheral_resources::Resources>,
}

impl Fingerprint {
    /// The project context of a session's folder.
    pub fn project_of(&self, s: &SessionCwd) -> Option<&ProjectContext> {
        self.projects
            .iter()
            .find(|p| p.cwd == s.cwd && p.harness == s.harness && p.account == s.account)
    }

    /// Sessions whose folder loads no project context.
    pub fn bare_sessions(&self) -> Vec<&SessionCwd> {
        self.sessions
            .iter()
            .filter(|s| self.project_of(s).is_none_or(ProjectContext::is_bare))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headings_skip_fences_and_deep_levels() {
        let t = "# Top\ntext\n## Inchworm: answer or effect?\n```\n# not a heading\n```\n#### deep\n###no space\n### Three\n";
        assert_eq!(
            headings(t),
            vec!["# Top", "## Inchworm: answer or effect?", "### Three"]
        );
    }

    #[test]
    fn file_sig_counts_and_hashes() {
        let a = FileSig::of("~/.claude/CLAUDE.md", "# A\nx\n", Some(5));
        assert_eq!((a.bytes, a.lines), (6, 2));
        assert_eq!(a.sha.len(), HASH_LEN);
        let b = FileSig::of("~/.claude/CLAUDE.md", "# A\ny\n", Some(5));
        assert_ne!(a.sha, b.sha);
    }

    #[test]
    fn truncation_at_either_cap() {
        assert!(!index_truncated(200, 25_000));
        assert!(index_truncated(201, 10));
        assert!(index_truncated(10, 25_001));
    }

    #[test]
    fn memory_sig_is_order_free_and_sees_a_changed_entry() {
        let e1: BTreeMap<String, String> = [("a.md", "1"), ("b.md", "2")]
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect();
        let mut e2 = e1.clone();
        let m1 = MemorySig::of("~/m", Some("- a\n"), e1);
        assert_eq!(m1.files, 2);
        assert_eq!(m1.index_lines, 1);
        let same = MemorySig::of("~/m", Some("- a\n"), e2.clone());
        assert_eq!(m1.sha, same.sha);
        e2.insert("b.md".into(), "3".into());
        assert_ne!(m1.sha, MemorySig::of("~/m", Some("- a\n"), e2).sha);
    }

    #[test]
    fn a_folder_with_nothing_is_bare_and_its_session_is_flagged() {
        let fp = Fingerprint {
            schema: "peripheral-fingerprint".into(),
            schema_version: SCHEMA_VERSION,
            machine: "host-a".into(),
            taken_at: "2026-12-04T00:00:00Z".into(),
            foremain_version: "0".into(),
            harnesses: vec![],
            projects: vec![
                ProjectContext {
                    cwd: "~".into(),
                    harness: "claude-code".into(),
                    account: None,
                    instructions: vec![],
                    memory: None,
                },
                ProjectContext {
                    cwd: "~/src/repo".into(),
                    harness: "claude-code".into(),
                    account: None,
                    instructions: vec![FileSig::of("~/src/repo/CLAUDE.md", "# R\n", None)],
                    memory: None,
                },
            ],
            sessions: vec![
                SessionCwd {
                    harness: "claude-code".into(),
                    session_id: "s1".into(),
                    cwd: "~".into(),
                    account: None,
                    live: true,
                },
                SessionCwd {
                    harness: "claude-code".into(),
                    session_id: "s2".into(),
                    cwd: "~/src/repo".into(),
                    account: None,
                    live: true,
                },
            ],
            resources: None,
        };
        let bare: Vec<&str> = fp
            .bare_sessions()
            .iter()
            .map(|s| s.session_id.as_str())
            .collect();
        assert_eq!(bare, vec!["s1"]);
    }
}
