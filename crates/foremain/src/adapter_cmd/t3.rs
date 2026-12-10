//! `foremain adapter install|uninstall|status t3code` (design 5.3): the
//! plugin directory T3 Code's Claude instances load with `--plugin-dir`,
//! and that argument in T3 Code's `userdata/settings.json`.
//!
//! | File | What install writes |
//! |---|---|
//! | `${XDG_DATA_HOME}/foremain/t3code-plugin/.claude-plugin/plugin.json` | The manifest, marked as foremAIn's |
//! | `${XDG_DATA_HOME}/foremain/t3code-plugin/hooks/hooks.json` | The Claude Code plugin's hooks, as shipped |
//! | `${XDG_DATA_HOME}/foremain/t3code-plugin/.mcp.json` | The bus MCP server, `foremain bus mcp` |
//! | `${XDG_DATA_HOME}/foremain/t3code-plugin/skills/` | The skills embedded in this binary ([`crate::skills_install`]) |
//! | `${T3CODE_HOME:-~/.t3}/userdata/settings.json` | `--plugin-dir <the directory>` added to every Claude instance's `launchArgs` |
//!
//! T3 Code watches its settings file, so new Claude threads load the plugin
//! without a restart. Uninstall removes exactly these.

use std::path::{Path, PathBuf};

use clap::ArgMatches;
use foremain_adapters::t3code;
use serde_json::Value;

use super::{FileChange, json_after, parse_json_or_empty, read_opt, refuse, run_changes};

/// What install says after the change: how Codex threads get the hooks.
const CODEX_NOTE: &str = "\nT3 Code reads its settings file when it changes: new Claude threads load the plugin. For Codex threads in T3 Code, run `foremain adapter install codex --user --apply` with CODEX_HOME set to the Codex instance's home (~/.codex unless the instance names one), then approve the hooks with Codex's /hooks.";

/// T3 Code's home: `--t3-home`, else `$T3CODE_HOME`, else `~/.t3`.
fn t3_home(vm: &ArgMatches) -> Result<PathBuf, String> {
    if let Some(h) = vm.try_get_one::<String>("t3-home").ok().flatten() {
        return Ok(PathBuf::from(h));
    }
    match std::env::var_os("T3CODE_HOME").filter(|h| !h.is_empty()) {
        Some(h) => Ok(PathBuf::from(h)),
        None => Ok(super::home_dir()?.join(".t3")),
    }
}

fn settings_path(home: &Path) -> PathBuf {
    home.join("userdata/settings.json")
}

fn plugin_dir() -> Result<PathBuf, String> {
    let home = super::home_dir()?;
    crate::skills_install::t3code_plugin_dir(&home)
        .ok_or_else(|| "neither XDG_DATA_HOME nor HOME is set".to_owned())
}

fn changes(vm: &ArgMatches, install: bool) -> Result<Vec<FileChange>, String> {
    let dir = plugin_dir()?;
    let dir_text = dir.display().to_string();
    t3code::check_dir(&dir_text)?;
    let manifest_path = dir.join(t3code::MANIFEST_FILE);
    let hooks_path = dir.join(t3code::HOOKS_FILE);
    let manifest_before = read_opt(&manifest_path)?;
    let hooks_before = read_opt(&hooks_path)?;
    let mcp_path = dir.join(t3code::MCP_FILE);
    let mcp_before = read_opt(&mcp_path)?;
    let ours = manifest_before.as_deref().is_some_and(t3code::is_ours);
    if (manifest_before.is_some() || hooks_before.is_some() || mcp_before.is_some()) && !ours {
        return Err(format!(
            "{} holds files foremAIn did not write (no `{}` in {})",
            dir.display(),
            t3code::MANIFEST_MARKER,
            t3code::MANIFEST_FILE
        ));
    }
    let settings = settings_path(&t3_home(vm)?);
    let settings_before = read_opt(&settings)?;
    let doc = match &settings_before {
        Some(t) => parse_json_or_empty(&settings, t)?,
        None => Value::Null,
    };
    let doc = if install {
        t3code::install(&doc, &dir_text).map_err(|e| format!("{}: {e}", settings.display()))?
    } else {
        t3code::uninstall(&doc, &dir_text)
    };
    let empty = doc.is_null() || doc.as_object().is_some_and(serde_json::Map::is_empty);
    let settings_after = json_after(settings_before.as_deref(), &doc, install, empty);
    Ok(vec![
        FileChange {
            path: manifest_path,
            before: manifest_before,
            after: install.then(|| t3code::manifest(env!("CARGO_PKG_VERSION"))),
        },
        FileChange {
            path: hooks_path,
            before: hooks_before,
            after: install.then(|| t3code::HOOKS_JSON.to_owned()),
        },
        FileChange {
            path: mcp_path,
            before: mcp_before,
            after: install.then(|| t3code::MCP_JSON.to_owned()),
        },
        FileChange {
            path: settings,
            before: settings_before,
            after: settings_after,
        },
    ])
}

fn status(vm: &ArgMatches, io: &mut crate::repo::Io<'_>) -> u8 {
    let (dir, settings) = match (plugin_dir(), t3_home(vm)) {
        (Ok(d), Ok(h)) => (d, settings_path(&h)),
        (Err(e), _) | (_, Err(e)) => {
            return refuse(
                io.err,
                "status",
                &e,
                "the plugin directory and T3 Code's home come from HOME",
                "set HOME, or pass --t3-home <dir>",
            );
        }
    };
    let manifest = read_opt(&dir.join(t3code::MANIFEST_FILE)).ok().flatten();
    let hooks = read_opt(&dir.join(t3code::HOOKS_FILE)).ok().flatten();
    let mcp = read_opt(&dir.join(t3code::MCP_FILE)).ok().flatten();
    let current = manifest.as_deref() == Some(t3code::manifest(env!("CARGO_PKG_VERSION")).as_str())
        && hooks.as_deref() == Some(t3code::HOOKS_JSON)
        && mcp.as_deref() == Some(t3code::MCP_JSON);
    crate::say!(
        io.out,
        "{}: plugin {}",
        dir.display(),
        match (&manifest, current) {
            (_, true) => "current",
            (Some(_), false) => "out of date (re-run install)",
            (None, _) => "not written",
        }
    );
    let doc = read_opt(&settings)
        .ok()
        .flatten()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .unwrap_or(Value::Null);
    let rows = t3code::status(&doc, &dir.display().to_string());
    if rows.is_empty() {
        crate::say!(
            io.out,
            "{}: no Claude instance names the plugin",
            settings.display()
        );
    }
    for (id, on) in &rows {
        crate::say!(
            io.out,
            "{}: Claude instance {id}: {}",
            settings.display(),
            if *on {
                "loads the plugin"
            } else {
                "does not load the plugin"
            }
        );
    }
    u8::from(!(current && !rows.is_empty() && rows.iter().all(|(_, on)| *on)))
}

/// Run `adapter <verb> t3code`.
pub(super) fn run(verb: &str, vm: &ArgMatches, apply: bool, io: &mut crate::repo::Io<'_>) -> u8 {
    if verb == "status" {
        return status(vm, io);
    }
    let install = verb == "install";
    match changes(vm, install) {
        Ok(ch) => run_changes(
            verb,
            t3code::HARNESS,
            &ch,
            apply,
            if install { CODEX_NOTE } else { "" },
            io,
        ),
        Err(e) => refuse(
            io.err,
            verb,
            &e,
            "foremAIn changes only files it can parse and its own plugin directory, and never replaces one",
            "fix or move the file, or pass --t3-home <dir> for another T3 Code home, then re-run",
        ),
    }
}

/// After `uninstall --apply`: remove the plugin directory's own folders
/// once the skills are gone, when nothing else is in them.
pub(super) fn remove_empty_dirs() {
    if let Ok(dir) = plugin_dir() {
        let _ = std::fs::remove_dir(dir.join("skills"));
        let _ = std::fs::remove_dir(&dir);
    }
}
