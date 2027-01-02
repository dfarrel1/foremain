//! `foremain job` end to end, with an `ssh` that runs its command on this
//! computer: each host is a HOME of its own, and a file in it can make the
//! host silent or cut its next connections.
#![cfg(target_os = "linux")]

mod common;

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use common::{Fx, Ran};

/// `cut-after` holds how many bytes each connection carries before it
/// drops; a connection that carries fewer ends as the script did.
const SSH: &str = r#"#!/bin/sh
echo "$@" >>"$HOME/ssh-args"
env >>"$HOME/ssh-env"
while [ "$1" = -o ]; do shift 2; done
shift
h="$HOME/hosts/$1"
[ -d "$h" ] && [ ! -e "$h/silent" ] || { echo "ssh: connect to host $1: timed out" >&2; exit 255; }
HOME=$h; export HOME
case "$2" in *foremain-job-end*)
  if [ -e "$h/cut-after" ]; then
    sh -c "$2" 2>/dev/null | head -c "$(cat "$h/cut-after")"
    rm "$h/cut-after"
    echo "client_loop: send disconnect: Broken pipe" >&2
    exit 255
  fi ;;
esac
exec sh -c "$2"
"#;

struct W {
    fx: Fx,
    repo: PathBuf,
}

fn world(hosts: &[&str]) -> W {
    let fx = Fx::new();
    let ssh = fx.bin.join("ssh");
    fs::write(&ssh, SSH).unwrap();
    fs::set_permissions(&ssh, fs::Permissions::from_mode(0o755)).unwrap();
    for t in [
        "tar", "gzip", "setsid", "nice", "env", "tail", "head", "find", "mkdir", "rm", "mv",
        "date", "wc", "grep", "getconf", "df", "id", "printenv", "chmod", "ls",
    ] {
        let from = ["/usr/bin", "/bin"]
            .iter()
            .map(|d| Path::new(d).join(t))
            .find(|p| p.exists())
            .unwrap_or_else(|| panic!("{t} is not installed"));
        let _ = symlink(from, fx.bin.join(t));
    }
    let mut roles = String::new();
    for h in hosts {
        fs::create_dir_all(fx.home.join("hosts").join(h)).unwrap();
        roles.push_str(&format!("    {h}: build\n"));
    }
    let w = W {
        repo: fx.newrepo("r"),
        fx,
    };
    w.fx.commit(&w.repo, "README", "r\n", "readme");
    // Loads far over any test machine's, so that a busy one does not refuse.
    w.config(&format!(
        "machine: desk\nplacement:\n  roles:\n    desk: interactive\n{roles}hunger:\n  band: {{low: 0.4, high: 1000}}\nfleet:\n  min_disk_gib: 0\n"
    ));
    w
}

impl W {
    fn config(&self, text: &str) {
        let dir = self.fx.config.join("foremain");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("config.yaml"), text).unwrap();
    }
    fn host(&self, name: &str) -> PathBuf {
        self.fx.home.join("hosts").join(name)
    }
    fn job(&self, args: &[&str]) -> Ran {
        let all: Vec<&str> = ["job"].iter().chain(args).copied().collect();
        self.fx.run(&self.repo, &all)
    }
    /// `job run --on host-a --memory 0 ARGS`.
    fn on_a(&self, args: &[&str]) -> Ran {
        let all: Vec<&str> = ["run", "--on", "host-a", "--memory", "0"]
            .iter()
            .chain(args)
            .copied()
            .collect();
        self.job(&all)
    }
}

#[test]
fn the_committed_tree_goes_and_the_exit_code_comes_back() {
    let w = world(&["host-a"]);
    w.fx.commit(&w.repo, "sub/a b.txt", "hello\n", "add");
    let r = w.on_a(&["--", "cat", "sub/a b.txt"]);
    assert_eq!((r.code, r.out.as_str()), (Some(0), "hello\n"), "{}", r.err);
    let r = w.on_a(&["--", "sh", "-c", "echo out; echo err >&2; exit 7"]);
    assert_eq!(
        (r.code, r.out.as_str()),
        (Some(7), "out\nerr\n"),
        "{}",
        r.err
    );
    // From a subfolder, the command runs in the same one.
    let all = ["job", "run", "--on", "host-a", "--memory", "0", "--", "ls"];
    let r = w.fx.run(&w.repo.join("sub"), &all);
    assert_eq!(r.out, "a b.txt\n", "{}", r.err);
    // A machine that lacks a tool is refused before anything is sent.
    fs::remove_file(w.fx.bin.join("gzip")).unwrap();
    let r = w.on_a(&["--send", ".", "--", "ls"]);
    assert_eq!((r.code, r.out.as_str()), (Some(1), ""), "{}", r.err);
    assert!(r.err.contains("it has no gzip"), "{}", r.err);
}

#[test]
fn uncommitted_changes_are_refused_and_a_folder_is_sent_as_it_is() {
    let w = world(&["host-a"]);
    w.fx.commit(&w.repo, ".gitignore", "ignored\n", "ignore");
    for f in ["new.txt", "ignored", ".env"] {
        fs::write(w.repo.join(f), "x").unwrap();
    }
    let r = w.on_a(&["--", "ls"]);
    assert_eq!(r.code, Some(1));
    assert!(r.err.contains("not committed"), "{}", r.err);
    let r = w.on_a(&["--send", ".", "--", "ls", "-A"]);
    assert_eq!(r.code, Some(0), "{}", r.err);
    assert!(r.out.contains("new.txt"), "{}", r.out);
    assert!(!r.out.contains("ignored\n.env") && !r.out.lines().any(|l| l == "ignored"));
    assert!(!r.out.lines().any(|l| l == ".env"), "{}", r.out);
    assert!(r.err.contains("named like a credential: .env"), "{}", r.err);
}

#[test]
fn a_committed_credential_stays_out() {
    let w = world(&["host-a"]);
    w.fx.commit(&w.repo, "tls.pem", "x", "add");
    let r = w.on_a(&["--", "ls"]);
    assert_eq!(r.code, Some(0), "{}", r.err);
    assert!(!r.out.contains("tls.pem"), "{}", r.out);
    assert!(r.err.contains("tls.pem"), "{}", r.err);
}

#[test]
fn no_variable_of_this_computer_reaches_the_command() {
    let w = world(&["host-a"]);
    let args = [
        "job",
        "run",
        "--on",
        "host-a",
        "--memory",
        "0",
        "--no-files",
        "--",
        "env",
    ];
    let vars = [("MY_TOKEN", "hunter2"), ("SSH_AUTH_SOCK", "/tmp/agent")];
    let r = w.fx.run_env(&w.repo, &args, &vars);
    assert_eq!(r.code, Some(0), "{}", r.err);
    assert!(
        !r.out.contains("hunter2") && !r.out.contains("SSH_AUTH_SOCK"),
        "{}",
        r.out
    );
    let ssh_env = fs::read_to_string(w.fx.home.join("ssh-env")).unwrap();
    assert!(!ssh_env.contains("hunter2"), "{ssh_env}");
    let ssh_args = fs::read_to_string(w.fx.home.join("ssh-args")).unwrap();
    assert!(ssh_args.contains("ForwardAgent=no"));
}

#[test]
fn any_passes_over_a_silent_and_a_full_machine_and_says_why() {
    let w = world(&["host-a", "host-b", "host-c"]);
    fs::write(w.host("host-a").join("silent"), "").unwrap();
    w.config(
        "machine: desk\nplacement:\n  roles: {host-a: build, host-b: build, host-c: build}\nhunger:\n  band: {low: 0.4, high: 1000}\n  machine_bands:\n    host-b: {low: 0.0, high: 0.0000001}\nfleet:\n  min_disk_gib: 0\n",
    );
    let r = w.job(&[
        "run",
        "--any",
        "--memory",
        "0",
        "--",
        "sh",
        "-c",
        "echo \"$HOME\"",
    ]);
    assert_eq!(r.code, Some(0), "{}", r.err);
    assert!(r.out.trim().ends_with("host-c"), "{}", r.out);
    assert!(
        r.err.contains("passed over: host-a: no answer"),
        "{}",
        r.err
    );
    assert!(r.err.contains("passed over: host-b: load"), "{}", r.err);
    let r = w.job(&[
        "run", "--any", "--memory", "0", "--disk", "99999999", "--", "ls",
    ]);
    assert_eq!(r.code, Some(1));
    assert!(r.err.contains("nothing was sent") && r.err.contains("GiB of disk free, under"));
}

#[test]
fn a_dropped_connection_loses_and_repeats_no_output() {
    let w = world(&["host-a"]);
    fs::write(w.host("host-a").join("cut-after"), "9").unwrap();
    let r = w.on_a(&[
        "--no-files",
        "--",
        "sh",
        "-c",
        "for i in 1 2 3 4 5 6; do echo line $i; sleep 0.3; done; exit 5",
    ]);
    assert_eq!(r.code, Some(5), "{}", r.err);
    assert_eq!(r.out, "line 1\nline 2\nline 3\nline 4\nline 5\nline 6\n");
    assert!(r.err.contains("connection to host-a dropped"), "{}", r.err);
}

#[test]
fn a_detached_job_is_listed_read_and_stopped() {
    let w = world(&["host-a"]);
    let r = w.on_a(&[
        "--no-files",
        "--detach",
        "--",
        "sh",
        "-c",
        "echo up; sleep 60",
    ]);
    assert_eq!(r.code, Some(0), "{}", r.err);
    let id = r.out.trim().to_owned();
    let r = w.job(&["list"]);
    assert!(r.out.contains(&format!("{id}  running")), "{}", r.all());
    let r = w.job(&["stop", &id]);
    assert_eq!(
        (r.code, r.out.trim()),
        (Some(0), format!("{id}: stopped").as_str())
    );
    let r = w.job(&["logs", &id]);
    assert_eq!((r.code, r.out.as_str()), (Some(0), "up\n"), "{}", r.err);
    let r = w.job(&["logs", &id, "--follow"]);
    assert_eq!(r.code, Some(143), "{}", r.err);
    let r = w.job(&["stop", &id]);
    assert!(r.out.contains("had ended already: stopped"), "{}", r.all());
    let r = w.job(&["logs", "nosuch@host-a"]);
    assert!(
        r.code == Some(1) && r.err.contains("no job nosuch"),
        "{}",
        r.err
    );
}

#[test]
fn a_time_limit_ends_the_job_with_code_3() {
    let w = world(&["host-a"]);
    let r = w.on_a(&["--no-files", "--time", "1s", "--", "sleep", "60"]);
    assert_eq!(r.code, Some(3), "{}", r.err);
    assert!(r.err.contains("time limit"), "{}", r.err);
}

#[test]
fn results_come_back_and_a_missing_one_is_named() {
    let w = world(&["host-a"]);
    let make = "mkdir -p out; echo made >out/r.txt";
    let into = w.fx.root.join("back");
    let into = into.to_str().unwrap();
    let r = w.on_a(&["--get", "out", "--into", into, "--", "sh", "-c", make]);
    assert_eq!(r.code, Some(0), "{}", r.err);
    assert_eq!(
        fs::read_to_string(Path::new(into).join("out/r.txt")).unwrap(),
        "made\n"
    );
    let r = w.on_a(&[
        "--get", "out", "--get", "none", "--into", into, "--", "sh", "-c", make,
    ]);
    assert_eq!(r.code, Some(1));
    assert!(r.err.contains("none"), "{}", r.err);
    // The files sent do not stay on the machine.
    let jobs = w.host("host-a").join(".local/state/foremain/placed-jobs");
    for d in fs::read_dir(jobs).unwrap() {
        let tree = d.unwrap().path().join("tree");
        for _ in 0..50 {
            if !tree.exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        assert!(!tree.exists(), "{}", tree.display());
    }
}

#[test]
fn a_machine_without_the_role_takes_no_job() {
    let w = world(&["host-a"]);
    let r = w.job(&["run", "--on", "desk", "--", "ls"]);
    assert_eq!(r.code, Some(1));
    assert!(r.err.contains("desk does not take jobs"), "{}", r.err);
    w.config("machine: desk\n");
    let r = w.job(&["run", "--any", "--", "ls"]);
    assert!(r.err.contains("no machine takes jobs"), "{}", r.err);
}

/// Put this foremAIn on a host, where a job's receive step finds it, with
/// `floor` as the host's `fleet.min_disk_gib`.
fn install(w: &W, host: &str, floor: u64) {
    let bin = w.host(host).join(".local/bin");
    fs::create_dir_all(&bin).unwrap();
    symlink(env!("CARGO_BIN_EXE_foremain"), bin.join("foremain")).unwrap();
    let config = w.host(host).join(".config/foremain");
    fs::create_dir_all(&config).unwrap();
    fs::write(
        config.join("config.yaml"),
        format!("fleet: {{min_disk_gib: {floor}}}\n"),
    )
    .unwrap();
}

/// The room leases written by the foremAIn on a host, in its own state.
fn room_leases(w: &W, host: &str) -> Vec<serde_json::Value> {
    let Ok(d) = fs::read_dir(w.host(host).join(".local/state/foremain/room/leases")) else {
        return Vec::new();
    };
    d.map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .map(|p| serde_json::from_str(&fs::read_to_string(p).unwrap()).unwrap())
        .collect()
}

#[test]
fn a_job_takes_its_lease_before_it_starts_and_its_own_process_adopts_it() {
    let w = world(&["host-a"]);
    install(&w, "host-a", 0);
    let r = w.on_a(&["--disk", "2", "--", "sh", "-c", "echo $$; pwd"]);
    assert_eq!(r.code, Some(0), "{}", r.err);
    assert!(
        r.err.contains("host-a leases 2 GiB of disk for the job"),
        "{}",
        r.err
    );
    let leases = room_leases(&w, "host-a");
    assert_eq!(leases.len(), 1, "{leases:?}");
    let l = &leases[0];
    let jobs = w.host("host-a").join(".local/state/foremain/placed-jobs");
    let folder = fs::canonicalize(jobs.join(l["id"].as_str().unwrap())).unwrap();
    assert_eq!(l["path"], folder.to_str().unwrap());
    assert_eq!(l["gib"], 2);
    assert_eq!(l["content"], "remake");
    let mut out = r.out.lines();
    let pid: i64 = out.next().unwrap().parse().unwrap();
    assert!(
        out.next()
            .unwrap()
            .starts_with(folder.join("tree").to_str().unwrap()),
        "{}",
        r.out
    );
    // The command itself holds the lease: it lasted until the command ended.
    assert_eq!(l["until"]["kind"], "job", "{l}");
    assert_eq!(l["until"]["pid"], pid, "{l}");
    assert!(l.get("starting").is_none(), "{l}");
}

#[test]
fn a_machine_without_foremain_is_checked_as_before_and_said_to_be() {
    let w = world(&["host-a"]);
    let r = w.on_a(&["--", "ls"]);
    assert_eq!(r.code, Some(0), "{}", r.err);
    assert!(
        r.err.contains("host-a has no foremAIn that leases room"),
        "{}",
        r.err
    );
    assert_eq!(room_leases(&w, "host-a").len(), 0);
}

#[test]
fn a_full_line_on_the_machine_refuses_the_job_before_anything_runs() {
    let w = world(&["host-a"]);
    // A floor that leaves 2 GiB of all the host's disk and less than that
    // of what is free: 1 GiB can be met by the disk, but not now.
    let st = rustix::fs::statvfs(w.host("host-a")).unwrap();
    let gib = |blocks: u64| blocks * st.f_frsize / (1 << 30);
    let size = gib(st.f_blocks - (st.f_bfree - st.f_bavail));
    assert!(gib(st.f_bavail) + 3 < size, "this test needs a disk in use");
    install(&w, "host-a", size - 2);
    let r = w.on_a(&["--disk", "1", "--", "sh", "-c", "echo ran"]);
    assert_eq!((r.code, r.out.as_str()), (Some(1), ""), "{}", r.err);
    assert!(r.err.contains("nothing ran"), "{}", r.err);
    assert!(r.err.contains("no room for"), "{}", r.err);
    assert_eq!(room_leases(&w, "host-a").len(), 0);
    let jobs = w.host("host-a").join(".local/state/foremain/placed-jobs");
    assert_eq!(
        fs::read_dir(jobs).unwrap().count(),
        0,
        "no job folder is left"
    );
}
