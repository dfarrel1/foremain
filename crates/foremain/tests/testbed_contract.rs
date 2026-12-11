//! The adapter contract, proven by a harness that exists only in tests:
//! `testbed` (feature `test-harness` of `foremain-core` and
//! `foremain-adapters`). Adding it took its adapter module and `SPEC`, one
//! `Harness` variant with its name, its arm in `spec()`, its golden files
//! and the per-harness test lists; the golden, parity and `adapter`
//! (`adapter_contract.rs`) suites then run it as they run every harness.
//!
//! These tests hold the rest: the feature reaches this crate's test binary,
//! no manifest can turn it on in a normal build, and no other source file
//! names the test harness.

mod hook_fixture;

use std::path::{Path, PathBuf};

use hook_fixture::{Env, Fixture};
use serde_json::json;

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// `foremain hook --harness testbed` reads Claude Code-shaped input in the
/// test binary: a harmless call passes, destructive git is refused with
/// Claude Code's exit 2 and its fix instructions.
#[test]
fn the_test_binary_runs_the_testbed_hook() {
    let f = Fixture::for_harness("testbed");
    let env = Env::default();
    assert_eq!(f.bash(&f.plain, "git status", &env), "allow");
    assert_eq!(f.bash(&f.plain, "git reset --hard", &env), "deny");

    let input = json!({
        "session_id": "testbed",
        "cwd": f.plain,
        "hook_event_name": "PreToolUse",
        "tool_name": "Bash",
        "tool_input": {"command": "git push --force origin main"},
    });
    let o = f.hook("tool.before", &f.plain, &input, &env);
    assert_eq!(o.status.code(), Some(2));
    assert_eq!(String::from_utf8_lossy(&o.stdout), "");
    hook_fixture::assert_fix_instructions(&String::from_utf8_lossy(&o.stderr));
    let audit = std::fs::read_to_string(f.state.join("foremain/audit.jsonl")).unwrap();
    assert!(audit.contains(r#""harness":"testbed""#), "{audit}");
}

/// Each line of a manifest that names `test-harness`, outside comments,
/// with the table it is in.
fn feature_lines(manifest: &Path) -> Vec<(String, String)> {
    let text = std::fs::read_to_string(manifest).unwrap();
    let mut table = String::new();
    let mut found = Vec::new();
    for line in text.lines() {
        let code = line.split('#').next().unwrap_or("").trim();
        if code.starts_with('[') {
            code.trim_matches(['[', ']']).clone_into(&mut table);
        } else if code.contains("test-harness") {
            found.push((table.clone(), code.to_owned()));
        }
    }
    found
}

/// The feature is declared in core and adapters, enabled only by
/// `foremain`'s `[dev-dependencies]`, and is in no `default` feature and no
/// `[dependencies]` table anywhere in the workspace: `cargo build`,
/// `cargo install` and release builds never have the test harness.
#[test]
fn only_foremain_dev_dependencies_turn_the_test_harness_on() {
    let root = workspace();
    let mut manifests = vec![PathBuf::from("Cargo.toml")];
    for e in std::fs::read_dir(root.join("crates")).unwrap().flatten() {
        let m = e.path().join("Cargo.toml");
        if m.is_file() {
            manifests.push(m.strip_prefix(&root).unwrap().to_path_buf());
        }
    }
    let mut found: Vec<(String, String, String)> = Vec::new();
    for m in &manifests {
        for (table, line) in feature_lines(&root.join(m)) {
            found.push((m.display().to_string(), table, line));
        }
    }
    found.sort();
    let want = [
        (
            "crates/foremain-adapters/Cargo.toml",
            "features",
            r#"test-harness = ["foremain-core/test-harness"]"#,
        ),
        (
            "crates/foremain-core/Cargo.toml",
            "features",
            "test-harness = []",
        ),
        (
            "crates/foremain/Cargo.toml",
            "dev-dependencies",
            r#"foremain-adapters = { workspace = true, features = ["test-harness"] }"#,
        ),
    ]
    .map(|(m, t, l)| (m.to_owned(), t.to_owned(), l.to_owned()));
    assert_eq!(
        found, want,
        "`test-harness` may be declared in foremain-core and foremain-adapters and enabled only in foremain's [dev-dependencies]"
    );
}

/// The source files that may name the test harness (`Testbed`,
/// `"testbed"`, `mod testbed`): its variant and name, its adapter module,
/// the module's declaration, and its `spec()` arm with that file's tests.
const MAY_NAME_TESTBED: &[&str] = &[
    "crates/foremain-adapters/src/harness.rs",
    "crates/foremain-adapters/src/lib.rs",
    "crates/foremain-adapters/src/testbed.rs",
    "crates/foremain-core/src/harness.rs",
];

fn naming_testbed(dir: &Path, root: &Path, out: &mut Vec<String>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            naming_testbed(&p, root, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            let text = std::fs::read_to_string(&p).unwrap();
            if ["Testbed", "\"testbed\"", "mod testbed"]
                .iter()
                .any(|n| text.contains(n))
            {
                out.push(p.strip_prefix(root).unwrap().display().to_string());
            }
        }
    }
}

/// No command, and no other crate, knows the test harness: everything about
/// it is in the places a new harness must touch.
#[test]
fn no_source_outside_the_contract_names_the_test_harness() {
    let root = workspace();
    let mut found = Vec::new();
    for e in std::fs::read_dir(root.join("crates")).unwrap().flatten() {
        let src = e.path().join("src");
        if src.is_dir() {
            naming_testbed(&src, &root, &mut found);
        }
    }
    let extra: Vec<&String> = found
        .iter()
        .filter(|f| !MAY_NAME_TESTBED.contains(&f.as_str()))
        .collect();
    assert_eq!(
        extra,
        Vec::<&String>::new(),
        "only the contract's places may name the test harness"
    );
    for f in MAY_NAME_TESTBED {
        assert!(found.iter().any(|x| x == f), "{f} no longer names it");
    }
}
