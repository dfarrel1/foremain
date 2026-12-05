//! Corrections become mechanisms (design 15.6): the `closeout` skill makes
//! every close-out list each correction the person made and the mechanism
//! it produced, or "none" and the reason, and its report template carries
//! that table. These are the instructions agents run; this keeps them.

use std::path::Path;

fn read(rel: &str) -> String {
    let root = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."));
    std::fs::read_to_string(root.join(rel)).unwrap()
}

#[test]
fn the_closeout_skill_asks_for_each_correction_and_its_mechanism() {
    let skill = read("skills/closeout/SKILL.md");
    let description = skill
        .lines()
        .find_map(|l| l.strip_prefix("description:"))
        .expect("frontmatter description");
    assert!(
        description.contains("list each correction the person made and the mechanism it produced"),
        "the description is what makes a harness load the part: {description}"
    );
    let part = skill
        .split("## 2. Corrections become mechanisms")
        .nth(1)
        .and_then(|rest| rest.split("\n## ").next())
        .expect("part 2 of the skill");
    assert!(part.contains("| Correction | Mechanism |"), "{part}");
    assert!(part.contains("\"none\" and the reason"), "{part}");
    for kind in [
        "hook",
        "lint or CI check",
        "instruction-file line",
        "memory entry",
        "loose end",
    ] {
        assert!(
            part.contains(kind),
            "mechanism kind {kind:?} missing: {part}"
        );
    }
    assert!(
        skill.contains("4. **Corrections and mechanisms**"),
        "the report lists the table"
    );
}

#[test]
fn the_report_template_has_the_corrections_section() {
    let page = read("skills/closeout/report-template.html");
    assert!(page.contains("<section aria-label=\"Corrections and mechanisms\">"));
    assert!(page.contains("MECHANISM"), "a row names the mechanism");
}
