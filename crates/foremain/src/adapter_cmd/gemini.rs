//! `foremain adapter`: Gemini CLI and Antigravity wiring: their settings hooks and instruction files.

use super::{
    AGENTS_MD, FileChange, Path, PathBuf, Value, instructions, parse_hooks, pretty, read_opt,
};

pub(super) const GEMINI_SETTINGS: &str = ".gemini/settings.json";
pub(super) const GEMINI_MD: &str = "GEMINI.md";
pub(super) const ANTIGRAVITY_HOOKS: &str = ".agents/hooks.json";

pub(super) fn parse_json_or_empty(p: &Path, text: &str) -> Result<Value, String> {
    if text.trim().is_empty() {
        return Ok(serde_json::json!({}));
    }
    parse_hooks(p, text)
}

pub(super) fn home_dir() -> Result<PathBuf, String> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| "HOME is not set".to_owned())
}

pub(super) fn json_after(
    before: Option<&str>,
    doc: &Value,
    install: bool,
    empty: bool,
) -> Option<String> {
    let unchanged = before
        .and_then(|b| serde_json::from_str::<Value>(b).ok())
        .is_some_and(|b| b == *doc);
    match before {
        Some(b) if unchanged => Some(b.to_owned()),
        _ if !install && empty => None,
        _ => Some(pretty(doc)),
    }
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

pub(super) fn gemini_changes(
    root: Option<&Path>,
    install: bool,
) -> Result<Vec<FileChange>, String> {
    let settings_path = match root {
        Some(r) => r.join(GEMINI_SETTINGS),
        None => home_dir()?.join(GEMINI_SETTINGS),
    };
    let before = read_opt(&settings_path)?;
    let mut doc = match &before {
        Some(t) => parse_json_or_empty(&settings_path, t)?,
        None => serde_json::json!({}),
    };
    if install {
        foremain_adapters::gemini::merge_ours(&mut doc)
            .map_err(|e| format!("{}: {e}", settings_path.display()))?;
    } else {
        foremain_adapters::gemini::strip_ours(&mut doc);
    }
    let empty = doc.as_object().is_some_and(serde_json::Map::is_empty);
    let after = json_after(before.as_deref(), &doc, install, empty);
    let mut changes = vec![FileChange {
        path: settings_path,
        before,
        after,
    }];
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
    let mut ok = true;
    match read_opt(&settings_path) {
        Ok(Some(t)) => match parse_json_or_empty(&settings_path, &t) {
            Ok(doc) => {
                let (have, lack) = foremain_adapters::gemini::wired_events(&doc);
                crate::say!(
                    io.out,
                    "{}: {} of {} events wired{}",
                    settings_path.display(),
                    have.len(),
                    have.len() + lack.len(),
                    if lack.is_empty() {
                        String::new()
                    } else {
                        format!(" (missing: {})", lack.join(", "))
                    }
                );
                ok &= lack.is_empty();
            }
            Err(e) => {
                crate::say!(io.out, "{e}");
                ok = false;
            }
        },
        Ok(None) => {
            crate::say!(io.out, "{}: absent", settings_path.display());
            ok = false;
        }
        Err(e) => {
            crate::say!(io.out, "{e}");
            ok = false;
        }
    }
    if let Some(r) = root {
        let md = r.join(GEMINI_MD);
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
        ok &= line == "managed block current";
        crate::say!(io.out, "{}: {line}", md.display());
    }
    u8::from(!ok)
}

/// The text `install` prints about a person's `"enabled": false`.
pub(super) fn antigravity_disabled_note(
    d: foremain_adapters::antigravity::Disabled,
    user: bool,
) -> String {
    use foremain_adapters::antigravity::Disabled;
    let scope = if user { " --user" } else { "" };
    match d {
        Disabled::No => String::new(),
        Disabled::Kept => format!(
            "\nwarning: foremAIn's hooks in this file are turned off (\"enabled\": false) and stay off: agy runs none of them, so no guard, bus delivery or cold start reaches agy sessions.\nfix: foremain adapter install antigravity{scope} --force-enable --apply"
        ),
        Disabled::Cleared => {
            "\nnote: foremAIn's hooks were turned off (\"enabled\": false); --force-enable turns them back on.".into()
        }
    }
}

pub(super) fn antigravity_changes(
    root: Option<&Path>,
    install: bool,
    force_enable: bool,
) -> Result<(Vec<FileChange>, String), String> {
    let hooks_path = match root {
        Some(r) => r.join(ANTIGRAVITY_HOOKS),
        None => home_dir()?.join(".gemini/config/hooks.json"),
    };
    let before = read_opt(&hooks_path)?;
    let mut doc = match &before {
        Some(t) => parse_json_or_empty(&hooks_path, t)?,
        None => serde_json::json!({}),
    };
    let mut note = String::new();
    if install {
        let d = foremain_adapters::antigravity::merge_hooks(&mut doc, force_enable)
            .map_err(|e| format!("{}: {e}", hooks_path.display()))?;
        note = antigravity_disabled_note(d, root.is_none());
    } else {
        foremain_adapters::antigravity::strip_hooks(&mut doc);
    }
    let empty = doc.as_object().is_some_and(serde_json::Map::is_empty);
    let after = json_after(before.as_deref(), &doc, install, empty);
    let mut changes = vec![FileChange {
        path: hooks_path,
        before,
        after,
    }];
    if let Some(r) = root {
        changes.push(managed_md_change(
            r.join(AGENTS_MD),
            "antigravity",
            install,
        )?);
    } else {
        let mcp_path = home_dir()?.join(".gemini/config/mcp_config.json");
        let before = read_opt(&mcp_path)?;
        let mut mcp = match &before {
            Some(t) => parse_json_or_empty(&mcp_path, t)?,
            None => serde_json::json!({}),
        };
        if install {
            foremain_adapters::antigravity::merge_mcp(&mut mcp, "foremain")
                .map_err(|e| format!("{}: {e}", mcp_path.display()))?;
        } else {
            foremain_adapters::antigravity::strip_mcp(&mut mcp);
        }
        let empty = mcp.as_object().is_some_and(serde_json::Map::is_empty);
        let after = json_after(before.as_deref(), &mcp, install, empty);
        changes.push(FileChange {
            path: mcp_path,
            before,
            after,
        });
    }
    Ok((changes, note))
}

pub(super) fn antigravity_status(root: Option<&Path>, io: &mut crate::repo::Io<'_>) -> u8 {
    let hooks_path = match root {
        Some(r) => r.join(ANTIGRAVITY_HOOKS),
        None => match home_dir() {
            Ok(h) => h.join(".gemini/config/hooks.json"),
            Err(e) => {
                crate::say!(io.out, "antigravity: {e}");
                return 1;
            }
        },
    };
    let mut ok = true;
    match read_opt(&hooks_path) {
        Ok(Some(t)) => match parse_json_or_empty(&hooks_path, &t) {
            Ok(doc) => {
                let (have, lack) = foremain_adapters::antigravity::wired_events(&doc);
                crate::say!(
                    io.out,
                    "{}: {} of {} events wired{}",
                    hooks_path.display(),
                    have.len(),
                    have.len() + lack.len(),
                    if lack.is_empty() {
                        String::new()
                    } else {
                        format!(" (missing: {})", lack.join(", "))
                    }
                );
                ok &= lack.is_empty();
                if foremain_adapters::antigravity::enabled(&doc) == Some(false) {
                    let scope = if root.is_none() { " --user" } else { "" };
                    crate::say!(
                        io.out,
                        "{}: turned off (\"enabled\": false): agy runs none of foremAIn's hooks\nfix: foremain adapter install antigravity{scope} --force-enable --apply",
                        hooks_path.display()
                    );
                    ok = false;
                }
            }
            Err(e) => {
                crate::say!(io.out, "{e}");
                ok = false;
            }
        },
        Ok(None) => {
            crate::say!(io.out, "{}: absent", hooks_path.display());
            ok = false;
        }
        Err(e) => {
            crate::say!(io.out, "{e}");
            ok = false;
        }
    }
    if let Some(r) = root {
        let md = r.join(AGENTS_MD);
        let want = instructions::block("antigravity");
        let text = read_opt(&md).ok().flatten();
        let line = match text.as_deref().map(instructions::current) {
            Some(Some(b)) if b == want => "managed block current",
            Some(Some(_)) => {
                "managed block out of date (re-run: foremain adapter install antigravity --apply)"
            }
            Some(None) => "no managed block",
            None => "absent",
        };
        ok &= line == "managed block current";
        crate::say!(io.out, "{}: {line}", md.display());
    } else if let Ok(h) = home_dir() {
        let mcp_path = h.join(".gemini/config/mcp_config.json");
        let wired = read_opt(&mcp_path)
            .ok()
            .flatten()
            .and_then(|t| parse_json_or_empty(&mcp_path, &t).ok())
            .is_some_and(|d| foremain_adapters::antigravity::mcp_wired(&d));
        crate::say!(
            io.out,
            "{}: {}",
            mcp_path.display(),
            if wired {
                "foremain-bus MCP server wired"
            } else {
                "foremain-bus MCP server absent"
            }
        );
        ok &= wired;
    }
    u8::from(!ok)
}
