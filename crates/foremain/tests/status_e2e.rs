//! `foremain status` and its keeper pass end to end (design 25.5), with
//! the built binary on both computers. This computer lists a job runner
//! in `sessions.machines`; a stand-in `ssh` on PATH runs the remote
//! command it is given, so the runner's rows come from the real `foremain
//! top --json --queue <dir>` over the same route a real runner uses. The
//! keeper pass (`foremain sessions keeper run --once`) posts the status to
//! the bus on its first pass, stays silent while no line changes, and
//! posts again, naming the line that went, when one does.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

fn write(p: &Path, text: &str, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
    fs::set_permissions(p, fs::Permissions::from_mode(mode)).unwrap();
}

/// The caller's PATH without any directory that holds a `foremain`, so an
/// installed copy on the machine running the test is not a second copy.
fn system_path() -> String {
    std::env::var("PATH")
        .unwrap_or_default()
        .split(':')
        .filter(|d| !d.is_empty() && !Path::new(d).join("foremain").exists())
        .collect::<Vec<_>>()
        .join(":")
}

struct Computer {
    _dir: tempfile::TempDir,
    root: PathBuf,
    queue: PathBuf,
}

impl Computer {
    fn new() -> Computer {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let queue = root.join("runner-queue");
        write(
            &root.join("config/agent-bus/config.yaml"),
            "party: p1\nmachine: m1\n",
            0o600,
        );
        write(
            &root.join("config/foremain/config.yaml"),
            &format!(
                "sessions:\n  bus: b\n  machines: [runner]\n  remote_cmd:\n    runner: \"foremain top --json --queue {} --machine runner\"\n",
                queue.display()
            ),
            0o600,
        );
        // The stand-in ssh: records its arguments, then runs the last one
        // (the remote command) here.
        write(
            &root.join("bin/ssh"),
            "#!/bin/sh\nfor a; do cmd=$a; done\necho \"$*\" >> \"$SSH_LOG\"\nexec sh -c \"$cmd\"\n",
            0o755,
        );
        std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_foremain"), root.join("bin/foremain"))
            .unwrap();
        // The runner's queue: the relay is up with one of two slots busy
        // and one job queued; one job runs; the inchworm check holds one.
        write(
            &queue.join("STATUS"),
            "up 2026-12-08T21:13:41Z running=1/2 queued=1\n",
            0o644,
        );
        write(&queue.join("running/job-a/run.log"), "step 3 of 5\n", 0o644);
        write(
            &queue.join("held/job-c"),
            &format!(
                "class: build\ncommit: abc\nstep: 3\nsince: {}\nneed: fp1 step3 probe-a\n",
                now_rfc3339()
            ),
            0o644,
        );
        let repo = root.join("widgets");
        write(&repo.join(".agent-bus.yaml"), "bus: b\n", 0o644);
        Computer {
            _dir: dir,
            root,
            queue,
        }
    }

    fn run(&self, args: &[&str]) -> Output {
        let r = |p: &str| self.root.join(p);
        let o = Command::new(self.root.join("bin/foremain"))
            .args(args)
            .env_clear()
            .env("HOME", &self.root)
            .env("XDG_STATE_HOME", r("state"))
            .env("XDG_CONFIG_HOME", r("config"))
            .env("TMUX_TMPDIR", &self.root)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("SSH_LOG", r("ssh.log"))
            .env("PATH", format!("{}:{}", r("bin").display(), system_path()))
            .current_dir(r("widgets"))
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(
            o.status.success(),
            "foremain {args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        o
    }

    /// One keeper pass; what it said on stderr.
    fn keeper(&self) -> String {
        let o = self.run(&["sessions", "keeper", "run", "--once"]);
        String::from_utf8_lossy(&o.stderr).into_owned()
    }

    /// The text of each bus message with topic `status`, oldest first.
    /// JSON, not `--format text`: the text view leaves out the reader's
    /// own session's messages, and every command here has the test as its
    /// parent, so it counts as the keeper's session.
    fn status_posts(&self) -> Vec<String> {
        self.posts("status")
    }

    fn posts(&self, topic: &str) -> Vec<String> {
        let o = self.run(&["bus", "tail", "--bus", "b", "--format", "json"]);
        String::from_utf8_lossy(&o.stdout)
            .lines()
            .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
            .filter(|m| m["topic"] == topic)
            .map(|m| m["msg"].as_str().unwrap_or_default().to_owned())
            .collect()
    }
}

fn now_rfc3339() -> String {
    let o = Command::new("date")
        .args(["-u", "+%Y-%m-%dT%H:%M:%SZ"])
        .output()
        .unwrap();
    String::from_utf8_lossy(&o.stdout).trim().to_owned()
}

#[test]
fn status_reads_the_runner_over_ssh_and_the_keeper_posts_only_changes() {
    let c = Computer::new();
    let runner = "runner runner: relay up · slots 1/2 · queued 1";
    let held = "held by the inchworm check: 1 (0 past 15 min): job-c";

    let o = c.run(&["status", "--json"]);
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["lines"], serde_json::json!([runner, held]), "{v}");
    let text = String::from_utf8_lossy(&c.run(&["status"]).stdout).into_owned();
    assert_eq!(text, format!("{runner}\n{held}\n"));
    // The rows came over the configured route with the runner's command.
    let ssh = fs::read_to_string(c.root.join("ssh.log")).unwrap();
    assert!(
        ssh.lines().all(|l| l.ends_with(&format!(
            "runner foremain top --json --queue {} --machine runner",
            c.queue.display()
        )) && l.contains("BatchMode=yes")),
        "{ssh}"
    );

    // First pass: the status is posted.
    let said = c.keeper();
    let posts = c.status_posts();
    assert_eq!(posts.len(), 1, "{posts:?}\nkeeper:\n{said}");
    assert!(posts[0].contains(&format!("+ {runner}")), "{posts:?}");
    assert!(posts[0].contains(&format!("+ {held}")), "{posts:?}");

    // Nothing changed: no post.
    let said = c.keeper();
    assert_eq!(c.status_posts().len(), 1, "keeper:\n{said}");

    // The held job is released: one post, naming the line that went.
    fs::remove_file(c.queue.join("held/job-c")).unwrap();
    let said = c.keeper();
    let posts = c.status_posts();
    assert_eq!(posts.len(), 2, "{posts:?}\nkeeper:\n{said}");
    assert!(
        posts[1].starts_with("status changed (1 line gone):"),
        "{posts:?}"
    );
    assert!(posts[1].contains(&format!("\n  {runner}")), "{posts:?}");
    assert!(!posts[1].contains("held by"), "{posts:?}");
}

/// With `waits.tell` the notices of stalled jobs are left to the waits only
/// while a pass did tell a short while ago (design 54.4).
#[test]
fn stalled_notices_go_on_until_waits_are_really_told() {
    let c = Computer::new();
    let hold = |job: &str| {
        let text = "class: build\ncommit: abc\nstep: 3\nsince: 2026-01-01T00:00:00Z\nneed: fp1 step3 probe-a\n";
        write(&c.queue.join("held").join(job), text, 0o644);
    };
    let path = c.root.join("config/foremain/config.yaml");
    let base = fs::read_to_string(&path).unwrap() + "fleet: {min_disk_gib: 0}\n";
    let told = |job: &str| c.posts("stalled").iter().any(|p| p.contains(job));

    // A section with a fault tells nobody.
    let faulty = format!("{base}waits: {{keeper: true, tell: true}}\n");
    write(&path, &faulty, 0o600);
    hold("job-d");
    let said = c.keeper();
    assert!(told("job-d"), "{said}");

    // In order, but no pass has told anything yet.
    let good = format!("{base}waits: {{keeper: true, tell: true, lead: 'track:lead'}}\n");
    write(&path, &good, 0o600);
    hold("job-e");
    let said = c.keeper();
    assert!(told("job-e"), "{said}");

    // That pass told everything, but it does not read this queue.
    hold("job-g");
    let said = c.keeper();
    assert!(told("job-g"), "{said}");

    // A job among the waits is told as one.
    let record = c.root.join("state/foremain/waits/record.json");
    let edit = |ago: i64| {
        let mut r: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&record).unwrap()).unwrap();
        let at = r["at"].as_i64().unwrap();
        r["told_all"] = (at - ago).into();
        r["open"]["room:runner/job-f"] = serde_json::json!({
            "key": "room:runner/job-f", "who": "job-f", "kind": "room", "source": "runner",
            "planned": false, "from": at - 60, "seen": at,
        });
        fs::write(&record, r.to_string()).unwrap();
    };
    edit(0);
    hold("job-f");
    let said = c.keeper();
    assert!(!told("job-f"), "{said}");

    // Nobody has told anything for a while.
    edit(601);
    let said = c.keeper();
    assert!(told("job-f"), "{said}");
}
