//! Design 39.7: on a fresh install nothing that serves, connects, runs
//! unattended or changes another tool's config is on. A new home with no
//! foremAIn config runs the everyday commands and every install command
//! without `--apply`; afterwards the only files written are foremAIn's own
//! state, and no unit, harness config, git setting, phone device or bus key
//! exists.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_foremain");

fn files(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() && !p.is_symlink() {
                stack.push(p);
            } else {
                out.push(p.strip_prefix(root).unwrap().to_path_buf());
            }
        }
    }
    out.sort();
    out
}

#[test]
fn a_fresh_install_turns_nothing_on() {
    let t = tempfile::tempdir().unwrap();
    let home = t.path().join("home");
    let repo = t.path().join("repo");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&repo).unwrap();
    let gitconfig = t.path().join("gitconfig");
    std::fs::write(&gitconfig, "").unwrap();
    let git = Command::new("git")
        .args(["init", "-q"])
        .current_dir(&repo)
        .env("GIT_CONFIG_GLOBAL", &gitconfig)
        .status()
        .unwrap();
    assert!(git.success());
    let repo_before = files(&repo);

    let commands: &[&[&str]] = &[
        &["--version"],
        &["doctor"],
        &["top", "--json"],
        &["lens", "--once"],
        &["asks", "list"],
        &["bus", "status"],
        &["converge"],
        // Every install, without --apply: a dry run that writes nothing.
        &["sessions", "keeper", "install"],
        &["serve", "service", "install"],
        &["bus", "service", "install", "--abusd", "/bin/true"],
        &["adapter", "install", "codex"],
        &["adapter", "install", "gemini"],
        &["adapter", "install", "git"],
        &["adapter", "install", "claude-code"],
    ];
    for args in commands {
        let o = Command::new(BIN)
            .args(*args)
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("HOME", &home)
            .env("XDG_STATE_HOME", home.join(".local/state"))
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env("GIT_CONFIG_GLOBAL", &gitconfig)
            .current_dir(&repo)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        // Exit status 1 or 2 is a command saying it has nothing to act on
        // (no bus, no desired-state repo); a crash is not.
        assert!(
            matches!(o.status.code(), Some(0..=2)),
            "foremain {}: {:?}\n{}",
            args.join(" "),
            o.status,
            String::from_utf8_lossy(&o.stderr)
        );
    }

    let written = files(&home);
    let outside: Vec<_> = written
        .iter()
        .filter(|p| !p.starts_with(".local/state/foremain"))
        .collect();
    assert!(
        outside.is_empty(),
        "a fresh install wrote outside its own state: {outside:?}"
    );
    for kept in [
        "serve/devices.json",
        "serve/vapid.json",
        "serve/push-subscriptions.json",
    ] {
        assert!(
            !written.contains(&Path::new(".local/state/foremain").join(kept)),
            "{kept} exists: a phone server was set up"
        );
    }
    assert_eq!(
        std::fs::read_to_string(&gitconfig).unwrap(),
        "",
        "the global git config was changed"
    );
    assert_eq!(files(&repo), repo_before, "the repository was changed");
}
