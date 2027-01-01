//! What a newcomer meets in the first minutes: a group named alone does
//! something useful, the help names no document that is missing, and an
//! unset setting says how to set it.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn foremain(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_foremain"))
        .args(args)
        .current_dir(dir)
        .env("HOME", dir)
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("XDG_STATE_HOME")
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CACHE_HOME")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("run foremain")
}

/// An empty repository in a temp directory that is also `HOME`.
fn repo() -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    let ok = Command::new("git")
        .args(["init", "-q"])
        .current_dir(t.path())
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .status()
        .expect("git init");
    assert!(ok.success());
    t
}

/// Each group and the verb it runs when named alone: the one that lists or
/// reports, never one that writes.
const LISTING: &[(&str, &str)] = &[
    ("asks", "list"),
    ("closeout", "check"),
    ("config", "show"),
    ("fleet", "status"),
    ("lane", "list"),
    ("scratch", "report"),
];

#[test]
fn a_group_named_alone_runs_its_listing_verb() {
    let t = repo();
    for (group, verb) in LISTING {
        let alone = foremain(t.path(), &[group]);
        let spelled = foremain(t.path(), &[group, verb]);
        let err = String::from_utf8_lossy(&alone.stderr);
        assert!(
            !err.contains("requires a subcommand"),
            "foremain {group}: {err}"
        );
        assert_eq!(
            alone.status.code(),
            spelled.status.code(),
            "foremain {group}"
        );
        assert_eq!(
            String::from_utf8_lossy(&alone.stdout),
            String::from_utf8_lossy(&spelled.stdout),
            "foremain {group} against foremain {group} {verb}"
        );
    }
}

#[test]
fn a_group_with_a_verb_still_runs_that_verb() {
    let t = repo();
    let o = foremain(t.path(), &["config", "get", "trunk"]);
    assert_eq!(
        o.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&o.stdout).trim(), "main");
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Every `docs/NAME.md` the text contains.
fn doc_paths(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find("docs/") {
        let tail = &rest[i..];
        let end = tail
            .find(|c: char| !(c.is_ascii_alphanumeric() || "/._-".contains(c)))
            .unwrap_or(tail.len());
        let p = tail[..end].trim_end_matches('.');
        if Path::new(p)
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("md"))
        {
            out.push(p.to_owned());
        }
        rest = &tail[end.max(5)..];
    }
    out
}

fn walk(c: &clap::Command, path: &str, out: &mut Vec<(String, String)>) {
    for text in [
        c.get_about(),
        c.get_long_about(),
        c.get_after_help(),
        c.get_before_help(),
    ]
    .into_iter()
    .flatten()
    {
        for d in doc_paths(&text.to_string()) {
            out.push((path.to_owned(), d));
        }
    }
    for a in c.get_arguments() {
        for text in [a.get_help(), a.get_long_help()].into_iter().flatten() {
            for d in doc_paths(&text.to_string()) {
                out.push((format!("{path} --{}", a.get_id()), d));
            }
        }
    }
    for s in c.get_subcommands() {
        walk(s, &format!("{path} {}", s.get_name()), out);
    }
}

#[test]
fn every_document_the_help_names_exists() {
    let mut named = Vec::new();
    walk(&foremain::command(), "foremain", &mut named);
    assert!(!named.is_empty(), "the help names no document at all");
    let root = repo_root();
    let missing: Vec<String> = named
        .iter()
        .filter(|(_, d)| !root.join(d).is_file())
        .map(|(p, d)| format!("{p}: {d}"))
        .collect();
    assert!(
        missing.is_empty(),
        "help names documents that are not in the repository:\n{}",
        missing.join("\n")
    );
}

#[test]
fn an_unset_efforts_file_says_how_to_set_it() {
    let t = tempfile::tempdir().unwrap();
    let o = foremain(t.path(), &["status", "efforts"]);
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains("status.efforts is not set"), "{err}");
    assert!(err.contains("fix: "), "no fix line: {err}");
    assert!(
        err.contains("efforts:"),
        "the fix does not show the setting: {err}"
    );
    assert!(
        !err.contains("(design 50)"),
        "a section number is no instruction: {err}"
    );
}
