//! `foremain adapter`: Codex CLI wiring: `.codex/hooks.json` and the `AGENTS.md` block.
//!
//! What `hooks.json` should hold is decided in `foremain_adapters::codex`;
//! this finds Codex's home, reads the files, adds the managed instruction
//! block, and prints status.

use foremain_adapters::codex;

use super::{
    FileChange, Path, PathBuf, agents_change, agents_status, file_status, home_dir, read_state,
    say_status,
};

pub(super) const CODEX_HOOKS: &str = codex::PROJECT_HOOKS_FILE;

/// What Codex asks before foremAIn's hooks run. foremAIn never bypasses it.
pub(super) const CODEX_TRUST_NOTE: &str = "Codex runs these hooks only after you trust them: start codex and approve them with /hooks (a project's hooks also need the project trusted). foremAIn never passes --dangerously-bypass-hook-trust.";
pub(super) const AGENTS_MD: &str = "AGENTS.md";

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
        None => Ok(codex_home()?.join(codex::USER_HOOKS_FILE)),
    }
}

/// The changes `install` (or `uninstall`) makes: `hooks.json`, then, in a
/// repository, `AGENTS.md`. User-level install writes no instruction block
/// (skills reach Codex through ~/.agents/skills).
pub(super) fn codex_changes(root: Option<&Path>, install: bool) -> Result<Vec<FileChange>, String> {
    let hooks = read_state(codex_hooks_path(root)?)?;
    let mut changes = vec![codex::hooks_change(&hooks, install)?];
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
    let mut ok = say_status(&file_status(hooks_path, codex::hooks_status), io);
    if let Some(r) = root {
        ok &= agents_status(r, "codex", io);
    }
    crate::say!(
        io.out,
        "codex: hook format targeted: Codex {}; {}",
        codex::TARGET_VERSION,
        CODEX_TRUST_NOTE
    );
    u8::from(!ok)
}
