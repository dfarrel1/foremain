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
//!
//! What the plugin files and the settings should hold, and the status lines,
//! are decided in `foremain_adapters::t3code`; this finds the plugin
//! directory and T3 Code's home, reads the files, and prints.

use std::path::{Path, PathBuf};

use clap::ArgMatches;
use foremain_adapters::{FileState, t3code};

use super::{FileChange, read_opt, read_state, refuse, run_changes, say_status};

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
    home.join(t3code::SETTINGS_FILE)
}

fn plugin_dir() -> Result<PathBuf, String> {
    let home = super::home_dir()?;
    crate::skills_install::t3code_plugin_dir(&home)
        .ok_or_else(|| "neither XDG_DATA_HOME nor HOME is set".to_owned())
}

/// The changes `install` (or `uninstall`) makes: the plugin directory's
/// manifest, hooks and MCP files, then T3 Code's settings.
fn changes(vm: &ArgMatches, install: bool) -> Result<Vec<FileChange>, String> {
    let dir = plugin_dir()?;
    let dir_text = dir.display().to_string();
    t3code::check_dir(&dir_text)?;
    let manifest = read_state(dir.join(t3code::MANIFEST_FILE))?;
    let hooks = read_state(dir.join(t3code::HOOKS_FILE))?;
    let mcp = read_state(dir.join(t3code::MCP_FILE))?;
    let mut changes = t3code::plugin_changes(
        &dir,
        &manifest,
        &hooks,
        &mcp,
        install,
        env!("CARGO_PKG_VERSION"),
    )?;
    let settings = read_state(settings_path(&t3_home(vm)?))?;
    changes.push(t3code::settings_change(&settings, &dir_text, install)?);
    Ok(changes)
}

/// The file at `path` as read; one that cannot be read counts as absent.
fn read_or_absent(path: PathBuf) -> FileState {
    let text = read_opt(&path).ok().flatten();
    FileState { path, text }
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
    let plugin = t3code::plugin_status(
        &dir,
        &read_or_absent(dir.join(t3code::MANIFEST_FILE)),
        &read_or_absent(dir.join(t3code::HOOKS_FILE)),
        &read_or_absent(dir.join(t3code::MCP_FILE)),
        env!("CARGO_PKG_VERSION"),
    );
    let mut ok = say_status(&plugin, io);
    let settings = t3code::settings_status(&read_or_absent(settings), &dir.display().to_string());
    ok &= say_status(&settings, io);
    u8::from(!ok)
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
