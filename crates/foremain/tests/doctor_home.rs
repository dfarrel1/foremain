//! Design 39.8 and 39.5 C6: `foremain doctor` names, by class and path, the
//! personal material in the home it runs in, without reading it; a warning
//! by default and a failure once `security.isolation: required` is set.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

fn doctor(home: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_foremain"))
        .args(["doctor", "--json"])
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("XDG_STATE_HOME", home.join(".local/state"))
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .current_dir(home)
        .output()
        .unwrap()
}

fn check(o: &Output) -> serde_json::Value {
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    v["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "home.isolation")
        .cloned()
        .expect("a home.isolation check")
}

fn put(home: &Path, rel: &str, text: &str) {
    let p = home.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
}

#[test]
fn a_personal_home_is_named_by_class_and_never_read() {
    let t = tempfile::tempdir().unwrap();
    let home = t.path();
    assert_eq!(check(&doctor(home))["status"], "ok");

    // An empty history file is not history.
    put(home, ".bash_history", "");
    assert_eq!(check(&doctor(home))["status"], "ok");

    let secret = "MARKER_SECRET_CONTENT";
    put(
        home,
        ".zsh_history",
        &format!(": 1:0;export TOKEN={secret}\n"),
    );
    put(
        home,
        ".aws/credentials",
        &format!("[default]\naws_secret_access_key = {secret}\n"),
    );
    put(home, ".kube/config", secret);
    put(home, ".docker/config.json", secret);
    put(home, ".netrc", secret);
    put(home, ".npmrc", secret);
    put(home, ".ssh/id_ed25519", secret);
    put(home, ".ssh/id_ed25519.pub", "ssh-ed25519 AAAA public");
    let o = doctor(home);
    assert!(o.status.success(), "a warning failed doctor");
    let c = check(&o);
    assert_eq!(c["status"], "warn", "{c}");
    let what = c["what"].as_str().unwrap();
    for part in [
        "shell history (.zsh_history)",
        "cloud credentials (.aws/credentials)",
        "kubeconfig (.kube/config)",
        "container registry login (.docker/config.json)",
        "netrc (.netrc)",
        "package registry tokens (.npmrc)",
        "ssh private key (.ssh/id_ed25519)",
    ] {
        assert!(what.contains(part), "{part} missing from {what}");
    }
    assert!(
        !what.contains(".pub"),
        "a public key is not a credential: {what}"
    );
    assert!(!what.contains(".bash_history"), "{what}");
    let all = String::from_utf8_lossy(&o.stdout);
    assert!(!all.contains(secret), "doctor printed file contents");

    put(
        home,
        ".config/foremain/config.yaml",
        "security:\n  isolation: required\n",
    );
    let o = doctor(home);
    assert_eq!(check(&o)["status"], "fail");
    assert!(!o.status.success(), "a required isolation passed doctor");
}
