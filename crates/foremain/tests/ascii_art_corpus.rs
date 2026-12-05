//! The text-picture checks against a corpus of real pictures: every file in
//! `ascii-art-corpus/good` passes; every file in `ascii-art-corpus/bad` fails,
//! and breaks the rule its name starts with (`<rule>--<what>.txt`). Files
//! ending `.card.txt` are card art; the rest are diagrams. The bad diagrams
//! are taken from real design documents, renamed. The repository's own
//! README, docs and skills pass too.

use std::path::Path;

use foremain::ascii_art::{self, Mode};

fn corpus(dir: &str) -> Vec<(String, String)> {
    let d = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/ascii-art-corpus")
        .join(dir);
    let mut out: Vec<(String, String)> = std::fs::read_dir(&d)
        .unwrap()
        .map(|e| {
            let p = e.unwrap().path();
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            (name, std::fs::read_to_string(&p).unwrap())
        })
        .collect();
    out.sort();
    assert!(!out.is_empty(), "{}", d.display());
    out
}

fn mode(name: &str) -> Mode {
    if name.ends_with(".card.txt") {
        Mode::Card
    } else {
        Mode::Diagram
    }
}

#[test]
fn every_good_picture_passes() {
    for (name, text) in corpus("good") {
        let fs = ascii_art::check_text(&text, mode(&name));
        assert!(fs.is_empty(), "{name}: {fs:#?}");
    }
}

#[test]
fn every_bad_picture_breaks_the_rule_its_name_gives() {
    for (name, text) in corpus("bad") {
        let rule = name.split("--").next().unwrap();
        let fs = ascii_art::check_text(&text, mode(&name));
        assert!(
            fs.iter().any(|f| f.rule.name() == rule),
            "{name}: wanted a {rule} finding, got {fs:#?}"
        );
    }
}

#[test]
fn the_repository_s_own_documents_pass() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = vec![root.join("README.md")];
    for dir in ["docs", "skills"] {
        let mut stack = vec![root.join(dir)];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().is_some_and(|x| x == "md") {
                    files.push(p);
                }
            }
        }
    }
    for f in files {
        let text = std::fs::read_to_string(&f).unwrap();
        let fs = ascii_art::check_text(&text, Mode::Markdown);
        assert!(fs.is_empty(), "{}: {fs:#?}", f.display());
    }
}
