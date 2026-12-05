//! `foremain scan` (design 15.8): read every installed harness's
//! configuration, hooks, instruction files, skills and MCP config, and
//! report what is unsafe. The rules are in [`foremain_core::config_scan`].
//!
//! With no paths it reads this repository's harness files and the person's
//! own harness configuration. With paths it reads those files and
//! directories as shared project files. Exit 1 on any finding, for CI.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Arg, ArgAction, ArgMatches, Command};
use foremain_core::config_scan::{self, Finding, Scope};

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
