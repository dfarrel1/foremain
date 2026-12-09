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
        .iter()
        .map(|e| e.code.clone())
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

/// docs/foreleaf.md 2.7: `build` and `check` take under 1 s for a 1 MiB page.
/// A bind used to rescan the whole page, which made a page of a few
/// thousand binds take minutes.
#[test]
fn a_one_mib_page_builds_and_checks_in_under_a_second() {
    let sections: Vec<Value> = (0..560)
        .map(|i| {
            serde_json::json!({"heading": format!("Section {i}"), "body": "x".repeat(400),
                "items": (0..10).map(|j| format!("item {i}-{j}")).collect::<Vec<_>>()})
        })
        .collect();
    let data = serde_json::json!({"title": "Big", "sections": sections});
    let t = std::time::Instant::now();
    let page = build::from_template(build::template("report").unwrap(), &data).unwrap();
    let built = t.elapsed();
    assert!(page.len() > 1_000_000, "{} bytes", page.len());
    let t = std::time::Instant::now();
    assert!(page::check(&page).ok);
    let checked = t.elapsed();
    assert!(
        built.as_secs_f64() < 1.0 && checked.as_secs_f64() < 1.0,
        "build {built:?}, check {checked:?}"
    );
}

/// Each refusal used to parse the whole catalogue again, so a page of many
/// refusals took seconds.
#[test]
fn a_page_of_many_refusals_checks_in_under_a_second() {
    let page = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/leaf-conformance/pass/approve.html"),
    )
    .unwrap()
    .replace("</body>", &format!("{}</body>", "<b onx>".repeat(50_000)));
    let t = std::time::Instant::now();
    let report = page::check(&page);
    let checked = t.elapsed();
    assert!(report.refusals.len() >= 50_000);
    assert!(checked.as_secs_f64() < 1.0, "check {checked:?}");
}

/// Found by `fuzz/fuzz_targets/leaf_check.rs`: a hand-written page with no
/// <head> and no </body> was stamped with neither the policy nor the runtime.
#[test]
fn a_page_without_head_or_body_is_stamped_whole() {
    let src = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/leaf-conformance/source/hand-written.html"),
    )
    .unwrap();
    let bare = src
        .replace("<head>\n", "")
        .replace("</head>\n", "")
        .replace("<meta charset=\"utf-8\">\n", "")
        .replace("<body>\n", "")
        .replace("</body>\n", "")
        .replace("</html>\n", "");
    assert!(!bare.contains("<head") && !bare.contains("</body"));
    let stamped = build::hand_written(&bare, false).unwrap();
    let r = page::check(&stamped);
    assert!(r.ok, "{:?}", r.refusals);
}

/// A tag that never reaches its `>` swallows what follows; `check` names it
/// rather than only the runtime it swallowed.
#[test]
fn a_tag_never_closed_is_refused_where_it_starts() {
    let src = fs::read_to_string(corpus("pass")[0].clone()).unwrap();
    for (broken, line_has) in [
        (src.replacen("</h1>", "</h1", 1), "</h1"),
        (
            src.replacen("</script>\n</body>", "</script\n</body>", 1),
            "</script",
        ),
        (format!("{src}<p"), "<p"),
    ] {
        let r = page::check(&broken);
        let f = r
            .refusals
            .iter()
            .find(|f| f.code == "LEAF-001")
            .unwrap_or_else(|| panic!("{line_has}: {:?}", r.refusals));
        assert!(f.message.contains(line_has), "{}", f.message);
    }
}
