#![allow(clippy::too_many_lines)] // one scenario, read top to bottom
//! Design 39.9 and 39.5 C4: team membership follows the organization's
//! identity. A team whose directory names a GitHub organization admits
//! only its active members, and `team check-members` reports each person
//! against it. GitHub is answered by a stand-in `gh` that replays recorded
//! answers of `GET /orgs/{org}/memberships/{user}`: an active member, a
//! login that is not a member (404), and a token not authorized for the
//! organization's SAML single sign-on (403).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// GitHub's answer for an active member, as recorded (trimmed).
const ACTIVE: &str = r#"{"url":"https://api.github.com/orgs/acme/memberships/alice-gh","state":"active","role":"member","organization_url":"https://api.github.com/orgs/acme","user":{"login":"alice-gh","type":"User"}}"#;

fn fake_gh(dir: &Path) {
    let script = format!(
        r#"#!/bin/sh
case "$*" in
  "api orgs/acme/memberships/alice-gh") echo '{ACTIVE}' ;;
  "api orgs/acme/memberships/bob-gh") echo "gh: Not Found (HTTP 404)" >&2; exit 1 ;;
  "api orgs/acme/memberships/carol-gh") echo "gh: Resource protected by organization SAML enforcement. You must grant your Personal Access token access to this organization. (HTTP 403)" >&2; exit 1 ;;
  *) echo "unexpected: $*" >&2; exit 2 ;;
esac
"#
    );
    let p = dir.join("gh");
    fs::write(&p, script).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    }
}

fn person(handle: &str, party: &str, login: Option<&str>) -> serde_json::Value {
    let mut p = serde_json::json!({"handle": handle, "party": party, "authority_fingerprint": format!("sha256:{party}")});
    if let Some(l) = login {
        p["forge_logins"] = serde_json::json!({"github": l});
    }
    p
}

fn run(home: &Path, bin: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_foremain"))
        .args(args)
        .env_clear()
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_STATE_HOME", home.join("state"))
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env(
            "PATH",
            format!(
                "{}:{}",
                bin.display(),
                std::env::var("PATH").unwrap_or_default()
            ),
        )
        .current_dir(home)
        .output()
        .unwrap()
}

#[test]
fn membership_follows_the_organization() {
    let t = tempfile::tempdir().unwrap();
    let home = t.path();
    let bin = home.join("bin");
    fs::create_dir_all(&bin).unwrap();
    fake_gh(&bin);
    let state: PathBuf = home.join("state-repo");
    fs::create_dir_all(state.join("team")).unwrap();
    let st = state.to_str().unwrap();
    let directory = |people: Vec<serde_json::Value>| {
        serde_json::json!({
            "schema_version": 1, "team": "acme", "admins": ["alice"],
            "people": people, "machines": [], "spaces": [],
            "organization": {"forge": "github", "name": "acme"}
        })
        .to_string()
    };
    fs::write(
        state.join("team/directory.json"),
        directory(vec![
            person("alice", "party-a", Some("alice-gh")),
            person("bob", "party-b", Some("bob-gh")),
            person("carol", "party-c", Some("carol-gh")),
            person("dan", "party-d", None),
        ]),
    )
    .unwrap();

    let o = run(
        home,
        &bin,
        &["team", "check-members", "--state", st, "--json"],
    );
    assert_eq!(
        o.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    let state_of = |h: &str| {
        v["people"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["handle"] == h)
            .unwrap()
            .clone()
    };
    assert_eq!(state_of("alice")["state"], "member");
    assert_eq!(state_of("bob")["state"], "not a member");
    let carol = state_of("carol");
    assert_eq!(carol["state"], "unknown", "{carol}");
    assert!(
        carol["detail"].as_str().unwrap().contains("single sign-on"),
        "{carol}"
    );
    assert_eq!(state_of("dan")["state"], "no login");

    // With only members it passes.
    fs::write(
        state.join("team/directory.json"),
        directory(vec![person("alice", "party-a", Some("alice-gh"))]),
    )
    .unwrap();
    let o = run(home, &bin, &["team", "check-members", "--state", st]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stdout));
    assert!(String::from_utf8_lossy(&o.stdout).contains("alice (alice-gh): member"));

    // Admitting someone who is not a member, or names no login, is refused
    // before anything is written.
    let request = |login: Option<&str>| {
        let p = home.join("request.json");
        fs::write(
            &p,
            serde_json::json!({
                "schema_version": 1,
                "team": "acme",
                "person": person("bob", "party-b", login),
                "machine": {"party": "party-b", "key_id": "k_1", "certificate_name": "party-b.host-b", "endpoints": []}
            })
            .to_string(),
        )
        .unwrap();
        p
    };
    let before = fs::read_to_string(state.join("team/directory.json")).unwrap();
    let r = request(Some("bob-gh"));
    let o = run(
        home,
        &bin,
        &["team", "admit", r.to_str().unwrap(), "--state", st],
    );
    assert!(!o.status.success());
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains("not an active member of github:acme"), "{err}");
    let r = request(None);
    let o = run(
        home,
        &bin,
        &["team", "admit", r.to_str().unwrap(), "--state", st],
    );
    assert!(!o.status.success());
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains("--forge-login github=<login>"), "{err}");
    assert_eq!(
        fs::read_to_string(state.join("team/directory.json")).unwrap(),
        before,
        "a refused admit changed the directory"
    );
}
