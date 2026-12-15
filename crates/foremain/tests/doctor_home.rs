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

fn run(home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_foremain"))
        .args(args)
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

/// Design 39.8 and 39.5 C6: with `security.isolation: required`, the
/// commands that serve, install a background service or join a team refuse
/// on a home that holds personal credentials, naming them and the fix;
/// nothing is written.
#[test]
fn a_required_isolation_refuses_to_serve_install_or_join_on_a_personal_home() {
    let t = tempfile::tempdir().unwrap();
    let home = t.path();
    put(
        home,
        ".config/foremain/config.yaml",
        "security:\n  isolation: required\n",
    );
    let commands: &[&[&str]] = &[
        &[
            "serve",
            "--listen",
            "127.0.0.1:0",
            "--origin",
            "http://127.0.0.1:1",
        ],
        &["serve", "service", "install", "--apply"],
        &["sessions", "keeper", "install", "--apply"],
        &[
            "bus",
            "service",
            "install",
            "--apply",
            "--abusd",
            "/bin/true",
        ],
        &["team", "join", "no-such-invite.json"],
    ];
    // A clean home: none of them is refused for isolation.
    let o = run(home, commands[4]);
    assert!(
        !String::from_utf8_lossy(&o.stderr).contains("security.isolation"),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );

    put(home, ".aws/credentials", "[default]\n");
    put(home, ".ssh/id_ed25519", "key");
    let before = fs::read_dir(home).unwrap().count();
    for args in commands {
        let o = run(home, args);
        let err =
            String::from_utf8_lossy(&o.stderr).into_owned() + &String::from_utf8_lossy(&o.stdout);
        assert!(!o.status.success(), "{args:?} was not refused:\n{err}");
        assert!(
            err.contains("is refused")
                && err.contains("cloud credentials (.aws/credentials)")
                && err.contains("security.isolation: required")
                && err.contains("dedicated OS user or VM"),
            "{args:?}:\n{err}"
        );
    }
    assert!(!home.join(".config/systemd").exists(), "a unit was written");
    assert_eq!(fs::read_dir(home).unwrap().count(), before);
}

/// A user config that does not parse: a command that reads it refuses and
/// exits 1, naming the file, the parse error and the fix; doctor reports it
/// as its own check.
#[test]
fn a_malformed_user_config_refuses_a_command_and_doctor_names_it() {
    let t = tempfile::tempdir().unwrap();
    let home = t.path();
    put(home, ".config/foremain/config.yaml", "team: [unclosed\n");
    let file = home
        .join(".config/foremain/config.yaml")
        .display()
        .to_string();
    let commands: [(&[&str], &str); 2] = [
        (&["team", "join", "no-such-invite.json"], "team join"),
        (&["peripheral", "fleet", "--no-otel"], "peripheral fleet"),
    ];
    for (args, name) in commands {
        let o = run(home, args);
        let err = String::from_utf8_lossy(&o.stderr);
        assert_eq!(o.status.code(), Some(1), "{args:?}:\n{err}");
        assert!(
            err.starts_with(&format!(
                "foremain {name}: the user config cannot be used: {file}: "
            )) && err.contains("\n  why: a command does not run on defaults")
                && err.contains(&format!(
                    "\n  fix: fix {file}, or move it aside to run on the defaults"
                )),
            "{args:?}:\n{err}"
        );
    }
    let o = doctor(home);
    let c = check_id(&o, "config.user");
    assert_eq!(c["status"], "fail", "{c}");
    assert!(c["what"].as_str().unwrap().contains(&file), "{c}");
}

fn check_id(o: &Output, id: &str) -> serde_json::Value {
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    v["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == id)
        .cloned()
        .unwrap_or_else(|| panic!("a {id} check"))
}

fn doctor_in(home: &Path, dir: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_foremain"))
        .args(["doctor", "--json"])
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("XDG_STATE_HOME", home.join(".local/state"))
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .current_dir(dir)
        .output()
        .unwrap()
}

/// Every check carries the fields the report schema requires, and a
/// warning never fails doctor.
fn assert_report(o: &Output) {
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["schema_version"], 1);
    for c in v["checks"].as_array().unwrap() {
        assert!(c["id"].is_string() && c["what"].is_string(), "{c}");
        assert!(
            ["ok", "warn", "fail"].contains(&c["status"].as_str().unwrap()),
            "{c}"
        );
    }
    assert_eq!(o.status.success(), v["ok"].as_bool().unwrap());
}

#[test]
fn repo_adopted_warns_in_a_repo_without_a_marker_and_skips_outside_one() {
    let t = tempfile::tempdir().unwrap();
    let home = t.path().join("home");
    fs::create_dir_all(&home).unwrap();
    let o = doctor_in(&home, &home);
    assert_report(&o);
    let c = check_id(&o, "repo.adopted");
    assert_eq!(c["status"], "ok", "{c}");
    assert!(
        c["what"]
            .as_str()
            .unwrap()
            .contains("not in a git repository"),
        "{c}"
    );

    let repo = t.path().join("repo");
    fs::create_dir_all(&repo).unwrap();
    let g = Command::new("git")
        .args(["init", "-q", "-b", "main"])
        .current_dir(&repo)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .status()
        .unwrap();
    assert!(g.success());
    let o = doctor_in(&home, &repo);
    assert_report(&o);
    assert!(o.status.success(), "a warning failed doctor");
    let c = check_id(&o, "repo.adopted");
    assert_eq!(c["status"], "warn", "{c}");
    assert!(
        c["fix"].as_str().unwrap().starts_with("foremain adopt"),
        "{c}"
    );

    put(&repo, ".foremain.yaml", "schema_version: 2\n");
    let o = doctor_in(&home, &repo);
    let c = check_id(&o, "repo.adopted");
    assert_eq!(c["status"], "ok", "{c}");
}

#[test]
fn harness_wired_warns_until_a_harness_is_wired() {
    let t = tempfile::tempdir().unwrap();
    let home = t.path();
    let o = doctor(home);
    assert_report(&o);
    let c = check_id(&o, "harness.wired");
    assert_eq!(c["status"], "warn", "{c}");
    assert!(
        c["fix"]
            .as_str()
            .unwrap()
            .contains("foremain adapter install <harness>"),
        "{c}"
    );

    let o = run(home, &["adapter", "install", "codex", "--user", "--apply"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let o = doctor(home);
    assert_report(&o);
    let c = check_id(&o, "harness.wired");
    assert_eq!(c["status"], "ok", "{c}");
    assert_eq!(c["what"], "wired: codex", "{c}");

    put(
        home,
        ".claude/settings.json",
        r#"{"enabledPlugins":{"foremain@foremain":true}}"#,
    );
    let c = check_id(&doctor(home), "harness.wired");
    assert_eq!(c["what"], "wired: claude-code, codex", "{c}");
}

#[test]
fn harness_wired_names_pi_once_its_extension_is_installed() {
    let t = tempfile::tempdir().unwrap();
    let home = t.path();
    let o = run(home, &["adapter", "install", "pi", "--apply"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(home.join(".pi/agent/extensions/foremain.ts").is_file());
    let c = check_id(&doctor(home), "harness.wired");
    assert_eq!(c["status"], "ok", "{c}");
    assert_eq!(c["what"], "wired: pi", "{c}");
}
