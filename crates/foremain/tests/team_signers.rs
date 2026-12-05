#![allow(clippy::too_many_lines)] // one scenario, read top to bottom
//! Design 39.9: the state repo's allowed signers are built from the SSH
//! signing keys the directory's people publish on the organization's
//! forge, and follow every membership change. GitHub is a stand-in `gh`
//! that answers the organization's memberships and each login's
//! `ssh_signing_keys` with keys this test makes.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// A fresh ed25519 key pair; returns the private key's path and the public
/// key as `<type> <base64>`.
fn keypair(dir: &Path, name: &str) -> (PathBuf, String) {
    let p = dir.join(name);
    let o = Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-C", name, "-f"])
        .arg(&p)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let public = fs::read_to_string(p.with_extension("pub")).unwrap();
    let mut f = public.split_whitespace();
    (p, format!("{} {}", f.next().unwrap(), f.next().unwrap()))
}

/// A stand-in `gh`: every login is an active member of acme, and
/// `published` gives each login's signing keys.
fn fake_gh(bin: &Path, published: &[(&str, Option<&str>)]) {
    let mut cases = String::new();
    for (login, key) in published {
        cases.push_str(&format!(
            "  \"api orgs/acme/memberships/{login}\") echo '{{\"state\":\"active\",\"role\":\"member\"}}' ;;\n"
        ));
        let body = key.map_or_else(
            || "[]".to_owned(),
            |k| format!("[{{\"id\":1,\"key\":\"{k} {login}@laptop\",\"title\":\"laptop\"}}]"),
        );
        cases.push_str(&format!(
            "  \"api users/{login}/ssh_signing_keys\") echo '{body}' ;;\n"
        ));
    }
    let script = format!(
        "#!/bin/sh\ncase \"$*\" in\n{cases}  *) echo \"unexpected: $*\" >&2; exit 2 ;;\nesac\n"
    );
    let p = bin.join("gh");
    fs::write(&p, script).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    }
}

fn person(handle: &str, party: &str, login: &str) -> serde_json::Value {
    serde_json::json!({
        "handle": handle, "party": party,
        "authority_fingerprint": format!("sha256:{party}"),
        "forge_logins": {"github": login}
    })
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

fn git(dir: &Path, args: &[&str]) -> Output {
    Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap()
}

/// The commit at HEAD verifies against the allowed signers at HEAD.
fn head_verifies(state: &Path) -> bool {
    let signers = state.join("allowed_signers");
    git(
        state,
        &[
            "-c",
            &format!("gpg.ssh.allowedSignersFile={}", signers.display()),
            "verify-commit",
            "HEAD",
        ],
    )
    .status
    .success()
}

#[test]
fn allowed_signers_follow_the_directory_s_forge_logins() {
    let t = tempfile::tempdir().unwrap();
    let home = t.path();
    let bin = home.join("bin");
    let keys = home.join("keys");
    fs::create_dir_all(&bin).unwrap();
    fs::create_dir_all(&keys).unwrap();
    let (alice_private, alice) = keypair(&keys, "alice");
    let (_, bob) = keypair(&keys, "bob");
    let (_, carol) = keypair(&keys, "carol");
    let (_, old_bob) = keypair(&keys, "old-bob");
    let everyone = [
        ("alice-gh", Some(alice.as_str())),
        ("bob-gh", Some(bob.as_str())),
        ("carol-gh", Some(carol.as_str())),
    ];
    fake_gh(&bin, &everyone);

    // A state repo whose admin signs with alice's key, and whose allowed
    // signers were written by hand: alice, and a key bob no longer uses.
    let state = home.join("state-repo");
    let st = state.to_str().unwrap();
    fs::create_dir_all(state.join("team")).unwrap();
    for args in [
        vec!["init", "-q", "-b", "main"],
        vec!["config", "user.name", "Alice"],
        vec!["config", "user.email", "alice@example.org"],
        vec!["config", "gpg.format", "ssh"],
        vec!["config", "user.signingkey", alice_private.to_str().unwrap()],
    ] {
        assert!(git(&state, &args).status.success());
    }
    fs::write(
        state.join("foremain.state.yaml"),
        "schema_version: 1\nscope: team\n",
    )
    .unwrap();
    let hand_made = format!("alice {alice}\nbob {old_bob}\n");
    fs::write(state.join("allowed_signers"), &hand_made).unwrap();
    fs::write(
        state.join("team/directory.json"),
        serde_json::json!({
            "schema_version": 1, "team": "acme", "admins": ["alice"],
            "people": [person("alice", "party-a", "alice-gh"), person("bob", "party-b", "bob-gh")],
            "machines": [], "spaces": [],
            "organization": {"forge": "github", "name": "acme"}
        })
        .to_string(),
    )
    .unwrap();
    assert!(git(&state, &["add", "."]).status.success());
    assert!(
        git(&state, &["commit", "-q", "-S", "-m", "team acme"])
            .status
            .success()
    );

    // A dry run shows each person's keys and changes nothing.
    let o = run(home, &bin, &["team", "signers", "--state", st]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(out.contains("bob (bob-gh): 1 key(s), +1 -1"), "{out}");
    assert!(out.contains("dry run"), "{out}");
    assert_eq!(
        fs::read_to_string(state.join("allowed_signers")).unwrap(),
        hand_made
    );

    // A list without the key this checkout signs with is refused: the next
    // change to the state repo could not be verified.
    fake_gh(&bin, &[("alice-gh", None), ("bob-gh", Some(bob.as_str()))]);
    let o = run(home, &bin, &["team", "signers", "--state", st, "--apply"]);
    assert!(!o.status.success());
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains("signing key"), "{err}");
    assert_eq!(
        fs::read_to_string(state.join("allowed_signers")).unwrap(),
        hand_made
    );
    fake_gh(&bin, &everyone);

    // Applied: every person's published keys, and only those; the commit
    // verifies against the file it wrote.
    let o = run(home, &bin, &["team", "signers", "--state", st, "--apply"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let built = fs::read_to_string(state.join("allowed_signers")).unwrap();
    assert!(
        built.starts_with("# Built by foremain team signers"),
        "{built}"
    );
    assert!(built.contains(&format!("alice namespaces=\"git\" {alice}")));
    assert!(built.contains(&format!("bob namespaces=\"git\" {bob}")));
    assert!(
        !built.contains(&old_bob),
        "a key bob does not publish stayed"
    );
    assert!(head_verifies(&state));

    // Removing a person removes their keys in the same signed commit.
    let o = run(home, &bin, &["team", "remove", "bob", "--state", st]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let after = fs::read_to_string(state.join("allowed_signers")).unwrap();
    assert!(!after.contains(&bob), "{after}");
    let changed =
        String::from_utf8_lossy(&git(&state, &["show", "--name-only", "--format=", "HEAD"]).stdout)
            .into_owned();
    assert!(changed.contains("allowed_signers") && changed.contains("team/directory.json"));
    assert!(head_verifies(&state));

    // Admitting a person adds the keys they publish.
    let request = home.join("carol.json");
    fs::write(
        &request,
        serde_json::json!({
            "schema_version": 1, "team": "acme",
            "person": person("carol", "party-c", "carol-gh"),
            "machine": {"party": "party-c", "key_id": "k_c", "certificate_name": "party-c.host-c", "endpoints": []}
        })
        .to_string(),
    )
    .unwrap();
    let o = run(
        home,
        &bin,
        &["team", "admit", request.to_str().unwrap(), "--state", st],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let after = fs::read_to_string(state.join("allowed_signers")).unwrap();
    assert!(
        after.contains(&format!("carol namespaces=\"git\" {carol}")),
        "{after}"
    );
    assert!(head_verifies(&state));
}
