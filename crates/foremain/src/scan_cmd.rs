//! `foremain scan` (design 15.8): read every installed harness's
//! configuration, hooks, instruction files, skills and MCP config, and
//! report what is unsafe. The rules are in [`foremain_core::config_scan`].
//!
//! With no paths it reads this repository's harness files and the person's
//! own harness configuration, and checks every installed skill against the
//! person's pins (`skills.lock`). With paths it reads those files and
//! directories as shared project files. Exit 1 on any finding, for CI.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Arg, ArgAction, ArgMatches, Command};
use std::collections::BTreeMap;

use foremain_core::config_scan::{self, Finding, Origin, Pins, Scope};

use crate::hook::facts;

/// Files larger than this are not configuration and are skipped.
const MAX_BYTES: u64 = 1024 * 1024;

/// Harness files in a repository, relative to its top level.
const PROJECT: &[&str] = &[
    ".claude",
    ".codex",
    ".gemini",
    ".cursor",
    ".opencode",
    "opencode.json",
    ".mcp.json",
    ".agents",
    ".pi",
    "AGENTS.md",
    "CLAUDE.md",
    "GEMINI.md",
];

/// A person's harness configuration, relative to their home directory.
/// Credential stores (`~/.codex/auth.json`, `~/.claude.json`) are not
/// configuration and are not read.
const USER: &[&str] = &[
    ".claude/settings.json",
    ".claude/CLAUDE.md",
    ".claude/agents",
    ".claude/skills",
    ".agents/skills",
    ".gemini/config/skills",
    ".codex/config.toml",
    ".codex/hooks.json",
    ".codex/AGENTS.md",
    ".gemini/settings.json",
    ".gemini/GEMINI.md",
    ".cursor/mcp.json",
    ".config/opencode/opencode.json",
    ".pi/agent/settings.json",
    ".hermes/config.yaml",
];

/// Directories that hold installed skills, one skill per subdirectory:
/// relative to the repository's top level, and to the home directory.
const PROJECT_SKILLS: &[&str] = &[".claude/skills", ".agents/skills"];
const USER_SKILLS: &[&str] = &[".claude/skills", ".agents/skills", ".gemini/config/skills"];

/// foremAIn's config directory: `$XDG_CONFIG_HOME/foremain`, else
/// `~/.config/foremain`.
fn config_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .map(|c| c.join("foremain"))
}

/// The person's pins. No file pins nothing; a file that cannot be read or
/// parsed is an error, so a broken lock never passes as an empty one.
fn load_pins() -> Result<Pins, String> {
    let Some(path) = config_dir().map(|d| d.join(config_scan::SKILLS_LOCK)) else {
        return Ok(Pins::new());
    };
    match std::fs::read_to_string(&path) {
        Ok(text) => config_scan::parse_pins(&text).map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Pins::new()),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// Every file of the skill at `dir`, by relative path, without foremAIn's
/// stamp.
fn skill_files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    if let Ok(files) = crate::no_personal::list_files(dir) {
        for rel in files {
            if rel == crate::skills_install::STAMP {
                continue;
            }
            if let Ok(bytes) = std::fs::read(dir.join(&rel)) {
                out.insert(rel, bytes);
            }
        }
    }
    out
}

/// Whether foremAIn wrote the skill `name` at `dir`, and if so whether it
/// still equals the copy in this binary.
fn origin(dir: &Path, name: &str, hash: &str) -> Origin {
    if !dir.join(crate::skills_install::STAMP).exists() {
        return Origin::Other;
    }
    let shipped = crate::skills_install::embedded().remove(name).map(|files| {
        let bytes: BTreeMap<String, Vec<u8>> = files
            .into_iter()
            .map(|(k, v)| (k, v.into_bytes()))
            .collect();
        config_scan::skill_hash(&bytes)
    });
    if shipped.as_deref() == Some(hash) {
        Origin::ForemainCurrent
    } else {
        Origin::ForemainChanged
    }
}

/// The skill-unpinned findings for every skill installed where a harness
/// loads skills.
fn unpinned(pins: &Pins) -> Vec<Finding> {
    let mut roots: Vec<(PathBuf, String)> = Vec::new();
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    if let Some(tree) = facts::tree_of(&cwd) {
        for rel in PROJECT_SKILLS {
            roots.push((tree.toplevel.join(rel), (*rel).to_owned()));
        }
    }
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        for rel in USER_SKILLS {
            roots.push((home.join(rel), format!("~/{rel}")));
        }
    }
    let mut out = Vec::new();
    for (root, shown) in roots {
        let Ok(entries) = std::fs::read_dir(&root) else {
            continue;
        };
        let mut dirs: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        dirs.sort();
        for dir in dirs {
            if !dir.join("SKILL.md").is_file() {
                continue;
            }
            let Some(name) = dir.file_name().map(|n| n.to_string_lossy().into_owned()) else {
                continue;
            };
            let hash = config_scan::skill_hash(&skill_files(&dir));
            let shown_dir = format!("{shown}/{name}");
            out.extend(config_scan::unpinned_skill(
                &shown_dir,
                &name,
                &hash,
                origin(&dir, &name, &hash),
                pins,
            ));
        }
    }
    out
}

/// The `scan` command.
pub fn command() -> Command {
    Command::new("scan")
        .about("Scan agent configuration of every installed harness (design 15.8)")
        .arg(
            Arg::new("paths")
                .value_name("PATH")
                .num_args(0..)
                .help("Files or directories to scan as shared project files [default: this repository's harness files and your own harness configuration]"),
        )
        .arg(
            Arg::new("json")
                .long("json")
                .action(ArgAction::SetTrue)
                .help("Print the findings as JSON (scan-finding.v1 each)"),
        )
}

/// One file to read: where it is, how to name it, whose it is.
struct Target {
    file: PathBuf,
    shown: String,
    scope: Scope,
}

/// Every file under `path` (itself when it is a file), named `shown/...`.
fn expand(path: &Path, shown: &str, scope: Scope, out: &mut Vec<Target>) {
    if path.is_file() {
        out.push(Target {
            file: path.to_path_buf(),
            shown: shown.to_owned(),
            scope,
        });
    } else if path.is_dir()
        && let Ok(files) = crate::no_personal::list_files(path)
    {
        for rel in files {
            out.push(Target {
                file: path.join(&rel),
                shown: format!("{}/{rel}", shown.trim_end_matches('/')),
                scope,
            });
        }
    }
}

fn targets(paths: &[String]) -> Vec<Target> {
    let mut out = Vec::new();
    if !paths.is_empty() {
        for p in paths {
            expand(Path::new(p), p, Scope::Project, &mut out);
        }
        return out;
    }
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    if let Some(tree) = facts::tree_of(&cwd) {
        for rel in PROJECT {
            expand(&tree.toplevel.join(rel), rel, Scope::Project, &mut out);
        }
    }
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        for rel in USER {
            expand(&home.join(rel), &format!("~/{rel}"), Scope::User, &mut out);
        }
    }
    out
}

/// Run `foremain scan`.
pub fn run(m: &ArgMatches) -> ExitCode {
    let paths: Vec<String> = m
        .get_many::<String>("paths")
        .map_or_else(Vec::new, |v| v.cloned().collect());
    for p in &paths {
        if !Path::new(p).exists() {
            eprintln!(
                "foremain scan: {p} does not exist\nwhy: a path that is not there cannot be checked, and passing silently would hide that\nfix: name files or directories that exist"
            );
            return ExitCode::from(2);
        }
    }
    let pins = if paths.is_empty() {
        match load_pins() {
            Ok(p) => Some(p),
            Err(e) => {
                eprintln!(
                    "foremain scan: {e}\nwhy: a pins file that cannot be read would pass every installed skill unchecked\nfix: correct the file (one key per skill name, each a list of hashes) or remove it"
                );
                return ExitCode::from(2);
            }
        }
    } else {
        None
    };
    let targets = targets(&paths);
    let mut findings: Vec<Finding> = Vec::new();
    let mut read = 0;
    for t in &targets {
        if std::fs::metadata(&t.file).is_ok_and(|md| md.len() > MAX_BYTES) {
            continue;
        }
        let Ok(bytes) = std::fs::read(&t.file) else {
            continue;
        };
        if bytes.iter().take(8192).any(|b| *b == 0) {
            continue;
        }
        let text = String::from_utf8_lossy(&bytes);
        read += 1;
        findings.extend(config_scan::scan(&t.shown, &text, t.scope));
    }
    if let Some(pins) = &pins {
        findings.extend(unpinned(pins));
    }
    if m.get_flag("json") {
        match serde_json::to_string_pretty(&findings) {
            Ok(t) => println!("{t}"),
            Err(e) => {
                eprintln!("foremain scan: {e}");
                return ExitCode::from(2);
            }
        }
    } else {
        for f in &findings {
            println!("{f}");
        }
        println!(
            "scan: {read} files read, {} finding{}",
            findings.len(),
            if findings.len() == 1 { "" } else { "s" }
        );
    }
    if findings.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
