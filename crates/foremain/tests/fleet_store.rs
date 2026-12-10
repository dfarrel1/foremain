//! The fleet store (design 45.2): two machines with their own clones share
//! one remote; each writes only its own file and `foremain fleet sync`
//! carries both to the remote.

use std::path::{Path, PathBuf};
use std::process::Command;

struct Machine {
    name: &'static str,
    root: PathBuf,
}

impl Machine {
    fn new(base: &Path, name: &'static str, remote: &Path) -> Self {
        let root = base.join(name);
        let config = root.join("config/foremain");
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(
            config.join("config.yaml"),
            format!("machine: {name}\nfleet:\n  repo: {}\n", remote.display()),
        )
        .unwrap();
        Self { name, root }
    }

    fn run(&self, args: &[&str]) -> (i32, String, String) {
        let o = Command::new(env!("CARGO_BIN_EXE_foremain"))
            .args(args)
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("HOME", self.root.join("home"))
            .env("XDG_CONFIG_HOME", self.root.join("config"))
            .env("XDG_STATE_HOME", self.root.join("state"))
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        (
            o.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&o.stdout).into_owned(),
            String::from_utf8_lossy(&o.stderr).into_owned(),
        )
    }

    fn clone_dir(&self) -> PathBuf {
        let (code, out, err) = self.run(&["fleet", "path"]);
        assert_eq!(code, 0, "{err}");
        PathBuf::from(out.trim())
    }

    fn write_own(&self, text: &str) {
        let f = self
            .clone_dir()
            .join(format!("machines/{}.json", self.name));
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, text).unwrap();
    }
}

fn remote_files(remote: &Path) -> String {
    let o = Command::new("git")
        .args(["ls-tree", "-r", "--name-only", "foremain/fleet"])
        .current_dir(remote)
        .output()
        .unwrap();
    String::from_utf8_lossy(&o.stdout).into_owned()
}

#[test]
fn two_machines_share_one_store_through_the_remote() {
    let t = tempfile::tempdir().unwrap();
    let remote = t.path().join("fleet.git");
    let ok = Command::new("git")
        .args(["init", "-q", "--bare"])
        .arg(&remote)
        .status()
        .unwrap();
    assert!(ok.success());
    let a = Machine::new(t.path(), "host-a", &remote);
    let b = Machine::new(t.path(), "host-b", &remote);

    // The first sync starts the branch; the second machine clones it.
    let (code, _, err) = a.run(&["fleet", "sync"]);
    assert_eq!(code, 0, "{err}");
    let (code, _, err) = b.run(&["fleet", "sync"]);
    assert_eq!(code, 0, "{err}");

    // Both write their own file; host-b pushes first, so host-a replays
    // its change on host-b's push.
    a.write_own("{\"machine\":\"host-a\"}\n");
    b.write_own("{\"machine\":\"host-b\"}\n");
    let (code, out, err) = b.run(&["fleet", "sync"]);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("pushed"), "{out}");
    let (code, out, err) = a.run(&["fleet", "sync"]);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("pushed"), "{out}");
    let files = remote_files(&remote);
    assert!(files.contains("machines/host-a.json"), "{files}");
    assert!(files.contains("machines/host-b.json"), "{files}");

    // host-b reads host-a's file after its next sync; nothing to push.
    let (code, out, _) = b.run(&["fleet", "sync"]);
    assert_eq!(code, 0);
    assert!(out.contains("up to date"), "{out}");
    assert!(b.clone_dir().join("machines/host-a.json").is_file());
}

#[test]
fn without_a_repo_the_command_says_how_to_configure_one() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("m");
    std::fs::create_dir_all(root.join("config/foremain")).unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_foremain"))
        .args(["fleet", "sync"])
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", root.join("home"))
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(1));
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains("fleet.repo"), "{err}");
}

#[test]
fn a_machine_first_configured_offline_joins_on_its_first_sync_online() {
    let t = tempfile::tempdir().unwrap();
    let remote = t.path().join("fleet.git");
    let a = Machine::new(t.path(), "host-a", &remote);
    // The remote does not exist yet: the sync fails and leaves no clone.
    let (code, _, _) = a.run(&["fleet", "sync"]);
    assert_eq!(code, 1);
    assert!(!a.clone_dir().join(".git").exists());
    // Once it exists, the next sync starts the store and pushes.
    let ok = Command::new("git")
        .args(["init", "-q", "--bare"])
        .arg(&remote)
        .status()
        .unwrap();
    assert!(ok.success());
    a.write_own("{\"machine\":\"host-a\"}\n");
    let (code, _, err) = a.run(&["fleet", "sync"]);
    assert_eq!(code, 0, "{err}");
    assert!(remote_files(&remote).contains("machines/host-a.json"));
}
