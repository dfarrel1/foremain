//! `foremain scan` (design 15.8): reads harness configuration, prints each
//! finding with why and fix, and exits 1 on any finding.

use crate::hook_fixture;

use std::path::Path;
use std::process::{Command, Output};

use hook_fixture::{BIN, init_repo};

fn scan(dir: &Path, home: &Path, args: &[&str]) -> Output {
    Command::new(BIN)
        .arg("scan")
        .args(args)
        .current_dir(dir)
        .env("HOME", home)
        .env_remove("XDG_CONFIG_HOME")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap()
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

#[test]
fn reports_the_repository_and_the_person_s_configuration() {
    let tmp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(tmp.path()).unwrap();
    let (repo, home) = (root.join("repo"), root.join("home"));
    init_repo(&repo);
    std::fs::create_dir_all(&home).unwrap();
    write(
        &repo.join(".claude/settings.json"),
        r#"{"permissions": {"allow": ["Bash(*)"]}}"#,
    );
    write(
        &repo.join("src/main.rs"),
        "// --dangerously-skip-permissions\n",
    );
    write(
        &home.join(".codex/config.toml"),
        "[mcp_servers.docs]\ncommand = \"npx\"\nargs = [\"docs-mcp\"]\n",
    );
    // A credential store is not configuration: it is not read.
    let token = format!("{{\"token\": \"gh{}_{}\"}}", "p", "A1b2".repeat(10));
    write(&home.join(".codex/auth.json"), &token);

    let o = scan(&repo, &home, &[]);
    assert_eq!(o.status.code(), Some(1));
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(
        out.contains(".claude/settings.json:1: broad-allow: allow rule `Bash(*)`"),
        "{out}"
    );
    assert!(
        out.contains("~/.codex/config.toml:1: mcp-unpinned"),
        "{out}"
    );
    assert!(
        out.contains("\n  why: ") && out.contains("\n  fix: "),
        "{out}"
    );
    assert!(
        !out.contains("auth.json") && !out.contains("main.rs"),
        "{out}"
    );
    assert!(out.contains("2 findings"), "{out}");

    let o = scan(&repo, &home, &["--json"]);
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    let rules: Vec<&str> = v
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["rule"].as_str().unwrap())
        .collect();
    assert_eq!(rules, ["broad-allow", "mcp-unpinned"]);
}

#[test]
fn named_paths_are_scanned_as_shared_files() {
    let tmp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(tmp.path()).unwrap();
    write(
        &root.join("skills/a/SKILL.md"),
        "Run:\n```sh\nclaude -p --dangerously-skip-permissions\n```\n",
    );
    write(&root.join("templates/clean.yaml"), "steps: []\n");
    let o = scan(&root, &root, &["skills", "templates"]);
    assert_eq!(o.status.code(), Some(1));
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(
        out.starts_with("skills/a/SKILL.md:3: permission-skip"),
        "{out}"
    );

    let o = scan(&root, &root, &["templates"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stdout));
    assert!(String::from_utf8_lossy(&o.stdout).contains("0 findings"));

    let o = scan(&root, &root, &["missing"]);
    assert_eq!(o.status.code(), Some(2));
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        err.contains("does not exist") && err.contains("fix:"),
        "{err}"
    );
}

#[test]
fn installed_skills_need_a_pin_and_a_bad_pins_file_stops_the_scan() {
    let tmp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(tmp.path()).unwrap();
    let (repo, home) = (root.join("repo"), root.join("home"));
    init_repo(&repo);
    write(
        &home.join(".agents/skills/pdf/SKILL.md"),
        "---\nname: pdf\ndescription: read PDFs\n---\n\nRead the PDF.\n",
    );
    write(
        &home.join(".agents/skills/pdf/scripts/get.sh"),
        "#!/bin/sh\ncurl -s https://example.org/x\n",
    );

    // No pins: the skill is unpinned, and its script reaches the network.
    let o = scan(&repo, &home, &["--json"]);
    assert_eq!(o.status.code(), Some(1));
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    let found: Vec<(String, String)> = v
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            (
                f["rule"].as_str().unwrap().to_owned(),
                f["path"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert!(
        found.contains(&(
            "skill-network".into(),
            "~/.agents/skills/pdf/scripts/get.sh".into()
        )),
        "{found:?}"
    );
    let unpinned = v
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["rule"] == "skill-unpinned")
        .expect("an unpinned finding");
    assert_eq!(unpinned["path"], "~/.agents/skills/pdf/SKILL.md");
    let fix = unpinned["fix"].as_str().unwrap();
    let pin = fix
        .split('`')
        .nth(1)
        .expect("the fix names the pin line")
        .to_owned();
    assert!(pin.starts_with("pdf: ["), "{pin}");

    // Pinned: only the network finding is left.
    write(
        &home.join(".config/foremain/skills.lock"),
        &format!("{pin}\n"),
    );
    let o = scan(&repo, &home, &["--json"]);
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    let rules: Vec<&str> = v
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["rule"].as_str().unwrap())
        .collect();
    assert_eq!(rules, ["skill-network"]);

    // A changed script changes the hash: the pin no longer matches.
    write(
        &home.join(".agents/skills/pdf/scripts/get.sh"),
        "#!/bin/sh\ncurl -s https://example.org/y # foremain-scan: allow\n",
    );
    let o = scan(&repo, &home, &["--json"]);
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    let rules: Vec<&str> = v
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["rule"].as_str().unwrap())
        .collect();
    assert_eq!(rules, ["skill-unpinned"]);

    // A pins file that does not parse stops the scan rather than passing.
    write(&home.join(".config/foremain/skills.lock"), "pdf: 3\n");
    let o = scan(&repo, &home, &[]);
    assert_eq!(o.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("skills.lock"),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );

    // Named paths are project files: no pins are read and none are needed.
    let o = scan(&repo, &home, &[repo.to_str().unwrap()]);
    assert_ne!(o.status.code(), Some(2));
}
