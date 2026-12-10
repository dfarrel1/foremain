//! `foremain adapter`: The `AGENTS.md` managed block that the Codex, pi and Hermes adapters share.

use super::{AGENTS_MD, FileChange, Path, instructions, read_opt};

/// The `AGENTS.md` managed block change for `harness` in `root`.
pub(super) fn agents_change(
    root: &Path,
    harness: &str,
    install: bool,
) -> Result<FileChange, String> {
    let agents = root.join(AGENTS_MD);
    let before = read_opt(&agents)?;
    let text = before.clone().unwrap_or_default();
    let after = if install {
        Some(
            instructions::upsert(&text, &instructions::block(harness))
                .map_err(|e| format!("{}: {e}", agents.display()))?,
        )
    } else {
        let r = instructions::remove(&text).map_err(|e| format!("{}: {e}", agents.display()))?;
        match &before {
            None => None,
            Some(_) if r.trim().is_empty() => None,
            Some(_) => Some(r),
        }
    };
    Ok(FileChange {
        path: agents,
        before,
        after,
    })
}

/// One status line for the `AGENTS.md` block; true when current.
pub(super) fn agents_status(root: &Path, harness: &str, io: &mut crate::repo::Io<'_>) -> bool {
    let agents = root.join(AGENTS_MD);
    let want = instructions::block(harness);
    let text = read_opt(&agents).ok().flatten();
    let up_to_date =
        format!("managed block out of date (re-run: foremain adapter install {harness} --apply)");
    let line = match text.as_deref().map(instructions::current) {
        Some(Some(b)) if b == want => "managed block current",
        Some(Some(_)) => up_to_date.as_str(),
        Some(None) => "no managed block",
        None => "absent",
    };
    crate::say!(io.out, "{}: {line}", agents.display());
    line == "managed block current"
}
