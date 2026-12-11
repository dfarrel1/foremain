//! `foremain adapter`: Gemini CLI and Antigravity wiring: their settings hooks and instruction files.
//!
//! What each file should hold is decided in `foremain_adapters::gemini` and
//! `foremain_adapters::antigravity`; this reads the files, adds the managed
//! instruction block, and prints status.

use foremain_adapters::{FileState, Status, antigravity, gemini};

use super::{FileChange, Path, PathBuf, agents_change, agents_status, instructions, read_opt};

pub(super) use foremain_adapters::files::{json_after, parse_json_or_empty};

pub(super) const GEMINI_SETTINGS: &str = gemini::SETTINGS_FILE;
pub(super) const GEMINI_MD: &str = "GEMINI.md";
pub(super) const ANTIGRAVITY_HOOKS: &str = antigravity::PROJECT_HOOKS_FILE;

pub(super) fn home_dir() -> Result<PathBuf, String> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| "HOME is not set".to_owned())
}

/// The file at `path` as read.
fn read_state(path: PathBuf) -> Result<FileState, String> {
    let text = read_opt(&path)?;
    Ok(FileState { path, text })
}

/// The status `of` the file at `path`; a file that cannot be read fails with
/// the read error as its line.
fn file_status(path: PathBuf, of: impl FnOnce(&FileState) -> Status) -> Status {
    match read_state(path) {
        Ok(f) => of(&f),
        Err(e) => Status {
            lines: vec![e],
            ok: false,
        },
    }
}

/// Print `status`'s lines; true when it is ok.
fn say_status(status: &Status, io: &mut crate::repo::Io<'_>) -> bool {
    for line in &status.lines {
        crate::say!(io.out, "{line}");
    }
    status.ok
}

pub(super) fn managed_md_change(
    path: PathBuf,
    harness: &str,
    install: bool,
) -> Result<FileChange, String> {
    let before = read_opt(&path)?;
    let text = before.clone().unwrap_or_default();
    let after = if install {
        Some(
            instructions::upsert(&text, &instructions::block(harness))
                .map_err(|e| format!("{}: {e}", path.display()))?,
        )
    } else {
        let r = instructions::remove(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        match &before {
            None => None,
            Some(_) if r.trim().is_empty() => None,
            Some(_) => Some(r),
        }
    };
    Ok(FileChange {
        path,
        before,
        after,
    })
}

/// One status line for the managed block in `GEMINI.md` under `root`; true
/// when current.
fn gemini_md_status(root: &Path, io: &mut crate::repo::Io<'_>) -> bool {
    let md = root.join(GEMINI_MD);
    let want = instructions::block("gemini");
    let text = read_opt(&md).ok().flatten();
    let line = match text.as_deref().map(instructions::current) {
        Some(Some(b)) if b == want => "managed block current",
        Some(Some(_)) => {
            "managed block out of date (re-run: foremain adapter install gemini --apply)"
        }
        Some(None) => "no managed block",
        None => "absent",
    };
    crate::say!(io.out, "{}: {line}", md.display());
    line == "managed block current"
}

pub(super) fn gemini_changes(
    root: Option<&Path>,
    install: bool,
) -> Result<Vec<FileChange>, String> {
    let settings_path = match root {
        Some(r) => r.join(GEMINI_SETTINGS),
        None => home_dir()?.join(GEMINI_SETTINGS),
    };
    let settings = read_state(settings_path)?;
    let mut changes = vec![gemini::settings_change(&settings, install)?];
    if let Some(r) = root {
        changes.push(managed_md_change(r.join(GEMINI_MD), "gemini", install)?);
    }
    Ok(changes)
}

pub(super) fn gemini_status(root: Option<&Path>, io: &mut crate::repo::Io<'_>) -> u8 {
    let settings_path = match root {
        Some(r) => r.join(GEMINI_SETTINGS),
        None => match home_dir() {
            Ok(h) => h.join(GEMINI_SETTINGS),
            Err(e) => {
                crate::say!(io.out, "gemini: {e}");
                return 1;
            }
        },
    };
    let mut ok = say_status(&file_status(settings_path, gemini::settings_status), io);
    if let Some(r) = root {
        ok &= gemini_md_status(r, io);
    }
    u8::from(!ok)
}

pub(super) fn antigravity_changes(
    root: Option<&Path>,
    install: bool,
    force_enable: bool,
) -> Result<(Vec<FileChange>, String), String> {
    let hooks_path = match root {
        Some(r) => r.join(ANTIGRAVITY_HOOKS),
        None => home_dir()?.join(antigravity::USER_HOOKS_FILE),
    };
    let hooks = read_state(hooks_path)?;
    let (change, note) = antigravity::hooks_change(&hooks, install, force_enable, root.is_none())?;
    let mut changes = vec![change];
    if let Some(r) = root {
        changes.push(agents_change(r, "antigravity", install)?);
    } else {
        let mcp = read_state(home_dir()?.join(antigravity::USER_MCP_FILE))?;
        changes.push(antigravity::mcp_change(&mcp, install)?);
    }
    Ok((changes, note))
}

pub(super) fn antigravity_status(root: Option<&Path>, io: &mut crate::repo::Io<'_>) -> u8 {
    let hooks_path = match root {
        Some(r) => r.join(ANTIGRAVITY_HOOKS),
        None => match home_dir() {
            Ok(h) => h.join(antigravity::USER_HOOKS_FILE),
            Err(e) => {
                crate::say!(io.out, "antigravity: {e}");
                return 1;
            }
        },
    };
    let user = root.is_none();
    let hooks = file_status(hooks_path, |h| antigravity::hooks_status(h, user));
    let mut ok = say_status(&hooks, io);
    if let Some(r) = root {
        ok &= agents_status(r, "antigravity", io);
    } else if let Ok(h) = home_dir() {
        let path = h.join(antigravity::USER_MCP_FILE);
        let text = read_opt(&path).ok().flatten();
        ok &= say_status(&antigravity::mcp_status(&FileState { path, text }), io);
    }
    u8::from(!ok)
}
