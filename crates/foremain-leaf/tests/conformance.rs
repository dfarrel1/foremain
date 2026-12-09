//! The conformance corpus (docs/foreleaf.md section 3): pages that must pass
//! `check` and pages that must be refused with the code their name starts
//! with. Each passing page is rebuilt from `source/` to the same bytes, and
//! read to the data, controls and digest its `.json` names.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use foremain_leaf::{build, digest, errors, page};
use serde_json::Value;

fn corpus(dir: &str) -> Vec<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/leaf-conformance")
        .join(dir);
    let mut out: Vec<PathBuf> = fs::read_dir(&root)
        .unwrap_or_else(|e| panic!("{}: {e}", root.display()))
        .map(|e| e.unwrap().path())
        .collect();
    out.sort();
    out
}

fn stem(p: &Path) -> String {
    p.file_stem().unwrap().to_string_lossy().into_owned()
}

#[test]
fn passing_pages_check_clean_and_read_as_their_expectation() {
    let pages: Vec<PathBuf> = corpus("pass")
        .into_iter()
        .filter(|p| p.extension().is_some_and(|e| e == "html"))
        .collect();
    assert_eq!(pages.len(), 4, "approve, choose, report, hand-written");
    for p in pages {
        let src = fs::read_to_string(&p).unwrap();
        let report = page::check(&src);
        assert!(report.ok, "{}: {:?}", p.display(), report.refusals);

        let expect: Value =
            serde_json::from_str(&fs::read_to_string(p.with_extension("json")).unwrap()).unwrap();
        assert_eq!(digest(src.as_bytes()), expect["digest"], "{}", p.display());
        let read = page::read(&src).unwrap();
        assert_eq!(read.data, expect["data"], "{}", p.display());
        let controls: Vec<Value> = read
            .manifest
            .controls
            .iter()
            .map(|c| serde_json::json!({"id": c.id, "kind": c.kind}))
            .collect();
        assert_eq!(
            Value::Array(controls),
            expect["controls"],
            "{}",
            p.display()
        );
    }
}

#[test]
fn passing_pages_rebuild_from_their_source_to_the_same_bytes() {
    let source = |name: &str| {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/leaf-conformance/source")
            .join(name)
    };
    for p in corpus("pass")
        .into_iter()
        .filter(|p| p.extension().is_some_and(|e| e == "html"))
    {
        let name = stem(&p);
        let built = if let Some(template) = build::template(&name) {
            let data: Value =
                serde_json::from_str(&fs::read_to_string(source(&format!("{name}.json"))).unwrap())
                    .unwrap();
            build::from_template(template, &data).unwrap()
        } else {
            let src = fs::read_to_string(source(&format!("{name}.html"))).unwrap();
            build::hand_written(&src, false).unwrap()
        };
        assert!(
            built == fs::read_to_string(&p).unwrap(),
            "{}: rebuilding from source/ gives different bytes",
            p.display()
        );
    }
}

#[test]
fn refused_pages_give_exactly_the_code_in_their_name() {
    let mut seen = BTreeSet::new();
    for p in corpus("refuse") {
        let name = stem(&p);
        let code = &name[..8];
        let report = page::check(&fs::read_to_string(&p).unwrap());
        let codes: BTreeSet<&str> = report.refusals.iter().map(|r| r.code).collect();
        assert_eq!(codes, BTreeSet::from([code]), "{}", p.display());
        seen.insert(code.to_owned());
    }
    // Every code `check` gives has a page, except LEAF-040 (a page over
    // 2 MiB), which the next test makes in memory.
    let page_codes: BTreeSet<String> = errors::catalogue()
        .into_iter()
        .map(|e| e.code)
        .filter(|c| c.as_str() < "LEAF-040")
        .collect();
    assert_eq!(seen, page_codes);
}

#[test]
fn a_page_over_two_mib_is_refused() {
    let src = fs::read_to_string(corpus("pass")[0].clone()).unwrap();
    let big = src.replacen(
        "</body>",
        &format!("<!-- {} -->\n</body>", "x".repeat(foremain_leaf::MAX_PAGE)),
        1,
    );
    let codes: Vec<&str> = page::check(&big).refusals.iter().map(|r| r.code).collect();
    assert_eq!(codes, ["LEAF-040"]);
}
