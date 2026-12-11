//! `foremain adapter`: foremAIn's managed block in a harness's instruction
//! file (`AGENTS.md`, `GEMINI.md`) at a repository's root.

use super::{FileChange, Path, PathBuf, instructions, read_opt};

/// The instruction file pi and Hermes write their block into.
pub(super) const AGENTS_MD: &str = "AGENTS.md";

/// The managed block change for `harness` in the instruction file at `path`.
pub(super) fn managed_change(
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

/// One status line for the managed block in the instruction file at
/// `path`; true when current.
pub(super) fn managed_status(path: &Path, harness: &str, io: &mut crate::repo::Io<'_>) -> bool {
    let want = instructions::block(harness);
    let text = read_opt(path).ok().flatten();
    let up_to_date =
        format!("managed block out of date (re-run: foremain adapter install {harness} --apply)");
    let line = match text.as_deref().map(instructions::current) {
        Some(Some(b)) if b == want => "managed block current",
        Some(Some(_)) => up_to_date.as_str(),
        Some(None) => "no managed block",
        None => "absent",
    };
    crate::say!(io.out, "{}: {line}", path.display());
    line == "managed block current"
}
