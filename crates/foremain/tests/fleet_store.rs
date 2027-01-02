//! The fleet store (design 45.2): two machines with their own clones share
//! one remote; each writes only its own file and `foremain fleet sync`
//! carries both to the remote.

use std::path::{Path, PathBuf};
use std::process::Command;

struct Machine {
    name: &'static str,
    root: PathBuf,
}

/// A folder with a `df` that reports a half empty disk, first on the PATH,
/// so the disk of the machine running the test decides nothing.
fn with_own_df(root: &Path) -> String {
    use std::os::unix::fs::PermissionsExt;
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let df = bin.join("df");
    if !df.exists() {
        let text = "#!/bin/sh\necho Filesystem 1024-blocks Used Available Capacity Mounted on\necho /dev/x 1000000000 500000000 500000000 50% /\n";
        std::fs::write(&df, text).unwrap();
        std::fs::set_permissions(&df, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let path = std::env::var("PATH").unwrap_or_default();
    format!("{}:{path}", bin.display())
}

impl Machine {
    fn new(base: &Path, name: &'static str, remote: &Path) -> Self {
        let root = base.join(name);
        let config = root.join("config/foremain");
        std::fs::create_dir_all(&config).unwrap();
        // A band no real load reaches, so the runner's own load never decides
        // where a lane goes.
        std::fs::write(
            config.join("config.yaml"),
            format!(
                "machine: {name}\nfleet:\n  repo: {}\nsessions:\n  machines: [host-a, host-b, host-c]\nhunger:\n  band: {{low: 0.4, high: 1000}}\n",
                remote.display()
            ),
        )
        .unwrap();
        // The machine's name comes from the bus config, as on a real machine.
        let bus = root.join("config/agent-bus");
        std::fs::create_dir_all(&bus).unwrap();
        std::fs::write(bus.join("config.yaml"), format!("machine: {name}\n")).unwrap();
        Self { name, root }
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_foremain"));
        c.args(args)
            .env_clear()
            .env("PATH", with_own_df(&self.root))
            .env("HOME", self.root.join("home"))
            .env("XDG_CONFIG_HOME", self.root.join("config"))
            .env("XDG_STATE_HOME", self.root.join("state"))
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1");
        c
    }

    fn run(&self, args: &[&str]) -> (i32, String, String) {
        let o = self.command(args).output().unwrap();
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

fn heartbeat(machine: &str, at: i64) -> String {
    serde_json::json!({
        "schema_version": 1,
        "machine": machine,
        "at": at,
        "top": {"schema_version": 1, "machine": machine, "sessions": []}
    })
    .to_string()
}

fn now() -> i64 {
    i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs(),
    )
    .unwrap()
}

#[test]
fn fleet_status_reads_heartbeats_from_the_store_and_marks_the_severed() {
    let t = tempfile::tempdir().unwrap();
    let remote = t.path().join("fleet.git");
    assert!(
        Command::new("git")
            .args(["init", "-q", "--bare"])
            .arg(&remote)
            .status()
            .unwrap()
            .success()
    );
    let a = Machine::new(t.path(), "host-a", &remote);
    let b = Machine::new(t.path(), "host-b", &remote);
    assert_eq!(a.run(&["fleet", "sync"]).0, 0);
    assert_eq!(b.run(&["fleet", "sync"]).0, 0);

    // host-b heard a minute ago: live.
    b.write_own(&heartbeat("host-b", now() - 60));
    assert_eq!(b.run(&["fleet", "sync"]).0, 0);
    assert_eq!(a.run(&["fleet", "sync"]).0, 0);
    let status = |m: &Machine| -> serde_json::Value {
        let (code, out, err) = m.run(&["fleet", "status", "--json"]);
        assert_eq!(code, 0, "{err}");
        serde_json::from_str(&out).unwrap()
    };
    let v = status(&a);
    assert_eq!(v["schema_version"], 1);
    let state = |v: &serde_json::Value, m: &str| -> String {
        v["machines"]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["machine"] == m)
            .map_or_else(String::new, |x| x["state"].as_str().unwrap().to_owned())
    };
    assert_eq!(state(&v, "host-b"), "live");
    // host-c is in sessions.machines and has never written one.
    assert_eq!(state(&v, "host-c"), "never heard");

    // host-b's last heartbeat is three hours old: severed.
    b.write_own(&heartbeat("host-b", now() - 3 * 3600));
    assert_eq!(b.run(&["fleet", "sync"]).0, 0);
    assert_eq!(a.run(&["fleet", "sync"]).0, 0);
    assert_eq!(state(&status(&a), "host-b"), "severed");
    let (_, text, _) = a.run(&["fleet", "status"]);
    assert!(
        text.contains("host-b") && text.contains("severed"),
        "{text}"
    );
}

impl Machine {
    fn run_in(&self, dir: &Path, stdin: &str, args: &[&str]) -> (i32, String, String) {
        use std::io::Write;
        let mut c = Command::new(env!("CARGO_BIN_EXE_foremain"))
            .args(args)
            .current_dir(dir)
            .env_clear()
            .env("PATH", with_own_df(&self.root))
            .env("HOME", self.root.join("home"))
            .env("XDG_CONFIG_HOME", self.root.join("config"))
            .env("XDG_STATE_HOME", self.root.join("state"))
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        c.stdin.take().unwrap().write_all(stdin.as_bytes()).unwrap();
        let o = c.wait_with_output().unwrap();
        (
            o.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&o.stdout).into_owned(),
            String::from_utf8_lossy(&o.stderr).into_owned(),
        )
    }
}

fn git(dir: &Path, args: &[&str]) {
    let ok = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .status()
        .unwrap();
    assert!(ok.success(), "git {args:?}");
}

fn bare_remote(base: &Path) -> PathBuf {
    let remote = base.join("fleet.git");
    git(base, &["init", "-q", "--bare", remote.to_str().unwrap()]);
    remote
}

/// Runs `args` while this test holds the store's return lock; true when
/// the command was still waiting for it after `secs` seconds, and it then
/// finished with exit 0 once the lock was let go.
fn waits_for_the_return_lock(m: &Machine, args: &[&str], secs: u64) -> bool {
    let path = m.clone_dir().parent().unwrap().join("fleet-return.lock");
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .unwrap();
    lock.lock().unwrap();
    let mut child = m.command(args).spawn().unwrap();
    std::thread::sleep(std::time::Duration::from_secs(secs));
    let waited = child.try_wait().unwrap().is_none();
    lock.unlock().unwrap();
    let status = child.wait().unwrap();
    assert!(status.success(), "{args:?}: {status}");
    waited
}

#[test]
fn lane_release_and_the_return_check_take_turns() {
    let t = tempfile::tempdir().unwrap();
    let remote = bare_remote(t.path());
    let a = Machine::new(t.path(), "host-a", &remote);
    let (code, _, err) = a.run(&[
        "lane",
        "take",
        "fix-x",
        "--repo",
        "acme/widgets",
        "--branch",
        "track/x",
    ]);
    assert_eq!(code, 0, "{err}");
    // A sync's return check and a release never interleave: one waits
    // while the other holds the lock beside the clone.
    assert!(
        waits_for_the_return_lock(&a, &["fleet", "sync"], 2),
        "fleet sync did not wait"
    );
    assert!(
        waits_for_the_return_lock(&a, &["lane", "release", "fix-x"], 2),
        "lane release did not wait"
    );
    // The release dropped the lane from the record of lanes held here.
    let held =
        std::fs::read_to_string(a.root.join("state/foremain/fleet-held.json")).unwrap_or_default();
    assert!(!held.contains("fix-x"), "{held}");
}

#[test]
fn a_lane_take_with_branches_and_no_repository_is_refused() {
    let t = tempfile::tempdir().unwrap();
    let remote = bare_remote(t.path());
    let a = Machine::new(t.path(), "host-a", &remote);
    let (code, _, err) = a.run(&["lane", "take", "fix-x", "--branch", "track/x"]);
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("names no repository"), "{err}");
    assert!(
        err.contains("fix: foremain lane take fix-x --repo"),
        "{err}"
    );
    assert!(!remote_files(&remote).contains("lanes/fix-x/lease.yaml"));
}

#[test]
fn a_lane_take_refuses_a_branch_git_would_not_name() {
    let t = tempfile::tempdir().unwrap();
    let remote = bare_remote(t.path());
    let a = Machine::new(t.path(), "host-a", &remote);
    for bad in ["--branch=bad..name", "--branch=-f", "--branch=@{-1}"] {
        let (code, _, err) = a.run(&["lane", "take", "fix-x", "--repo", "acme/widgets", bad]);
        assert_eq!(code, 1, "{bad}: {err}");
        assert!(err.contains("is not a branch name"), "{bad}: {err}");
    }
    assert!(!remote_files(&remote).contains("lanes/fix-x/lease.yaml"));
}

#[test]
fn a_lease_whose_lane_is_not_its_directory_is_refused_not_followed() {
    let t = tempfile::tempdir().unwrap();
    let remote = bare_remote(t.path());
    let a = Machine::new(t.path(), "host-a", &remote);
    let b = Machine::new(t.path(), "host-b", &remote);
    let (code, _, err) = b.run(&["lane", "take", "fix-x", "--repo", "acme/widgets"]);
    assert_eq!(code, 0, "{err}");
    // Someone with push access to the store plants an expired lease whose
    // lane field leaves the clone.
    let planter = t.path().join("planter");
    git(
        t.path(),
        &[
            "clone",
            "-q",
            "-b",
            "foremain/fleet",
            remote.to_str().unwrap(),
            planter.to_str().unwrap(),
        ],
    );
    let lease_file = planter.join("lanes/fix-x/lease.yaml");
    let text: String = std::fs::read_to_string(&lease_file)
        .unwrap()
        .lines()
        .map(|line| match line.split_once(':').map(|(key, _)| key) {
            Some("lane") => "lane: ../../escape".to_owned(),
            Some("expires_at") => "expires_at: 1970-01-01T00:00:00Z".to_owned(),
            _ => line.to_owned(),
        })
        .fold(String::new(), |text, line| text + &line + "\n");
    std::fs::write(&lease_file, text).unwrap();
    git(
        &planter,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.com",
            "commit",
            "-qam",
            "plant",
        ],
    );
    git(&planter, &["push", "-q", "origin", "foremain/fleet"]);

    let (code, _, err) = a.run(&["lane", "take", "fix-x", "--repo", "acme/widgets"]);
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("lanes/fix-x/lease.yaml"), "{err}");
    let clone = a.clone_dir();
    assert!(!clone.join("../escape").exists());
    assert!(!clone.parent().unwrap().join("escape").exists());
}

#[test]
fn one_machine_holds_a_lane_and_the_other_is_refused() {
    let t = tempfile::tempdir().unwrap();
    let remote = bare_remote(t.path());
    let a = Machine::new(t.path(), "host-a", &remote);
    let b = Machine::new(t.path(), "host-b", &remote);

    let (code, out, err) = a.run(&[
        "lane",
        "take",
        "fix-x",
        "--repo",
        "acme/widgets",
        "--branch",
        "track/x",
        "--pr",
        "7",
    ]);
    assert_eq!(code, 0, "{err}");
    assert!(
        out.contains("lane fix-x: taken by host-a (generation 1)"),
        "{out}"
    );
    assert!(remote_files(&remote).contains("lanes/fix-x/lease.yaml"));

    // host-b sees the lease after its sync and is refused, with the holder.
    let (code, _, err) = b.run(&["lane", "take", "fix-x"]);
    assert_eq!(code, 1);
    assert!(err.contains("host-a holds lane fix-x until"), "{err}");
    let (code, out, _) = b.run(&["lane", "list"]);
    assert_eq!(code, 0);
    assert!(out.contains("fix-x") && out.contains("host-a"), "{out}");
    let (code, out, _) = b.run(&["lane", "list", "--json"]);
    assert_eq!(code, 0);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["lanes"][0]["owner"], "host-a");
    assert_eq!(v["lanes"][0]["expired"], false);

    // Only the holder releases it; then host-b takes it.
    let (code, _, err) = b.run(&["lane", "release", "fix-x"]);
    assert_eq!(code, 1);
    assert!(err.contains("only the holder"), "{err}");
    let (code, _, err) = a.run(&["lane", "release", "fix-x"]);
    assert_eq!(code, 0, "{err}");
    let (code, out, err) = b.run(&["lane", "take", "fix-x"]);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("taken by host-b (generation 1)"), "{out}");
}

#[test]
fn when_two_machines_take_one_lane_at_once_the_first_push_holds_it() {
    let t = tempfile::tempdir().unwrap();
    let remote = bare_remote(t.path());
    let a = Machine::new(t.path(), "host-a", &remote);
    let b = Machine::new(t.path(), "host-b", &remote);
    assert_eq!(b.run(&["fleet", "sync"]).0, 0);

    // host-b writes its lease in its clone but has not pushed it yet ...
    let lease = b.clone_dir().join("lanes/fix-y/lease.yaml");
    std::fs::create_dir_all(lease.parent().unwrap()).unwrap();
    std::fs::write(
        &lease,
        "schema_version: 1\nlane: fix-y\nowner: host-b\ngeneration: 1\ntaken_at: 2026-01-01T00:00:00Z\nrenewed_at: 2026-01-01T00:00:00Z\nexpires_at: 2999-01-01T00:00:00Z\n",
    )
    .unwrap();
    git(&b.clone_dir(), &["add", "-A"]);
    git(&b.clone_dir(), &["commit", "-q", "-m", "fleet: host-b"]);
    // ... when host-a takes the same lane and pushes first.
    let (code, _, err) = a.run(&["lane", "take", "fix-y"]);
    assert_eq!(code, 0, "{err}");

    // host-b's sync settles the conflict for the remote: host-a holds it.
    let (code, _, err) = b.run(&["fleet", "sync"]);
    assert_eq!(code, 0, "{err}");
    let text = std::fs::read_to_string(&lease).unwrap();
    assert!(text.contains("owner: host-a"), "{text}");
    let (code, _, err) = b.run(&["lane", "take", "fix-y"]);
    assert_eq!(code, 1);
    assert!(err.contains("host-a holds lane fix-y"), "{err}");
}

#[test]
fn a_push_of_a_branch_another_machine_leases_is_refused() {
    let t = tempfile::tempdir().unwrap();
    let remote = bare_remote(t.path());
    let a = Machine::new(t.path(), "host-a", &remote);
    let b = Machine::new(t.path(), "host-b", &remote);
    let (code, _, err) = a.run(&[
        "lane",
        "take",
        "fix-x",
        "--repo",
        "acme/widgets",
        "--branch",
        "track/x",
    ]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(b.run(&["fleet", "sync"]).0, 0);

    let work = t.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    git(&work, &["init", "-q"]);
    let url = "git@example.org:acme/widgets.git";
    let refs = "refs/heads/track/x 1111111111111111111111111111111111111111 refs/heads/track/x 0000000000000000000000000000000000000000\n";
    let (code, _, err) = b.run_in(&work, refs, &["git-hook", "pre-push", "origin", url]);
    assert_eq!(code, 1, "{err}");
    assert!(
        err.contains("lane fix-x lists track/x, and host-a holds"),
        "{err}"
    );

    // The holder's own lease, once expired in its clone, refuses too.
    let lease = a.clone_dir().join("lanes/fix-x/lease.yaml");
    let text = std::fs::read_to_string(&lease).unwrap();
    let expired: String = text
        .lines()
        .map(|l| {
            if l.starts_with("expires_at:") {
                "expires_at: 2000-01-01T00:00:00Z".to_owned()
            } else {
                l.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(&lease, expired + "\n").unwrap();
    let (code, _, err) = a.run_in(&work, refs, &["git-hook", "pre-push", "origin", url]);
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("this machine's lease on it expired"), "{err}");
    std::fs::write(&lease, text).unwrap();

    // The holder, another branch, and another repository all pass.
    assert_eq!(
        a.run_in(&work, refs, &["git-hook", "pre-push", "origin", url])
            .0,
        0
    );
    let other = refs.replace("track/x", "track/y");
    assert_eq!(
        b.run_in(&work, &other, &["git-hook", "pre-push", "origin", url])
            .0,
        0
    );
    let elsewhere = "git@example.org:acme/gadgets.git";
    assert_eq!(
        b.run_in(&work, refs, &["git-hook", "pre-push", "origin", elsewhere])
            .0,
        0
    );
}

/// Load 0, so the machine that reads its own real load never has more headroom.
fn heartbeat_with_room(machine: &str, at: i64, slots: u32) -> String {
    serde_json::json!({
        "schema_version": 1,
        "machine": machine,
        "at": at,
        "top": {"schema_version": 1, "machine": machine, "sessions": []},
        "capacity": {
            "slots": slots, "lanes": 0, "free_disk_gib": 100,
            "critical": false, "load_per_core": 0.0
        }
    })
    .to_string()
}

#[test]
#[allow(clippy::too_many_lines)] // one move, proposal to start, read top to bottom
fn a_severed_machines_lanes_move_on_approval_and_start_on_the_target() {
    let t = tempfile::tempdir().unwrap();
    let remote = bare_remote(t.path());
    let a = Machine::new(t.path(), "host-a", &remote);
    let b = Machine::new(t.path(), "host-b", &remote);
    let c = Machine::new(t.path(), "host-c", &remote);

    // The lane's project, with its branch on the remote.
    let project = t.path().join("project.git");
    git(
        t.path(),
        &["init", "-q", "--bare", project.to_str().unwrap()],
    );
    let seed = t.path().join("seed");
    std::fs::create_dir_all(&seed).unwrap();
    git(&seed, &["init", "-q", "-b", "main"]);
    std::fs::write(seed.join("README"), "x\n").unwrap();
    git(&seed, &["add", "README"]);
    git(
        &seed,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.com",
            "commit",
            "-qm",
            "one",
        ],
    );
    git(
        &seed,
        &[
            "push",
            "-q",
            project.to_str().unwrap(),
            "main:main",
            "main:track/x",
        ],
    );

    // host-c holds the lane, then falls silent four hours ago.
    let (code, _, err) = c.run(&[
        "lane",
        "take",
        "fix-x",
        "--repo",
        project.to_str().unwrap(),
        "--branch",
        "track/x",
        "--pr",
        "7",
    ]);
    assert_eq!(code, 0, "{err}");
    let brief = c.clone_dir().join("lanes/fix-x/brief.md");
    std::fs::write(&brief, "Fix x.\n").unwrap();
    c.write_own(&heartbeat("host-c", now() - 4 * 3600));
    assert_eq!(c.run(&["fleet", "sync"]).0, 0);
    a.write_own(&heartbeat_with_room("host-a", now(), 1));
    assert_eq!(a.run(&["fleet", "sync"]).0, 0);
    b.write_own(&heartbeat_with_room("host-b", now(), 4));
    assert_eq!(b.run(&["fleet", "sync"]).0, 0);

    // A live machine's lanes do not move.
    let (code, _, err) = a.run(&["fleet", "failover", "plan", "host-b"]);
    assert_eq!(code, 1);
    assert!(err.contains("host-b is live"), "{err}");

    // The plan puts the lane on the machine with the most free slots and
    // raises the ask on the proposing machine.
    let (code, out, err) = a.run(&["fleet", "failover", "plan", "host-c"]);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("fix-x -> host-b · track/x · #7"), "{out}");
    assert!(out.contains("brief: Fix x."), "{out}");
    assert!(!out.contains("is not on the remote"), "{out}");
    assert!(out.contains("approve: answer ask"), "{out}");
    let id = out
        .split_whitespace()
        .nth(1)
        .unwrap()
        .trim_end_matches(':')
        .to_owned();
    let asks = std::fs::read_dir(a.root.join("state/foremain/asks"))
        .unwrap()
        .count();
    assert_eq!(asks, 1);

    // host-c comes back before anyone approves: the plan is stale.
    let (code, out2, err) = a.run(&["fleet", "failover", "plan", "host-c"]);
    assert_eq!(code, 0, "{err}");
    let stale = out2
        .split_whitespace()
        .nth(1)
        .unwrap()
        .trim_end_matches(':')
        .to_owned();
    let saved = std::fs::read_to_string(c.clone_dir().join("machines/host-c.json")).unwrap();
    c.write_own(&heartbeat("host-c", now()));
    assert_eq!(c.run(&["fleet", "sync"]).0, 0);
    let (code, _, err) = b.run(&["fleet", "failover", "apply", &stale]);
    assert_eq!(code, 1);
    assert!(
        err.contains("host-c has written a heartbeat since move"),
        "{err}"
    );
    c.write_own(&saved);
    assert_eq!(c.run(&["fleet", "sync"]).0, 0);

    // host-b approves; the lease moves, once.
    let (code, out, err) = b.run(&["fleet", "failover", "apply", &id]);
    assert_eq!(code, 0, "{err}");
    assert!(
        out.contains("fix-x: host-c -> host-b (generation 2)"),
        "{out}"
    );
    let (code, _, err) = a.run(&["fleet", "failover", "apply", &id]);
    assert_eq!(code, 1);
    assert!(err.contains("was applied"), "{err}");
    let (_, out, _) = b.run(&["lane", "show", "fix-x"]);
    assert!(out.contains("host-b (generation 2)"), "{out}");
    assert!(
        out.contains(&format!("moved from  host-c by move {id}")),
        "{out}"
    );

    // host-b starts it: the checkout on the lane's branch, and a launcher
    // whose first prompt is the brief and where the lane came from.
    let (code, out, err) = b.run(&["lane", "start", "fix-x", "--no-launch"]);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("branch    track/x"), "{out}");
    let checkout = b.root.join("state/foremain/lanes/fix-x");
    assert!(checkout.join("README").is_file());
    let launch = b.root.join("state/foremain/sessions/launch");
    let script = std::fs::read_to_string(launch.join("lane-fix-x.sh")).unwrap();
    assert!(script.contains("claude"), "{script}");
    // The session's id is chosen here and exported for its processes.
    let sid = script
        .split_once("export FOREMAIN_SESSION=")
        .and_then(|(_, r)| r.lines().next())
        .expect("the launcher exports FOREMAIN_SESSION");
    assert_eq!(sid.len(), 36, "{script}");
    assert!(script.contains(&format!("--session-id {sid}")), "{script}");
    let prompt = std::fs::read_to_string(launch.join("lane-fix-x.prompt.md")).unwrap();
    assert!(prompt.starts_with("Fix x."), "{prompt}");
    assert!(prompt.contains("It ran on host-c"), "{prompt}");

    // Starting it again keeps the branch's commits that are not pushed.
    git(
        &checkout,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.com",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "unpushed work",
        ],
    );
    let (code, _, err) = b.run(&["lane", "start", "fix-x", "--no-launch"]);
    assert_eq!(code, 0, "{err}");
    let head = String::from_utf8(
        Command::new("git")
            .args(["log", "-1", "--format=%s"])
            .current_dir(&checkout)
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(head.trim(), "unpushed work");

    // Two machines writing one move record: the sync settles it, and the
    // next one is clean.
    let mv = a.clone_dir().join(format!("moves/{id}.yaml"));
    let text = std::fs::read_to_string(&mv).unwrap().replace(
        "approved_by: foremain fleet failover apply on host-b",
        "approved_by: someone else",
    );
    assert_eq!(a.run(&["fleet", "sync"]).0, 0);
    std::fs::write(&mv, &text).unwrap();
    git(&a.clone_dir(), &["commit", "-qam", "fleet: host-a"]);
    assert_eq!(b.run(&["fleet", "sync"]).0, 0);
    std::fs::write(
        b.clone_dir().join("moves").join(format!("{id}.yaml")),
        text.replace("someone else", "a third"),
    )
    .unwrap();
    assert_eq!(b.run(&["fleet", "sync"]).0, 0);
    let (code, out, err) = a.run(&["fleet", "sync"]);
    assert_eq!(code, 0, "{err}");
    assert!(
        out.contains(&format!("another machine's version of moves/{id}.yaml won")),
        "{out}"
    );
    assert_eq!(a.run(&["fleet", "sync"]).0, 0);
}

fn git_out(dir: &Path, args: &[&str]) -> String {
    let o = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8_lossy(&o.stdout).into_owned()
}

/// A project repository with `main` and `track/x` on a bare remote.
fn project(base: &Path) -> PathBuf {
    let project = base.join("project.git");
    git(base, &["init", "-q", "--bare", project.to_str().unwrap()]);
    let seed = base.join("seed");
    std::fs::create_dir_all(&seed).unwrap();
    git(&seed, &["init", "-q", "-b", "main"]);
    std::fs::write(seed.join("README"), "x\n").unwrap();
    git(&seed, &["add", "README"]);
    git(
        &seed,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.com",
            "commit",
            "-qm",
            "one",
        ],
    );
    git(
        &seed,
        &[
            "push",
            "-q",
            project.to_str().unwrap(),
            "main:main",
            "main:track/x",
        ],
    );
    project
}

#[test]
#[allow(clippy::too_many_lines)] // one return, silence to fold, read top to bottom
fn a_returning_machine_stands_down_rescues_its_work_and_the_holder_folds_it_in() {
    let t = tempfile::tempdir().unwrap();
    let remote = bare_remote(t.path());
    let a = Machine::new(t.path(), "host-a", &remote);
    let c = Machine::new(t.path(), "host-c", &remote);
    let project = project(t.path());

    // host-c works the lane: one commit it has not pushed, one file it has
    // not committed.
    let p = project.to_str().unwrap();
    let (code, _, err) = c.run(&[
        "lane", "take", "fix-x", "--repo", p, "--branch", "track/x", "--branch", "side",
    ]);
    assert_eq!(code, 0, "{err}");
    let (code, _, err) = c.run(&["lane", "start", "fix-x", "--no-launch"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(c.run(&["fleet", "sync"]).0, 0);
    let work = c.root.join("state/foremain/lanes/fix-x");
    std::fs::write(work.join("done.txt"), "half\n").unwrap();
    git(&work, &["add", "done.txt"]);
    git(
        &work,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.com",
            "commit",
            "-qm",
            "half of the fix",
        ],
    );
    std::fs::write(work.join("notes.txt"), "the rest\n").unwrap();
    std::fs::write(work.join(".env"), "TOKEN=x\n").unwrap();
    // A second local branch with its own unpushed commit.
    git(&work, &["branch", "side", "HEAD~1"]);
    let side = work.join("../side-wt");
    git(
        &work,
        &["worktree", "add", "-q", side.to_str().unwrap(), "side"],
    );
    std::fs::write(side.join("side.txt"), "s\n").unwrap();
    git(&side, &["add", "side.txt"]);
    git(
        &side,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.com",
            "commit",
            "-qm",
            "side work",
        ],
    );
    // Another lane's branch in the same clone: not this lane's to rescue.
    git(&work, &["branch", "other", "HEAD"]);
    // An earlier rescue on the remote that must not be overwritten.
    let earlier = git_out(
        &work,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.com",
            "commit-tree",
            "HEAD^{tree}",
            "-m",
            "earlier rescue",
        ],
    );
    git(
        &work,
        &[
            "push",
            "-q",
            "origin",
            &format!("{}:refs/heads/rescue/host-c/fix-x", earlier.trim()),
        ],
    );

    // host-c falls silent; host-a moves the lane to itself.
    c.write_own(&heartbeat("host-c", now() - 13 * 3600));
    assert_eq!(c.run(&["fleet", "sync"]).0, 0);
    a.write_own(&heartbeat_with_room("host-a", now(), 2));
    assert_eq!(a.run(&["fleet", "sync"]).0, 0);
    let (code, out, err) = a.run(&["fleet", "failover", "plan", "host-c"]);
    assert_eq!(code, 0, "{err}");
    let id = out
        .split_whitespace()
        .nth(1)
        .unwrap()
        .trim_end_matches(':')
        .to_owned();
    let (code, _, err) = a.run(&["fleet", "failover", "apply", &id]);
    assert_eq!(code, 0, "{err}");

    // host-c returns: it stands down and pushes its work to a rescue branch.
    let (code, out, err) = c.run(&["fleet", "sync"]);
    assert_eq!(code, 0, "{err}");
    assert!(
        out.contains("lane fix-x: host-a holds it now; stood down and rescued 2 branch(es)"),
        "{out}"
    );
    // The earlier rescue branch still has its commit; this machine's
    // branches went to the next free names, side and track/x alike.
    let earlier = git_out(
        &project,
        &["log", "-1", "--format=%s", "rescue/host-c/fix-x"],
    );
    assert_eq!(earlier.trim(), "earlier rescue");
    let record = std::fs::read_to_string(c.clone_dir().join("rescues/host-c/fix-x.yaml")).unwrap();
    let mut track_branch = String::new();
    for part in record.split("- branch: ").skip(1) {
        let branch = part.lines().next().unwrap().to_owned();
        let local = part
            .split("local: ")
            .nth(1)
            .unwrap()
            .lines()
            .next()
            .unwrap()
            .to_owned();
        let log = git_out(&project, &["log", "--format=%s", &branch]);
        if local == "track/x" {
            assert!(
                log.starts_with("rescue: uncommitted work on host-c\nhalf of the fix\n"),
                "{log}"
            );
            track_branch = branch;
        } else {
            assert_eq!(local, "side");
            assert!(log.starts_with("side work\n"), "{log}");
        }
    }
    let files = git_out(&project, &["ls-tree", "-r", "--name-only", &track_branch]);
    assert!(
        files.contains("notes.txt") && files.contains("done.txt"),
        "{files}"
    );
    assert!(!record.contains("local: other"), "{record}");
    // A file named like a credential is left out, and recorded.
    assert!(!files.contains(".env"), "{files}");
    assert!(record.contains("left_out:\n  - .env"), "{record}");
    let down =
        std::fs::read_to_string(c.root.join("state/foremain/fleet-stood-down.json")).unwrap();
    assert!(down.contains("fix-x"), "{down}");
    // The checkout itself is untouched, and the next sync stands down from
    // nothing.
    assert!(work.join("notes.txt").is_file());
    let (_, out, _) = c.run(&["fleet", "sync"]);
    assert!(!out.contains("stood down"), "{out}");

    // The holder sees the rescue after its next sync, until it folds it in.
    assert_eq!(a.run(&["fleet", "sync"]).0, 0);
    let (_, out, _) = a.run(&["fleet", "status"]);
    assert!(
        out.contains("lane fix-x from host-c, 2 commit(s), not folded in by host-a"),
        "{out}"
    );
    let (code, _, err) = c.run(&["lane", "fold", "fix-x"]);
    assert_eq!(code, 1);
    assert!(err.contains("host-a holds lane fix-x"), "{err}");
    let (code, out, err) = a.run(&["lane", "fold", "fix-x"]);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("2 rescue branch(es) marked folded"), "{out}");
    // Written like the other store files: private.
    let folded = a.clone_dir().join("lanes/fix-x/folded.txt");
    let mode =
        std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&folded).unwrap().permissions());
    assert_eq!(mode & 0o777, 0o600, "{}", folded.display());
    let (_, out, _) = a.run(&["fleet", "status"]);
    assert!(!out.contains("rescue rescue/"), "{out}");

    // The lane comes back to host-c: it is no longer stood down.
    assert_eq!(a.run(&["lane", "release", "fix-x"]).0, 0);
    let (code, _, err) = c.run(&["lane", "take", "fix-x"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(c.run(&["fleet", "sync"]).0, 0);
    let down =
        std::fs::read_to_string(c.root.join("state/foremain/fleet-stood-down.json")).unwrap();
    assert!(!down.contains("fix-x"), "{down}");
}
