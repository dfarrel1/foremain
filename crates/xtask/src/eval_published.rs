//! `cargo xtask eval-published`: fail when a published skill eval score in
//! the README's "Skill evals" section has a delta below zero, so a release
//! never ships a skill measured to make the agent worse (design 15.5,
//! 18.2). The README table is the published record; this reads it, rather
//! than a second copy that could disagree with it.

use std::path::Path;

/// The README section the published scores live in.
const SECTION: &str = "## Skill evals";

/// One published row: its first cell (the skill) and its delta.
#[derive(Debug, PartialEq)]
pub struct Row {
    pub skill: String,
    pub delta: f64,
}

fn cells(line: &str) -> Vec<String> {
    let t = line.trim();
    let t = t.strip_prefix('|').unwrap_or(t);
    let t = t.strip_suffix('|').unwrap_or(t);
    t.split('|').map(|c| c.trim().to_owned()).collect()
}

fn is_separator(line: &str) -> bool {
    cells(line)
        .iter()
        .all(|c| !c.is_empty() && c.chars().all(|ch| matches!(ch, '-' | ':')))
}

/// Every row of every table with a `Delta` column in the section. A delta
/// that does not parse as a number is an error: a gate that cannot read its
/// input fails.
pub fn rows(readme: &str) -> Result<Vec<Row>, String> {
    let start = readme
        .lines()
        .position(|l| l.trim() == SECTION)
        .ok_or_else(|| format!("no \"{SECTION}\" section"))?;
    let mut out = Vec::new();
    let mut delta_col: Option<usize> = None;
    for line in readme.lines().skip(start + 1) {
        if line.starts_with("## ") {
            break;
        }
        if !line.trim_start().starts_with('|') {
            delta_col = None;
            continue;
        }
        let row = cells(line);
        match delta_col {
            None => delta_col = row.iter().position(|c| c.eq_ignore_ascii_case("delta")),
            Some(_) if is_separator(line) => {}
            Some(i) => {
                let raw = row.get(i).map_or("", String::as_str);
                let delta: f64 = raw
                    .trim_start_matches('+')
                    .replace('\u{2212}', "-")
                    .parse()
                    .map_err(|_| format!("{}: delta {raw:?} is not a number", row[0]))?;
                out.push(Row {
                    skill: row[0].clone(),
                    delta,
                });
            }
        }
    }
    if out.is_empty() {
        return Err(format!("no table with a Delta column under \"{SECTION}\""));
    }
    Ok(out)
}

pub fn check(readme: &str) -> Result<String, String> {
    let rows = rows(readme).map_err(|e| {
        format!("eval-published: {e}\nwhy: a release gate that cannot read the published scores must not pass\nfix: keep the scores in README.md under \"{SECTION}\" in a table with a Delta column")
    })?;
    let bad: Vec<String> = rows
        .iter()
        .filter(|r| r.delta < 0.0)
        .map(|r| format!("{}: delta {:+.2}", r.skill, r.delta))
        .collect();
    if bad.is_empty() {
        Ok(format!(
            "eval-published: {} published rows, every delta at or above zero",
            rows.len()
        ))
    } else {
        Err(format!(
            "eval-published: a published skill makes the agent worse:\n  {}\nwhy: a release must not ship a skill whose measured effect is negative (design 15.5)\nfix: change the skill and re-run its cases until the delta is at or above zero, or take its row out of the published table and mark the skill experimental in the README",
            bad.join("\n  ")
        ))
    }
}

pub fn main(root: &Path) -> Result<String, String> {
    let readme =
        std::fs::read_to_string(root.join("README.md")).map_err(|e| format!("README.md: {e}"))?;
    check(&readme)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = "# x\n\n## Skill evals\n\nText.\n\n| Skill | Cases | With skill | Without | Delta | Measured |\n|---|---|---|---|---|---|\n| bus | 3 | 0.78 | 0.33 | +0.44 | 4 December 2026 |\n| inchworm | 2 | 0.79 | 0.66 | +0.13 | 5 December 2026 |\n| All 14 | 14 | 0.73 | 0.46 | +0.27 | |\n\n## Documentation\n\n| Delta | x |\n|---|---|\n| -9 | y |\n";

    #[test]
    fn positive_deltas_pass_and_later_sections_are_not_read() {
        assert_eq!(
            check(GOOD),
            Ok("eval-published: 3 published rows, every delta at or above zero".into())
        );
    }

    #[test]
    fn a_negative_delta_fails_naming_the_skill() {
        let bad = GOOD.replace("+0.13", "-0.38");
        let err = check(&bad).unwrap_err();
        assert!(err.contains("inchworm: delta -0.38"), "{err}");
        assert!(err.contains("fix:"), "{err}");
    }

    #[test]
    fn a_minus_sign_counts_as_negative() {
        let bad = GOOD.replace("+0.13", "\u{2212}0.10");
        assert!(check(&bad).unwrap_err().contains("inchworm: delta -0.10"));
    }

    #[test]
    fn zero_passes() {
        assert!(check(&GOOD.replace("+0.13", "0.00")).is_ok());
    }

    #[test]
    fn an_unreadable_delta_fails() {
        let bad = GOOD.replace("+0.13", "n/a");
        assert!(check(&bad).unwrap_err().contains("is not a number"));
    }

    #[test]
    fn a_missing_section_or_table_fails() {
        assert!(
            check("# x\n")
                .unwrap_err()
                .contains("no \"## Skill evals\" section")
        );
        assert!(
            check("## Skill evals\n\nNo table.\n")
                .unwrap_err()
                .contains("no table with a Delta column")
        );
    }

    #[test]
    fn every_table_in_the_section_is_read() {
        let two = GOOD.replace(
            "\n\n## Documentation",
            "\n\n| Model | Delta |\n|---|---|\n| haiku | -0.05 |\n\n## Documentation",
        );
        assert!(check(&two).unwrap_err().contains("haiku: delta -0.05"));
    }

    #[test]
    fn the_repository_readme_passes() {
        main(&crate::workspace_root()).unwrap();
    }
}
