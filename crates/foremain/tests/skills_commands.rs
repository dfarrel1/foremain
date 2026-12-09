//! Every `foremain` command a skill tells an agent to run is built, or the
//! same paragraph says it is designed. A skill that names an unbuilt command
//! sends the agent to a stub that prints "designed, not built" and exits 2.

use std::path::{Path, PathBuf};

fn skill_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            skill_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "md") {
            out.push(p);
        }
    }
}

/// The command path a mention names: the group, and the verb when the
/// group has verbs and the next word is one of them.
fn command_path(words: &[&str]) -> Option<Vec<&'static str>> {
    let first = *words.first()?;
    let g = foremain::COMMANDS.iter().find(|g| g.name == first)?;
    match words.get(1).and_then(|w| g.verbs.iter().find(|v| *v == w)) {
        Some(v) => Some(vec![g.name, v]),
        None => Some(vec![g.name]),
    }
}

/// True when the path, or for a bare group any of its verbs, is built.
fn built(path: &[&'static str]) -> bool {
    if foremain::is_built(path) {
        return true;
    }
    let [group] = path else { return false };
    foremain::COMMANDS
        .iter()
        .find(|g| g.name == *group)
        .is_some_and(|g| g.verbs.iter().any(|v| foremain::is_built(&[group, v])))
}

/// Each `foremain ...` mention in a line: the words after `foremain` up to
/// the first that is not a plain command word.
fn mentions(line: &str) -> Vec<Vec<&str>> {
    let mut out = Vec::new();
    let mut rest = line;
    while let Some(i) = rest.find("foremain ") {
        let before = rest[..i].chars().next_back();
        rest = &rest[i + "foremain ".len()..];
        // `foremain` as a word, not the tail of another name.
        if before.is_some_and(|c| c.is_ascii_alphanumeric() || c == '-' || c == '/') {
            continue;
        }
        let words: Vec<&str> = rest
            .split_whitespace()
            .take(2)
            .take_while(|w| !w.is_empty() && w.chars().all(|c| c.is_ascii_lowercase() || c == '-'))
            .collect();
        if !words.is_empty() {
            out.push(words);
        }
    }
    out
}

#[test]
fn skills_name_only_built_commands() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../skills");
    let mut files = Vec::new();
    skill_files(&root, &mut files);
    files.sort();
    assert_ne!(files.len(), 0, "no skill files under {}", root.display());
    let mut bad = Vec::new();
    for f in &files {
        let text = std::fs::read_to_string(f).unwrap();
        // Paragraphs, so a command split across two lines is still seen.
        let mut start = 0;
        let mut para: Vec<&str> = Vec::new();
        let lines: Vec<&str> = text.lines().chain(std::iter::once("")).collect();
        for (n, line) in lines.iter().enumerate() {
            if !line.trim().is_empty() {
                if para.is_empty() {
                    start = n + 1;
                }
                para.push(line.trim());
                continue;
            }
            let joined = para.join(" ");
            para.clear();
            if joined.contains("designed") {
                continue;
            }
            for words in mentions(&joined) {
                let Some(path) = command_path(&words) else {
                    continue;
                };
                if !built(&path) {
                    bad.push(format!(
                        "{}:{start}: `foremain {}` is not built; build it, or say in that paragraph that it is designed",
                        f.strip_prefix(&root).unwrap().display(),
                        path.join(" ")
                    ));
                }
            }
        }
    }
    assert_eq!(bad.len(), 0, "\n{}", bad.join("\n"));
}

#[test]
fn mention_parsing() {
    assert_eq!(
        mentions("run `foremain track start x` then foremain bus post"),
        vec![vec!["track", "start"], vec!["bus", "post"]]
    );
    assert_eq!(
        mentions("the foremain-wasm crate and dfarrel1/foremain repo").len(),
        0
    );
    assert_eq!(command_path(&["loop", "run"]), Some(vec!["loop", "run"]));
    assert_eq!(command_path(&["track", "nonsense"]), Some(vec!["track"]));
    assert_eq!(command_path(&["notacommand"]), None);
    assert!(built(&["track", "start"]));
    assert!(built(&["asks"]));
    assert!(built(&["loop", "run"]));
    assert!(!built(&["instructions", "render"]));
}
