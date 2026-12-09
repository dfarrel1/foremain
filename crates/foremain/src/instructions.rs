//! The managed block foremAIn writes into a harness's instruction file
//! (design 4.2, 12): only between `<!-- foremain:begin -->` and
//! `<!-- foremain:end -->`; everything outside the markers is the person's.
//!
//! The block carries the skills index: each shipped skill's name and when to
//! use it, so a harness that reads `AGENTS.md` (Codex CLI, and Gemini CLI,
//! `OpenCode`, pi and Hermes with their adapters) knows the skills exist.

/// Opening marker.
pub const BEGIN: &str = "<!-- foremain:begin -->";
/// Closing marker.
pub const END: &str = "<!-- foremain:end -->";

macro_rules! skill {
    ($name:literal) => {
        (
            $name,
            include_str!(concat!("../../../skills/", $name, "/SKILL.md")),
        )
    };
}

/// Every shipped skill, with its `SKILL.md` text.
pub const SKILLS: &[(&str, &str)] = &[
    skill!("ascii-art"),
    skill!("bus"),
    skill!("closeout"),
    skill!("coldstart"),
    skill!("design-work"),
    skill!("handoff"),
    skill!("inchworm"),
    skill!("inchworm-review"),
    skill!("instruction-frugality"),
    skill!("leaf"),
    skill!("loose-end"),
    skill!("memory"),
    skill!("merge-train"),
    skill!("reviewer"),
    skill!("sessions"),
    skill!("team-lead"),
    skill!("track"),
    skill!("unschmuckify"),
    skill!("visualization"),
];

/// The `description:` of a `SKILL.md` front matter, unquoted.
pub fn description(skill_md: &str) -> Option<String> {
    let body = skill_md.strip_prefix("---\n")?;
    let front = &body[..body.find("\n---")?];
    let line = front.lines().find_map(|l| l.strip_prefix("description:"))?;
    let v = line.trim();
    let v = v
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .map_or_else(|| v.to_owned(), |s| s.replace("\\\"", "\""));
    Some(v)
}

/// The block for `harness`, markers included, ending in a newline.
pub fn block(harness: &str) -> String {
    let mut s = String::new();
    s.push_str(BEGIN);
    s.push('\n');
    s.push_str(&format!(
        "## foremAIn\n\n\
This section is written by `foremain adapter install {harness}` and removed by \
`foremain adapter uninstall {harness}`; edit outside the markers only.\n\n\
- Guards refuse destructive git (`reset --hard`, `clean -f`, force push without lease, \
`branch -D`, discarding checkouts) and, in repos with `.foremain.yaml`, edits in the main \
checkout. Each refusal says how to proceed; the one-shot override is \
`FOREMAIN_ALLOW=<guard-id> <command>`, used only with the person's agreement.\n\
- Work in a track worktree: `foremain track start <name>`; commit with \
`foremain track commit --paths ...`.\n\n\
### Skills\n\n\
Each skill is a `SKILL.md` shipped with foremAIn; `foremain` commands do the work. \
Use a skill when its line below matches the task.\n\n"
    ));
    for (name, text) in SKILLS {
        let d = description(text).unwrap_or_default();
        s.push_str(&format!("- **{name}**: {d}\n"));
    }
    s.push_str(END);
    s.push('\n');
    s
}

/// The byte range of the managed block in `text`, markers and the newline
/// after the end marker included. `Err` when the markers are unbalanced.
fn span(text: &str) -> Result<Option<(usize, usize)>, String> {
    match (text.find(BEGIN), text.find(END)) {
        (None, None) => Ok(None),
        (Some(b), Some(e)) if e > b && text[b + 1..].find(BEGIN).is_none_or(|n| b + 1 + n > e) => {
            let mut end = e + END.len();
            if text[end..].starts_with('\n') {
                end += 1;
            }
            Ok(Some((b, end)))
        }
        _ => Err(format!(
            "the file has an unbalanced or repeated {BEGIN} / {END} pair"
        )),
    }
}

/// `text` with the managed block set to `block` (appended when absent).
pub fn upsert(text: &str, block: &str) -> Result<String, String> {
    Ok(match span(text)? {
        Some((b, e)) => format!("{}{block}{}", &text[..b], &text[e..]),
        None if text.is_empty() => block.to_owned(),
        None => {
            let sep = if text.ends_with("\n\n") {
                ""
            } else if text.ends_with('\n') {
                "\n"
            } else {
                "\n\n"
            };
            format!("{text}{sep}{block}")
        }
    })
}

/// `text` without the managed block (and the blank line before it that
/// [`upsert`] added).
pub fn remove(text: &str) -> Result<String, String> {
    Ok(match span(text)? {
        Some((b, e)) => {
            let head = &text[..b];
            let head = head
                .strip_suffix("\n\n")
                .map_or(head.to_owned(), |h| format!("{h}\n"));
            let head = if head == "\n" { String::new() } else { head };
            format!("{head}{}", &text[e..])
        }
        None => text.to_owned(),
    })
}

/// The managed block currently in `text`, when there is one.
pub fn current(text: &str) -> Option<&str> {
    span(text).ok().flatten().map(|(b, e)| &text[b..e])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_skill_is_indexed_with_its_description() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../skills");
        let mut on_disk: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.path().join("SKILL.md").is_file())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        on_disk.sort();
        let listed: Vec<String> = SKILLS.iter().map(|(n, _)| (*n).to_owned()).collect();
        assert_eq!(
            listed, on_disk,
            "SKILLS must list every skills/<name>/SKILL.md"
        );
        let b = block("codex");
        for (name, text) in SKILLS {
            let d = description(text).unwrap_or_else(|| panic!("{name}: no description"));
            assert!(!d.is_empty() && !d.starts_with('"'), "{name}");
            assert!(b.contains(&format!("- **{name}**: {d}")), "{name}");
        }
    }

    #[test]
    fn upsert_and_remove_round_trip() {
        let b = block("codex");
        let mine = "# Project\n\nRules.\n";
        let with = upsert(mine, &b).unwrap();
        assert!(with.starts_with(mine));
        assert_eq!(current(&with), Some(b.as_str()));
        assert_eq!(upsert(&with, &b).unwrap(), with);
        assert_eq!(remove(&with).unwrap(), mine);
        assert_eq!(upsert("", &b).unwrap(), b);
        assert_eq!(remove(&b).unwrap(), "");
        // Text after the block survives.
        let mid = format!("a\n\n{b}z\n");
        assert_eq!(remove(&mid).unwrap(), "a\nz\n");
        let changed = upsert(&mid, "<!-- foremain:begin -->\nX\n<!-- foremain:end -->\n").unwrap();
        assert_eq!(
            changed,
            "a\n\n<!-- foremain:begin -->\nX\n<!-- foremain:end -->\nz\n"
        );
        assert!(upsert(&format!("{END}\n{BEGIN}\n"), &b).is_err());
        assert!(upsert(&format!("{BEGIN}\n{BEGIN}\n{END}\n"), &b).is_err());
    }
}
