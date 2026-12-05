//! `cargo xtask eval-coverage`: every skill under `skills/` has at least
//! three eval cases in `evals/`, one of them an over-application case
//! (design 15.5). A case belongs to the skill its first tag names; a case
//! tagged `should-not-fire` is an over-application case.

use std::collections::BTreeMap;
use std::path::Path;

use crate::eval_codex::load_cases;

/// Fewest cases a skill may have.
pub const MIN_CASES: usize = 3;

/// The cases each skill has: how many, and how many are over-application.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Count {
    pub cases: usize,
    pub over: usize,
}

/// Count `cases` (first tag, all tags) against `skills`. Returns the counts
/// per skill and the names of cases whose first tag is no skill.
pub fn count(
    skills: &[String],
    cases: &[(String, Vec<String>)],
) -> (BTreeMap<String, Count>, Vec<String>) {
    let mut counts: BTreeMap<String, Count> = skills
        .iter()
        .map(|s| (s.clone(), Count::default()))
        .collect();
    let mut stray = Vec::new();
    for (name, tags) in cases {
        let skill = tags.first().map_or("", String::as_str);
        match counts.get_mut(skill) {
            Some(c) => {
                c.cases += 1;
                if tags.iter().any(|t| t == "should-not-fire") {
                    c.over += 1;
                }
            }
            None => stray.push(format!("{name} (first tag {skill:?})")),
        }
    }
    (counts, stray)
}

/// One line per skill short of cases.
pub fn gaps(counts: &BTreeMap<String, Count>) -> Vec<String> {
    counts
        .iter()
        .filter(|(_, c)| c.cases < MIN_CASES || c.over == 0)
        .map(|(s, c)| {
            let mut need = Vec::new();
            if c.cases < MIN_CASES {
                need.push(format!("{} of {MIN_CASES} cases", c.cases));
            }
            if c.over == 0 {
                need.push("no over-application case".to_owned());
            }
            format!("{s}: {}", need.join(", "))
        })
        .collect()
}

/// The skill names under `skills/`: each directory holding a `SKILL.md`.
pub fn skill_names(dir: &Path) -> Result<Vec<String>, String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .flatten()
        .filter(|e| e.path().join("SKILL.md").is_file())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    Ok(names)
}

pub fn main(root: &Path) -> Result<String, String> {
    let skills = skill_names(&root.join("skills"))?;
    let cases: Vec<(String, Vec<String>)> = load_cases(&root.join("evals"))?
        .into_iter()
        .map(|c| (c.name, c.tags))
        .collect();
    let (counts, stray) = count(&skills, &cases);
    let mut problems = gaps(&counts);
    problems.extend(stray.iter().map(|s| format!("case names no skill: {s}")));
    if problems.is_empty() {
        Ok(format!(
            "eval-coverage: {} skills, {} cases; each skill has {MIN_CASES} or more cases and an over-application case",
            skills.len(),
            cases.len()
        ))
    } else {
        Err(format!(
            "eval-coverage:\n  {}\nwhy: a skill with no cases has no measured effect, and one with no over-application case is never checked for firing when it should not (design 15.5)\nfix: add cases in evals/<skill>-<case>/case.yaml with the skill as the first tag, one tagged should-not-fire; or make a case's first tag the skill it tests",
            problems.join("\n  ")
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn case(name: &str, tags: &[&str]) -> (String, Vec<String>) {
        (name.into(), tags.iter().map(|t| (*t).into()).collect())
    }

    fn skills(names: &[&str]) -> Vec<String> {
        names.iter().map(|s| (*s).into()).collect()
    }

    #[test]
    fn three_cases_with_one_over_application_pass() {
        let (counts, stray) = count(
            &skills(&["track"]),
            &[
                case("a", &["track", "should-fire"]),
                case("b", &["track", "should-fire", "published"]),
                case("c", &["track", "should-not-fire"]),
            ],
        );
        assert_eq!(stray, Vec::<String>::new());
        assert_eq!(gaps(&counts), Vec::<String>::new());
        assert_eq!(counts["track"], Count { cases: 3, over: 1 });
    }

    #[test]
    fn a_skill_with_no_cases_is_a_gap() {
        let (counts, _) = count(&skills(&["memory"]), &[]);
        assert_eq!(
            gaps(&counts),
            ["memory: 0 of 3 cases, no over-application case"]
        );
    }

    #[test]
    fn three_cases_without_over_application_is_a_gap() {
        let (counts, _) = count(
            &skills(&["bus"]),
            &[
                case("a", &["bus", "should-fire"]),
                case("b", &["bus", "should-fire"]),
                case("c", &["bus", "should-fire"]),
            ],
        );
        assert_eq!(gaps(&counts), ["bus: no over-application case"]);
    }

    #[test]
    fn too_few_cases_with_over_application_is_a_gap() {
        let (counts, _) = count(&skills(&["bus"]), &[case("a", &["bus", "should-not-fire"])]);
        assert_eq!(gaps(&counts), ["bus: 1 of 3 cases"]);
    }

    #[test]
    fn the_over_application_tag_counts_only_for_the_first_tags_skill() {
        let (counts, _) = count(
            &skills(&["bus", "track"]),
            &[case("a", &["track", "bus", "should-not-fire"])],
        );
        assert_eq!(counts["track"].over, 1);
        assert_eq!(counts["bus"], Count::default());
    }

    #[test]
    fn a_case_naming_no_skill_is_reported() {
        let (_, stray) = count(&skills(&["bus"]), &[case("x", &["buss"]), case("y", &[])]);
        assert_eq!(stray, ["x (first tag \"buss\")", "y (first tag \"\")"]);
    }

    #[test]
    fn the_repository_meets_the_gate() {
        let root = crate::workspace_root();
        main(&root).unwrap();
    }
}
