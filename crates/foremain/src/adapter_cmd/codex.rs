//! `foremain adapter`: Codex CLI wiring: `.codex/hooks.json` and the `AGENTS.md` block.

use super::{
    FileChange, Path, PathBuf, Value, agents_change, agents_status, apply_change, home_dir, refuse,
    show,
};

pub(super) const CODEX_HOOKS: &str = ".codex/hooks.json";

/// What Codex asks before foremAIn's hooks run. foremAIn never bypasses it.
pub(super) const CODEX_TRUST_NOTE: &str = "Codex runs these hooks only after you trust them: start codex and approve them with /hooks (a project's hooks also need the project trusted). foremAIn never passes --dangerously-bypass-hook-trust.";
pub(super) const AGENTS_MD: &str = "AGENTS.md";

pub(super) fn read_opt(p: &Path) -> Result<Option<String>, String> {
    match std::fs::read_to_string(p) {
        Ok(t) => Ok(Some(t)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("cannot read {}: {e}", p.display())),
    }
}

pub(super) fn pretty(v: &Value) -> String {
    let mut s = serde_json::to_string_pretty(v).unwrap_or_default();
    s.push('\n');
    s
}

pub(super) fn parse_hooks(p: &Path, text: &str) -> Result<Value, String> {
    serde_json::from_str(text).map_err(|e| format!("{} is not valid JSON: {e}", p.display()))
}

/// Codex's home: `$CODEX_HOME`, else `~/.codex`. User-level hooks live in
/// its `hooks.json`.
pub(super) fn codex_home() -> Result<PathBuf, String> {
    match std::env::var_os("CODEX_HOME").filter(|h| !h.is_empty()) {
        Some(h) => Ok(PathBuf::from(h)),
        None => Ok(home_dir()?.join(".codex")),
    }
}

/// The hooks file `codex` install writes: the project's `.codex/hooks.json`,
/// or with `--user` (no `root`) `$CODEX_HOME/hooks.json`.
pub(super) fn codex_hooks_path(root: Option<&Path>) -> Result<PathBuf, String> {
    match root {
        Some(r) => Ok(r.join(CODEX_HOOKS)),
        None => Ok(codex_home()?.join("hooks.json")),
    }
}

pub(super) fn codex_changes(root: Option<&Path>, install: bool) -> Result<Vec<FileChange>, String> {
    let hooks_path = codex_hooks_path(root)?;
    let before = read_opt(&hooks_path)?;
    let mut doc = match &before {
        Some(t) => parse_hooks(&hooks_path, t)?,
        None => serde_json::json!({}),
    };
    if install {
        foremain_adapters::codex::merge_ours(&mut doc)
            .map_err(|e| format!("{}: {e}", hooks_path.display()))?;
    } else {
        foremain_adapters::codex::strip_ours(&mut doc);
    }
    let empty = doc.as_object().is_some_and(|o| {
        o.iter()
            .all(|(k, v)| k == "hooks" && v.as_object().is_some_and(serde_json::Map::is_empty))
    });
    let unchanged = before
        .as_deref()
        .and_then(|b| serde_json::from_str::<Value>(b).ok())
        .is_some_and(|b| b == doc);
    let after = match &before {
        // The content is already right: keep the person's formatting.
        Some(b) if unchanged => Some(b.clone()),
        // Uninstall left nothing but an empty hooks object.
        _ if !install && empty => None,
        _ => Some(pretty(&doc)),
    };
    let mut changes = vec![FileChange {
        path: hooks_path,
        before,
        after,
    }];
    // The instruction block belongs to a repository; user-level install
    // writes none (skills reach Codex through ~/.agents/skills).
    if let Some(r) = root {
        changes.push(agents_change(r, "codex", install)?);
    }
    Ok(changes)
}

pub(super) fn codex_status(root: Option<&Path>, io: &mut crate::repo::Io<'_>) -> u8 {
    let hooks_path = match codex_hooks_path(root) {
        Ok(p) => p,
        Err(e) => {
            crate::say!(io.out, "codex: {e}");
            return 1;
        }
    };
    let mut ok = true;
    match read_opt(&hooks_path) {
        Ok(Some(t)) => match parse_hooks(&hooks_path, &t) {
            Ok(doc) => {
                let (have, lack) = foremain_adapters::codex::wired_events(&doc);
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
        ok &= agents_status(r, "codex", io);
    }
    crate::say!(
        io.out,
        "codex: hook format targeted: Codex {}; {}",
        foremain_adapters::codex::TARGET_VERSION,
        CODEX_TRUST_NOTE
    );
    u8::from(!ok)
}

pub(super) fn run_changes(
    cmd: &str,
    harness: &str,
    changes: &[FileChange],
    apply: bool,
    after_note: &str,
    io: &mut crate::repo::Io<'_>,
) -> u8 {
    let todo: Vec<&FileChange> = changes.iter().filter(|c| c.changed()).collect();
    if todo.is_empty() {
        crate::say!(
            io.out,
            "foremain adapter {cmd} {harness}: nothing to change"
        );
        return 0;
    }
    for c in &todo {
        show(c, io);
    }
    if !apply {
        crate::say!(
            io.out,
            "\ndry run: nothing was changed. To make this change: foremain adapter {cmd} {harness} --apply"
        );
        return 0;
    }
    for c in &todo {
        match apply_change(c) {
            Ok(Some(kept)) => crate::say!(
                io.out,
                "previous {} kept at {}",
                c.path.display(),
                kept.display()
            ),
            Ok(None) => {}
            Err(e) => {
                return refuse(
                    io.err,
                    cmd,
                    &format!("could not write {}", c.path.display()),
                    &e.to_string(),
                    "check the file's permissions and that the state directory is writable, then re-run",
                );
            }
        }
    }
    crate::say!(io.out, "done.{after_note}");
    0
}
