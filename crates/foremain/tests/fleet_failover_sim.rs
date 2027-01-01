//! A simulated fleet (design 45, step FL7): three machines share one
//! fleet store on a local remote, each driven only by its keeper. One
//! stops writing its heartbeat; the first live machine proposes and (by
//! policy) applies the move; the leases move; each target starts its lane;
//! the silent machine returns, stands down, and rescues its unpushed work.

use std::path::{Path, PathBuf};
use std::process::Command;

struct Machine {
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
    fn new(base: &Path, name: &str, remote: &Path) -> Self {
        let root = base.join(name);
        let config = root.join("config/foremain");
        std::fs::create_dir_all(&config).unwrap();
        // Seconds instead of minutes and hours, so the test runs in a few
        // seconds of real time, and a band no real load reaches, so the
        // runner's own load never decides where a lane goes.
        std::fs::write(
            config.join("config.yaml"),
            format!(
                "machine: {name}\nfleet:\n  repo: {}\n  heartbeat: 1s\n  severed_after: 3s\n  failover_after: 5s\n  lease_ttl: 30m\n  auto_approve: true\n  launch: false\n  slots: 1\n  min_disk_gib: 0\nhunger:\n  band: {{low: 0.4, high: 1000}}\n",
                remote.display()
            ),
        )
        .unwrap();
        let bus = root.join("config/agent-bus");
        std::fs::create_dir_all(&bus).unwrap();
        std::fs::write(bus.join("config.yaml"), format!("machine: {name}\n")).unwrap();
        Self { root }
    }

    fn run(&self, args: &[&str]) -> (i32, String, String) {
        let o = Command::new(env!("CARGO_BIN_EXE_foremain"))
            .args(args)
            .env_clear()
            .env("PATH", with_own_df(&self.root))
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

    /// One keeper pass, as the keeper unit runs it.
    fn keeper(&self) -> String {
        let (code, _, err) =
            self.run(&["sessions", "keeper", "run", "--once", "--terminal", "tmux"]);
        assert_eq!(code, 0, "{err}");
        err
    }

    /// Replace `from` with `to` in this machine's config.
    fn reconfigure(&self, from: &str, to: &str) {
        let path = self.root.join("config/foremain/config.yaml");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains(from), "{text}");
        std::fs::write(&path, text.replace(from, to)).unwrap();
    }

    fn lease(&self, lane: &str) -> String {
        let (code, out, err) = self.run(&["lane", "show", lane]);
        assert_eq!(code, 0, "{err}");
        out
    }
}

fn git(dir: &Path, args: &[&str]) -> String {
    let o = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn wait_secs(n: u64) {
    std::thread::sleep(std::time::Duration::from_secs(n));
}

/// The fleet remote, the lane's project with `track/x` and `track/y`,
/// three machines, and host-c carrying both lanes with one commit on fix-x
/// it has not pushed.
fn fleet(tmp: &tempfile::TempDir) -> (Machine, Machine, Machine, PathBuf) {
    let remote = tmp.path().join("fleet.git");
    git(
        tmp.path(),
        &["init", "-q", "--bare", remote.to_str().unwrap()],
    );
    let project = tmp.path().join("project.git");
    git(
        tmp.path(),
        &["init", "-q", "--bare", project.to_str().unwrap()],
    );
    let seed = tmp.path().join("seed");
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
            "main:track/y",
        ],
    );
    let proj = project.to_str().unwrap();

    let a = Machine::new(tmp.path(), "host-a", &remote);
    let b = Machine::new(tmp.path(), "host-b", &remote);
    let c = Machine::new(tmp.path(), "host-c", &remote);

    // host-c carries two lanes and has work on one it has not pushed.
    for (lane, branch) in [("fix-x", "track/x"), ("fix-y", "track/y")] {
        let (code, _, err) = c.run(&["lane", "take", lane, "--repo", proj, "--branch", branch]);
        assert_eq!(code, 0, "{err}");
    }
    let (code, _, err) = c.run(&["lane", "start", "fix-x", "--no-launch"]);
    assert_eq!(code, 0, "{err}");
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

    (a, b, c, project)
}

/// The lease of a lane's folder on machine `m` (design 52.1).
fn room(m: &Machine, lane: &str) -> serde_json::Value {
    let p = m
        .root
        .join(format!("state/foremain/room/leases/lane-{lane}.json"));
    let text = std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
    serde_json::from_str(&text).unwrap()
}

#[test]
fn a_started_lanes_folder_is_leased_and_a_failed_lease_stops_no_lane() {
    let tmp = tempfile::tempdir().unwrap();
    let (a, _, c, project) = fleet(&tmp);
    let first = room(&c, "fix-x");
    assert_eq!(first["owner"]["kind"], "lane");
    assert_eq!(first["gib"], 5);
    assert_eq!(first["until"]["kind"], "branch-merged");
    assert_eq!(first["until"]["branch"], "track/x");
    // The lane has committed since; started again, it keeps its lease with
    // the commit it began from.
    let head = git(
        &c.root.join("state/foremain/lanes/fix-x"),
        &["rev-parse", "HEAD"],
    );
    assert_ne!(first["until"]["tip"], head.trim());
    let (code, _, err) = c.run(&["lane", "start", "fix-x", "--no-launch"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(room(&c, "fix-x"), first);

    let proj = project.to_str().unwrap();
    let take = |lane: &str| {
        let (code, _, err) = a.run(&["lane", "take", lane, "--repo", proj]);
        assert_eq!(code, 0, "{err}");
        a.run(&["lane", "start", lane, "--no-launch"])
    };
    let (code, _, err) = take("look");
    assert_eq!(code, 0, "{err}");
    let l = room(&a, "look");
    assert_eq!(l["until"]["kind"], "keep");
    assert!(l["why"].as_str().unwrap().contains("no branch"), "{l}");

    // A file where the leases' folder belongs.
    let leases = a.root.join("state/foremain/room/leases");
    std::fs::rename(&leases, leases.with_file_name("moved")).unwrap();
    std::fs::write(&leases, "").unwrap();
    let (code, out, err) = take("look-2");
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("launcher"), "{out}");
    assert!(err.contains("warning: no lease"), "{err}");
}

/// host-b judges liveness with 60s, so a slow pass of host-a's never makes
/// host-a look severed to host-b, and host-b, never the first live name,
/// never proposes. host-b is there to take a lane, which needs no judging.
fn host_b_never_proposes(b: &Machine) {
    b.reconfigure("severed_after: 3s", "severed_after: 60s");
}

/// On a loaded runner the opening keeper passes take seconds, so host-c's
/// heartbeat can pass host-a's 3s `severed_after` and 5s `failover_after` before
/// the test starts to record host-a's passes. host-a judges with long limits
/// until the opening is done, so it cannot propose a move in a pass the test
/// does not record.
fn host_a_waits(a: &Machine) {
    a.reconfigure("severed_after: 3s", "severed_after: 60s");
    a.reconfigure("failover_after: 5s", "failover_after: 600s");
}

fn host_a_judges(a: &Machine) {
    a.reconfigure("severed_after: 60s", "severed_after: 3s");
    a.reconfigure("failover_after: 600s", "failover_after: 5s");
}

#[test]
fn a_silent_machines_lanes_move_start_elsewhere_and_its_work_is_rescued_on_return() {
    let tmp = tempfile::tempdir().unwrap();
    let (a, b, c, project) = fleet(&tmp);
    host_b_never_proposes(&b);
    host_a_waits(&a);

    // Every machine's keeper writes its heartbeat, and host-a sees all three
    // live before it judges with the short limits again.
    for m in [&c, &a, &b] {
        m.keeper();
    }
    assert_eq!(a.run(&["fleet", "sync"]).0, 0);
    let (_, out, _) = a.run(&["fleet", "status"]);
    assert_eq!(out.matches(" live ").count(), 3, "{out}");
    host_a_judges(&a);

    // host-c goes silent. The others' keepers carry on each second: once
    // host-c has been silent past failover_after, host-a, the first live
    // name, proposes and applies the move, and each lane goes to a machine
    // with a free slot.
    let (mut log_a, mut log_b) = (String::new(), String::new());
    for _ in 0..8 {
        wait_secs(1);
        log_a.push_str(&a.keeper());
        log_b.push_str(&b.keeper());
    }
    assert_eq!(
        log_a
            .matches("fleet failover: proposed move host-c-")
            .count(),
        1,
        "{log_a}"
    );
    assert!(!log_b.contains("proposed move"), "{log_b}");
    assert_eq!(a.run(&["fleet", "sync"]).0, 0);
    let (_, out, _) = a.run(&["fleet", "status"]);
    assert!(out.contains("host-c") && out.contains("severed"), "{out}");
    assert!(
        out.contains("2 lane(s) of host-c") && out.contains("applied"),
        "{out}"
    );
    let mut holders = Vec::new();
    for lane in ["fix-x", "fix-y"] {
        // The keeper that started it leased its folder there.
        assert!(
            [&a, &b].iter().any(|m| m
                .root
                .join(format!("state/foremain/room/leases/lane-{lane}.json"))
                .exists()),
            "{lane}"
        );
        let show = a.lease(lane);
        assert!(show.contains("(generation 2)"), "{show}");
        assert!(
            show.contains("moved from  host-c by move host-c-"),
            "{show}"
        );
        let holder = if show.contains("holder      host-a") {
            "host-a"
        } else {
            "host-b"
        };
        holders.push((lane, holder));
    }
    assert_ne!(holders[0].1, holders[1].1, "{holders:?}");

    // Each target's keeper started its lane: the checkout on its branch
    // and the launcher with the brief.
    for (lane, holder) in &holders {
        let m = if *holder == "host-a" { &a } else { &b };
        let checkout = m.root.join("state/foremain/lanes").join(lane);
        assert!(checkout.join("README").is_file(), "{lane} on {holder}");
        let launcher = m
            .root
            .join(format!("state/foremain/sessions/launch/lane-{lane}.sh"));
        assert!(launcher.is_file(), "{lane} on {holder}");
    }

    // host-c returns: its keeper stands down from both lanes, starts
    // neither, and pushes the unpushed work of fix-x to its rescue branch.
    let log_c = c.keeper();
    assert!(
        log_c.contains("lane fix-x:")
            && log_c.contains("rescued 1 branch(es): rescue/host-c/fix-x"),
        "{log_c}"
    );
    assert!(
        log_c.contains("lane fix-y: another machine holds it now; stood down, nothing to rescue"),
        "{log_c}"
    );
    let rescued = git(&project, &["log", "--format=%s", "rescue/host-c/fix-x"]);
    assert!(rescued.starts_with("half of the fix\n"), "{rescued}");
    assert!(!c.root.join("state/foremain/lanes/fix-y").exists());
    for lane in ["fix-x", "fix-y"] {
        assert!(!c.lease(lane).contains("holder      host-c"));
    }

    // The holder of fix-x sees the rescue after its next sync.
    let holder = holders.iter().find(|(l, _)| *l == "fix-x").unwrap().1;
    let m = if holder == "host-a" { &a } else { &b };
    assert_eq!(m.run(&["fleet", "sync"]).0, 0);
    let (_, out, _) = m.run(&["fleet", "status"]);
    assert!(
        out.contains("rescue rescue/host-c/fix-x: lane fix-x from host-c, 1 commit(s)"),
        "{out}"
    );
}

#[test]
fn a_lane_with_no_room_at_the_move_is_placed_when_a_machine_has_room() {
    let tmp = tempfile::tempdir().unwrap();
    let (a, b, c, _) = fleet(&tmp);
    host_b_never_proposes(&b);
    host_a_waits(&a);
    for m in [&c, &a, &b] {
        m.keeper();
    }
    host_a_judges(&a);

    // host-a, the proposer, asks for more free disk than any machine has,
    // so when host-c goes silent no machine has room for its lanes.
    a.reconfigure("min_disk_gib: 0", "min_disk_gib: 1000000");
    let (mut log_a, mut log_b) = (String::new(), String::new());
    for _ in 0..8 {
        wait_secs(1);
        log_a.push_str(&a.keeper());
        log_b.push_str(&b.keeper());
    }
    assert_eq!(
        log_a
            .matches("fleet failover: proposed move host-c-")
            .count(),
        1,
        "{log_a}"
    );
    for lane in ["fix-x", "fix-y"] {
        assert!(
            log_a.contains(&format!(
                "{lane}: no machine has room; it stays with host-c and is placed when one has: "
            )) && log_a.contains("GiB of disk free, under 1000000"),
            "{log_a}"
        );
        let show = a.lease(lane);
        assert!(show.contains("holder      host-c"), "{show}");
        assert!(show.contains("(generation 1)"), "{show}");
    }
    let (_, out, _) = a.run(&["fleet", "status"]);
    assert!(
        out.contains("applied") && out.contains("2 lane(s) wait for room"),
        "{out}"
    );

    // A person on host-c, whose keeper is down, takes fix-x again: the
    // lease is renewed at its generation and no heartbeat is written, so
    // fix-x is being worked there and no longer waits.
    let (code, _, err) = c.run(&["lane", "take", "fix-x"]);
    assert_eq!(code, 0, "{err}");

    // Disk is no longer short: at host-a's next passes fix-y goes to a
    // machine with a free slot, with no person and no new move; fix-x stays.
    a.reconfigure("min_disk_gib: 1000000", "min_disk_gib: 0");
    let mut later = String::new();
    for _ in 0..3 {
        wait_secs(1);
        later.push_str(&a.keeper());
        b.keeper();
    }
    assert!(!later.contains("proposed move"), "{later}");
    assert!(
        later.contains("fix-y: host-c -> ") && later.contains("now that a machine has room"),
        "{later}"
    );
    let show = a.lease("fix-y");
    assert!(show.contains("(generation 2)"), "{show}");
    assert!(
        show.contains("moved from  host-c by move host-c-"),
        "{show}"
    );
    assert_eq!(
        later
            .matches("fix-x: no longer waits for room: host-c renewed its lease at ")
            .count(),
        1,
        "{later}"
    );
    let show = a.lease("fix-x");
    assert!(
        show.contains("holder      host-c") && show.contains("(generation 1)"),
        "{show}"
    );
    let (_, out, _) = a.run(&["fleet", "status"]);
    assert!(
        out.contains("applied") && !out.contains("wait for room"),
        "{out}"
    );
}
