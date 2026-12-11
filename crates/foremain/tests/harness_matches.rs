//! What foremAIn knows about a harness is in its adapter's spec
//! (`foremain_adapters::HarnessSpec`); commands ask the spec instead of
//! matching on harness names. This lists the files under `foremain/src` and
//! `foremain-bus/src` that still match or compare harness names, with how
//! many lines each has. A file may lose lines, never gain them, and no other
//! file may start. When a count falls, lower it here.
//!
//! A line counts when, outside comments and the file's `#[cfg(test)]`
//! module, it has a harness name in quotes or a `Harness::` variant as a
//! match arm (`"codex" =>`, `("codex", n) =>`, `Some("codex") =>`), an
//! alternative (`"gemini" | "pi"`, `| Harness::Pi`), a comparison (`==` or
//! `!=` either side) or a `matches!` pattern.

use std::collections::BTreeMap;
use std::path::Path;

use foremain_adapters::Harness;
use regex::Regex;

/// Files that still match on harness names, how many lines, and why.
const ALLOWED: &[(&str, usize)] = &[
    // CLI subcommand dispatch per harness; moves into the adapters in A4.
    ("adapter_cmd.rs", 8),
    // Account usage (`claude -p /usage`) and sign-in names
    // (`.claude.json`) are read for Claude Code accounts only.
    ("sessions/accounts.rs", 2),
    // Account rooms are built from Claude Code accounts only (their usage is
    // the only usage read).
    ("sessions/limits.rs", 1),
    // The inchworm review picks an account only for Claude Code, the only
    // harness whose account usage is read.
    ("review/mod.rs", 1),
    // Claude Code sessions are listed from their own live session files;
    // the registry lists the other harnesses' sessions.
    ("sessions/collect.rs", 1),
    ("peripheral/collect.rs", 2),
    // Project memory (`projects/<slug>/memory`) is a Claude Code store; the
    // fleet compares the folders of Claude Code sessions to read it.
    ("peripheral/fleet.rs", 2),
    // Handoff moves a live Claude Code session in tmux; no other harness has
    // one.
    ("sessions/handoff.rs", 1),
    // Per-harness readers of the configuration directories transcripts sit
    // under (all Claude Code accounts; CODEX_HOME and PI_CODING_AGENT_DIR
    // only when absolute); an exhaustive match, so a new harness does not
    // compile until it has an arm.
    ("sessions/ctx.rs", 4),
    // Skills directories per harness; moves to the spec in PR #140.
    ("skills_install.rs", 2),
];

/// The pattern of a line that matches or compares harness names.
fn pattern() -> Regex {
    let names = Harness::ALL.map(|h| regex::escape(h.name())).join("|");
    let variants = Harness::ALL.map(|h| format!("{h:?}")).join("|");
    let alts = [
        format!(r#""({names})"\)*\s*(=>|\|)"#),
        format!(r#"\(\s*"({names})"\s*,[^)]*\)\s*=>"#),
        format!(r#"(==|!=)\s*"({names})""#),
        format!(r#""({names})"\s*(==|!=)"#),
        format!(r"Harness::({variants})\)*\s*(=>|\||==|!=)"),
        format!(r"(\||==|!=)\s*Harness::({variants})\b"),
        format!(r#"matches!\([^,]*,\s*("({names})"|Harness::)"#),
    ];
    Regex::new(
        &alts
            .iter()
            .map(|a| format!("(?:{a})"))
            .collect::<Vec<_>>()
            .join("|"),
    )
    .unwrap()
}

/// The lines of `text` that `re` finds, outside comments and the test
/// module.
fn matches(text: &str, re: &Regex) -> usize {
    let tests = Regex::new(r"#\[cfg\(test\)\]\s*mod ").unwrap();
    let code = tests.find(text).map_or(text, |m| &text[..m.start()]);
    code.lines()
        .filter(|l| !l.trim_start().starts_with("//") && re.is_match(l))
        .count()
}

fn count(dir: &Path, root: &Path, re: &Regex, out: &mut BTreeMap<String, usize>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            count(&p, root, re, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            let n = matches(&std::fs::read_to_string(&p).unwrap(), re);
            if n > 0 {
                let rel = p.strip_prefix(root).unwrap().to_string_lossy().into_owned();
                out.insert(rel, n);
            }
        }
    }
}

#[test]
fn the_pattern_finds_each_shape_and_skips_tests_and_comments() {
    let re = pattern();
    for hit in [
        r#"        "codex" => vec!["#,
        r#"        ("claude-code", n) => home.join(n),"#,
        r#"        Some("pi") => 1,"#,
        r#"        "gemini" | "antigravity" => run(),"#,
        r#"    if harness == "codex" {"#,
        r#"    if "hermes" != h {"#,
        r#"        Harness::Codex => vec![],"#,
        r#"        Harness::Gemini | Harness::Antigravity => Vec::new(),"#,
        r#"    let x = h == Harness::ClaudeCode;"#,
        r#"    matches!(run.harness, "codex")"#,
    ] {
        assert_eq!(matches(hit, &re), 1, "{hit}");
    }
    for miss in [
        r#"    harness: "claude-code".into(),"#,
        r#"    .value_parser(["codex", "claude-code"])"#,
        r#"    .unwrap_or("claude-code");"#,
        r#"    transcripts_of(ctx, Harness::Codex)"#,
        r#"    // if harness == "codex" {"#,
        r#"    if harness == "codexx" {"#,
        "#[cfg(test)]\nmod tests {\n    if h == \"codex\" {}\n}",
    ] {
        assert_eq!(matches(miss, &re), 0, "{miss}");
    }
}

#[test]
fn harness_name_matches_only_shrink() {
    let re = pattern();
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut found = BTreeMap::new();
    for src in ["foremain/src", "foremain-bus/src"] {
        let root = crates.join(src);
        let mut here = BTreeMap::new();
        count(&root, &root, &re, &mut here);
        let bus = src.starts_with("foremain-bus");
        found.extend(here.into_iter().map(|(f, n)| {
            let f = if bus { format!("foremain-bus/{f}") } else { f };
            (f, n)
        }));
    }
    let allowed: BTreeMap<String, usize> =
        ALLOWED.iter().map(|(f, n)| ((*f).to_owned(), *n)).collect();
    let mut wrong = Vec::new();
    for (f, n) in &found {
        match allowed.get(f) {
            None => wrong.push(format!(
                "{f}: {n} new line(s) matching on harness names; ask the harness's spec (foremain_adapters::HarnessSpec)"
            )),
            Some(a) if n > a => wrong.push(format!(
                "{f}: {n} lines matching on harness names, up from {a}; ask the spec for the new ones"
            )),
            Some(a) if n < a => wrong.push(format!(
                "{f}: {n} lines matching on harness names, down from {a}; lower its entry in ALLOWED"
            )),
            Some(_) => {}
        }
    }
    for f in allowed.keys().filter(|f| !found.contains_key(*f)) {
        wrong.push(format!(
            "{f}: no harness-name matches left; remove its entry from ALLOWED"
        ));
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
