//! The command surface, run through the built binary.

use std::process::{Command, Output};

fn foremain(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_foremain"))
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("run foremain")
}

#[test]
fn version_prints_the_crate_version() {
    let o = foremain(&["--version"]);
    assert!(o.status.success());
    assert_eq!(
        String::from_utf8_lossy(&o.stdout).trim(),
        format!("foremain {}", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn every_unbuilt_command_says_so_and_exits_2() {
    let mut count = 0;
    for g in foremain::SURFACE {
        let mut paths: Vec<Vec<&str>> = Vec::new();
        if g.verbs.is_empty() {
            paths.push(vec![g.name]);
        } else {
            for v in g.verbs {
                paths.push(vec![g.name, v]);
            }
        }
        for p in paths {
            if p == ["doctor"]
                || p == ["ci", "no-personal"]
                || foremain::tools::BUILT.contains(&p.as_slice())
            {
                continue;
            }
            let mut args = p.clone();
            args.extend(["--some-flag", "value"]);
            let o = foremain(&args);
            assert_eq!(o.status.code(), Some(2), "{p:?}");
            let err = String::from_utf8_lossy(&o.stderr);
            assert!(
                err.contains(&format!("foremain {}: designed, not built", p.join(" "))),
                "{p:?}: {err}"
            );
            count += 1;
        }
    }
    assert!(count > 40, "surface shrank: {count} stubs");
}

#[test]
fn fun_alone_is_a_stub_too() {
    assert_eq!(foremain(&["fun"]).status.code(), Some(2));
}

#[test]
fn doctor_json_is_a_report() {
    let o = foremain(&["doctor", "--json"]);
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).expect("json");
    assert_eq!(v["schema_version"], 1);
    assert!(
        v["checks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["id"] == "git")
    );
    assert_eq!(o.status.success(), v["ok"].as_bool().unwrap());
}

#[test]
fn no_personal_exits_1_with_file_line() {
    let t = tempfile::tempdir().unwrap();
    std::fs::write(t.path().join("x.md"), "ok\nssh build01.corp\n").unwrap(); // no-personal: allow
    let root = t.path().to_str().unwrap();
    let cfg = tempfile::tempdir().unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_foremain"))
        .args(["ci", "no-personal", "--root", root])
        .env("XDG_CONFIG_HOME", cfg.path())
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stdout).contains("x.md:2: host name: build01.corp")); // no-personal: allow
}

#[test]
fn no_personal_reads_the_needles_file_from_xdg() {
    let t = tempfile::tempdir().unwrap();
    std::fs::write(t.path().join("x.md"), "plain words\n").unwrap();
    let cfg = tempfile::tempdir().unwrap();
    std::fs::create_dir(cfg.path().join("foremain")).unwrap();
    std::fs::write(cfg.path().join("foremain/needles"), "PLAIN\n").unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_foremain"))
        .args(["ci", "no-personal", "--root", t.path().to_str().unwrap()])
        .env("XDG_CONFIG_HOME", cfg.path())
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(1));
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(out.contains("x.md:1: private string: needle #1"), "{out}");
}
