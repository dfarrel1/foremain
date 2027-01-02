//! `foremain room end --dry-run` (design 52.3) against the binary: what each
//! proof reads on a real folder, and that nothing is written or removed.

#![cfg(target_os = "linux")]

mod common;

use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use common::{Fx, Ran};
use serde_json::{Value, json};

const TAG: &str = "Signature: 8a477f597d28d172789f06886806bc55\n";

struct World {
    fx: Fx,
    jobs: PathBuf,
    leases: PathBuf,
}

fn tool(fx: &Fx, name: &str, script: &str) {
    let p = fx.bin.join(name);
    fs::write(&p, format!("#!/bin/sh\n{script}\n")).unwrap();
    fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
}

/// A remote with one commit on main, no containers and a synchronised clock.
fn world() -> World {
    let fx = Fx::new();
    let jobs = fx.p("jobs");
    let leases = fx.state.join("foremain/room/leases");
    for d in [&jobs, &leases, &fx.p("seed")] {
        fs::create_dir_all(d).unwrap();
    }
    tool(&fx, "docker", "exit 0");
    tool(&fx, "timedatectl", "echo yes");
    let seed = fx.p("seed");
    fx.git(&seed, &["init", "-q", "-b", "main"]);
    fs::write(seed.join("a"), "a\n").unwrap();
    fs::write(seed.join(".gitignore"), "out/\n").unwrap();
    fx.git(&seed, &["add", "."]);
    fx.git(&seed, &["commit", "-qm", "one"]);
    fx.git(&fx.p(""), &["clone", "-q", "--bare", "seed", "origin.git"]);
    World { fx, jobs, leases }
}

/// A job that ran in this boot and has exited.
fn ended() -> Value {
    let boot = fs::read_to_string("/proc/sys/kernel/random/boot_id").unwrap();
    json!({ "kind": "job", "pid": 999_999_999, "start": 1, "boot": boot.trim() })
}

impl World {
    fn git(&self, dir: &Path, args: &[&str]) -> String {
        self.fx.git(dir, args).trim().to_owned()
    }

    fn commit(&self, dir: &Path, name: &str) {
        fs::write(dir.join(name), name).unwrap();
        self.git(dir, &["add", name]);
        self.git(dir, &["commit", "-qm", name]);
    }

    fn config(&self, text: &str) {
        let p = self.fx.config.join("foremain/config.yaml");
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    fn lease(&self, id: &str, folder: &Path, until: &Value) {
        let m = fs::metadata(folder).unwrap();
        let l = json!({
            "schema": "room-lease.v1", "id": id,
            "owner": { "kind": "job", "name": id },
            "path": folder, "device": MetadataExt::dev(&m), "inode": m.ino(), "uid": m.uid(),
            "gib": 1, "taken_at": 1_000_000_000, "until": until, "why": "a test",
            "content": "remake",
        });
        fs::write(self.leases.join(format!("{id}.json")), l.to_string()).unwrap();
    }

    /// A leased folder of an ended job with a clone of the remote in `repo`.
    fn job(&self, id: &str) -> PathBuf {
        let repo = self.jobs.join(id).join("repo");
        fs::create_dir_all(repo.parent().unwrap()).unwrap();
        let origin = self.fx.p("origin.git");
        self.git(
            &self.jobs,
            &[
                "clone",
                "-q",
                origin.to_str().unwrap(),
                repo.to_str().unwrap(),
            ],
        );
        self.lease(id, &self.jobs.join(id), &ended());
        repo
    }

    /// A record of a hundred removals listed and none found wrong, so this
    /// machine may remove.
    fn open_gate(&self) {
        let mut lines = String::new();
        for i in 0..100 {
            let l = json!({"at": 1, "what": "listed", "lease": format!("old-{i}"),
                "taken_at": 1, "folder": format!("/gone/{i}"), "why": []});
            lines.push_str(&l.to_string());
            lines.push('\n');
        }
        fs::write(self.leases.with_file_name("listed.jsonl"), lines).unwrap();
    }

    fn record(&self) -> Vec<Value> {
        let t = fs::read_to_string(self.leases.with_file_name("listed.jsonl")).unwrap_or_default();
        t.lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    fn end(&self) -> Ran {
        let out = self
            .fx
            .run_env(&self.fx.root, &["room", "end", "--dry-run"], &[]);
        assert_eq!(out.code, Some(0), "{}", out.all());
        out
    }

    /// The answer for one lease and its reasons. Which processes of this
    /// user can be read depends on the machine the test runs on, so that
    /// reason is left out, and a lease with no other counts as `end`.
    fn answer(out: &Ran, id: &str) -> (String, String) {
        let head = |l: &str| l.split_whitespace().nth(1) == Some(id) && !l.starts_with(' ');
        let mut rest = out.out.lines().skip_while(|l| !head(l));
        let word = rest.next().unwrap_or_else(|| panic!("{id}: {}", out.all()));
        let word = word.split_whitespace().next().unwrap().to_owned();
        let why: Vec<&str> = rest
            .take_while(|l| l.starts_with(' '))
            .filter(|l| !l.contains("processes of this user that cannot be read"))
            .collect();
        if word == "stays" && why.is_empty() {
            return ("end".into(), String::new());
        }
        (word, why.join("\n"))
    }
}

#[test]
fn removing_is_off_until_the_config_says_so_and_the_help_names_the_fetch() {
    let w = world();
    let repo = w.job("one");
    for text in [
        "",
        "room: {end: false}\n",
        "room: {end: true, grace_hours: 0}\n",
    ] {
        w.config(text);
        let out = w.fx.run_env(&w.fx.root, &["room", "end"], &[]);
        assert_eq!(out.code, Some(1), "{text}: {}", out.all());
        assert!(repo.exists());
    }
    let out =
        w.fx.run_env(&w.fx.root, &["room", "end", "two", "--dry-run"], &[]);
    assert!(out.err.contains("no lease is named"), "{}", out.all());
    let help = w.fx.run_env(&w.fx.root, &["room", "end", "--help"], &[]);
    assert!(help.out.contains("git fetch"), "{}", help.all());
}

/// Whether this machine lets the folder go depends on whose processes it can
/// read, so either answer is right; that nothing is lost is not.
#[test]
fn switched_on_a_folder_is_put_aside_or_stays_with_its_reason() {
    let w = world();
    let repo = w.job("one");
    let busy = w.job("two");
    fs::write(busy.join("only-here"), "x").unwrap();
    w.config("room: {end: true}\n");
    w.open_gate();
    let out = w.fx.run_env(&w.fx.root, &["room", "end"], &[]);
    assert!(out.out.contains("removal is open"), "{}", out.all());
    assert_eq!(out.code, Some(0), "{}", out.all());
    let aside = w.jobs.join(".foremain-ending-one/repo/a");
    assert_ne!(repo.join("a").exists(), aside.exists(), "{}", out.all());
    assert!(busy.join("only-here").exists(), "{}", out.all());
    if aside.exists() {
        let out = w.fx.run_env(&w.fx.root, &["room", "back", "one"], &[]);
        assert_eq!(out.code, Some(0), "{}", out.all());
    }
    assert!(repo.join("a").exists());
}

#[test]
fn until_a_hundred_removals_are_listed_a_round_lists_and_removes_nothing() {
    let w = world();
    let repo = w.job("one");
    w.config("room: {end: true}\n");
    let before = fs::read(w.leases.join("one.json")).unwrap();
    let listed = |out: &Ran| {
        out.out
            .lines()
            .any(|l| l.starts_with("listed") && l.contains(" one "))
    };
    let out = w.fx.run_env(&w.fx.root, &["room", "end"], &[]);
    assert_eq!(out.code, Some(0), "{}", out.all());
    assert!(
        out.out
            .contains("nothing is removed until 100 removals are listed"),
        "{}",
        out.all()
    );
    assert!(repo.join("a").exists());
    assert_eq!(fs::read(w.leases.join("one.json")).unwrap(), before);
    if !listed(&out) {
        // This machine's processes hold it: write the line its round would.
        let l = json!({"at": 1, "what": "listed", "lease": "one", "taken_at": 1_000_000_000,
            "folder": w.jobs.join("one"), "why": []});
        fs::write(w.leases.with_file_name("listed.jsonl"), format!("{l}\n")).unwrap();
    }
    assert_eq!(
        (&w.record()[0]["what"], &w.record()[0]["lease"]),
        (&json!("listed"), &json!("one"))
    );
    // A person finds it wrong: the count begins again.
    let out = w.fx.run_env(
        &w.fx.root,
        &["room", "wrong", "one", "--why", "it held my notes"],
        &[],
    );
    assert_eq!(out.code, Some(0), "{}", out.all());
    assert!(
        out.out.contains("0 so far since one was found wrong"),
        "{}",
        out.all()
    );
    let r = w.record();
    assert_eq!(
        (&r[r.len() - 1]["what"], &r[r.len() - 1]["why"][0]),
        (&json!("wrong"), &json!("it held my notes"))
    );
    let out =
        w.fx.run_env(&w.fx.root, &["room", "wrong", "never", "--why", "x"], &[]);
    assert_eq!(out.code, Some(1), "{}", out.all());
    assert!(
        out.err.contains("no removal of \"never\" was listed"),
        "{}",
        out.all()
    );
}

#[test]
fn a_folder_given_back_is_a_removal_found_wrong_and_closes_the_gate() {
    let w = world();
    let repo = w.job("one");
    w.config("room: {end: true}\n");
    w.open_gate();
    let out = w.fx.run_env(&w.fx.root, &["room", "end"], &[]);
    if !w.jobs.join(".foremain-ending-one").exists() {
        // This machine's processes hold it, so nothing was put aside.
        assert!(repo.exists(), "{}", out.all());
        return;
    }
    let out = w.fx.run_env(&w.fx.root, &["room", "back", "one"], &[]);
    assert_eq!(out.code, Some(0), "{}", out.all());
    let r = w.record();
    assert_eq!(
        (&r[100]["what"], &r[100]["lease"]),
        (&json!("wrong"), &json!("one")),
        "{r:?}"
    );
    let out = w.fx.run_env(&w.fx.root, &["room", "end", "--dry-run"], &[]);
    assert!(
        out.out.contains("since one was found wrong"),
        "{}",
        out.all()
    );
}

#[test]
fn a_lease_that_does_not_say_what_its_folder_holds_stays() {
    let w = world();
    w.job("one");
    let file = w.leases.join("one.json");
    let mut l: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
    l.as_object_mut().unwrap().remove("content");
    fs::write(&file, l.to_string()).unwrap();
    let out = w.end();
    let (word, why) = World::answer(&out, "one");
    assert_eq!(word, "stays", "{}", out.all());
    assert!(why.contains("does not say what it holds"), "{why}");
    // Work goes only with its own approval.
    l["content"] = json!("work");
    fs::write(&file, l.to_string()).unwrap();
    let (_, why) = World::answer(&w.end(), "one");
    assert!(why.contains("room.end_work: true"), "{why}");
    w.config("room: {end_work: true}\n");
    assert_eq!(World::answer(&w.end(), "one").0, "end");
}

#[test]
fn a_round_leases_each_cache_in_the_config_and_keeps_it_while_under_its_size() {
    let w = world();
    let cache = w.fx.home.join(".cache/tool");
    fs::create_dir_all(&cache).unwrap();
    fs::write(cache.join("blob"), "x".repeat(10_000)).unwrap();
    let gone = "{name: later, path: ~/.cache/later, gib: 3}";
    w.config(&format!(
        "room: {{end: true, caches: [{{name: tool, path: ~/.cache/tool, gib: 1}}, {gone}]}}\n"
    ));
    let out = w.fx.run_env(&w.fx.root, &["room", "end"], &[]);
    assert_eq!(out.code, Some(0), "{}", out.all());
    assert!(
        out.out.contains("cache tool: leased, 1 GiB"),
        "{}",
        out.all()
    );
    assert!(
        !out.out.contains("cache later"),
        "not there yet: {}",
        out.all()
    );
    let l: Value =
        serde_json::from_str(&fs::read_to_string(w.leases.join("cache-tool.json")).unwrap())
            .unwrap();
    assert_eq!(
        l["path"],
        fs::canonicalize(&cache).unwrap().to_str().unwrap()
    );
    assert_eq!(
        (&l["content"], &l["gib"], &l["until"]["kind"]),
        (&json!("cache"), &json!(1), &json!("keep"))
    );
    assert_eq!(World::answer(&out, "cache-tool").0, "keep", "{}", out.all());
    assert!(
        out.out.contains("the cache uses 0.0 GiB of its 1 GiB"),
        "{}",
        out.all()
    );
    // A round again changes nothing; a new size changes the promise.
    let again = w.fx.run_env(&w.fx.root, &["room", "end"], &[]);
    assert!(!again.out.contains("cache tool:"), "{}", again.all());
    w.config("room: {end: true, caches: [{name: tool, path: ~/.cache/tool, gib: 2}]}\n");
    let out = w.fx.run_env(&w.fx.root, &["room", "end"], &[]);
    assert!(
        out.out.contains("cache tool: its lease now promises 2 GiB"),
        "{}",
        out.all()
    );
    assert!(cache.join("blob").exists());
    // A config that names a cache badly is refused whole.
    w.config("room: {end: true, caches: [{name: tool, path: .cache/tool, gib: 2}]}\n");
    let out = w.fx.run_env(&w.fx.root, &["room", "end"], &[]);
    assert_eq!(out.code, Some(1), "{}", out.all());
    assert!(out.err.contains("must be absolute"), "{}", out.all());
}

#[test]
fn an_ended_job_with_everything_pushed_ends_and_nothing_changes() {
    let w = world();
    let repo = w.job("one");
    let before = fs::read(w.leases.join("one.json")).unwrap();
    let out = w.end();
    assert_eq!(World::answer(&out, "one").0, "end", "{}", out.all());
    assert!(out.out.contains("nothing was removed"));
    assert!(repo.join("a").exists());
    assert_eq!(fs::read(w.leases.join("one.json")).unwrap(), before);
    assert_eq!(fs::read_dir(&w.leases).unwrap().count(), 1);
}

#[test]
fn whatever_git_lacks_holds_the_folder() {
    let w = world();
    let mut want: Vec<(&str, &str)> = Vec::new();
    let mut job = |id: &'static str, reason: &'static str| {
        want.push((id, reason));
        w.job(id)
    };

    fs::write(job("untracked", "repo: 1 file(s)").join("new"), "").unwrap();
    fs::write(job("changed", "lacks: a").join("a"), "b").unwrap();
    let r = job("ignored", "out/key (ignored)");
    fs::create_dir(r.join("out")).unwrap();
    fs::write(r.join("out/key"), "x").unwrap();
    let r = job("cache", "");
    fs::create_dir(r.join("out")).unwrap();
    fs::write(r.join("out/CACHEDIR.TAG"), TAG).unwrap();
    let r = job("fake-cache", "out/CACHEDIR.TAG (ignored)");
    fs::create_dir(r.join("out")).unwrap();
    fs::write(r.join("out/CACHEDIR.TAG"), "").unwrap();
    let r = job("hidden", "a (hidden from git status)");
    w.git(&r, &["update-index", "--assume-unchanged", "a"]);
    fs::write(r.join("a"), "b").unwrap();

    let r = job("branch", "1 unpushed commit(s)");
    w.git(&r, &["checkout", "-qb", "side"]);
    w.commit(&r, "s");
    w.git(&r, &["checkout", "-q", "main"]);
    let r = job("stashes", "unpushed commit(s)");
    for text in ["b", "c"] {
        fs::write(r.join("a"), text).unwrap();
        w.git(&r, &["stash", "-q"]);
    }
    w.git(&r, &["stash", "drop", "-q"]);
    let r = job("detached", "1 unpushed commit(s)");
    w.git(&r, &["checkout", "-q", "--detach"]);
    w.commit(&r, "d");
    let r = job("deleted-there", "1 unpushed commit(s)");
    w.git(&r, &["checkout", "-qb", "gone"]);
    w.commit(&r, "g");
    w.git(&r, &["push", "-q", "origin", "gone"]);
    w.git(&w.fx.p("origin.git"), &["branch", "-qD", "gone"]);
    let r = job("remote-inside", "1 unpushed commit(s)");
    w.commit(&r, "i");
    let inside = w.jobs.join("remote-inside/copy.git");
    let inside = inside.to_str().unwrap();
    w.git(&r, &["clone", "-q", "--bare", ".", inside]);
    w.git(&r, &["remote", "add", "copy", inside]);
    let r = job("no-answer", "could not compare its commits");
    w.commit(&r, "n");
    w.git(&r, &["remote", "set-url", "origin", "/no/such/repo"]);
    let r = job("used", "worktrees elsewhere use it");
    let elsewhere = w.fx.p("elsewhere");
    w.git(
        &r,
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            elsewhere.to_str().unwrap(),
        ],
    );

    let out = w.end();
    for (id, reason) in want {
        let (word, why) = World::answer(&out, id);
        let expected = if reason.is_empty() { "end" } else { "stays" };
        assert_eq!(word, expected, "{id}: {}", out.all());
        assert!(why.contains(reason), "{id}: {why}");
    }
}

#[test]
fn a_linked_worktree_can_lose_only_a_detached_head() {
    let w = world();
    let main = w.fx.p("main");
    w.git(&w.fx.root, &["clone", "-q", "origin.git", "main"]);
    for (id, how) in [("on-branch", "-b"), ("on-none", "--detach")] {
        let dir = w.jobs.join(id);
        let mut args = vec!["worktree", "add", "-q", how];
        if how == "-b" {
            args.push("side");
        }
        args.push(dir.to_str().unwrap());
        w.git(&main, &args);
        w.commit(&dir, id);
        w.lease(id, &dir, &ended());
    }
    let out = w.end();
    assert_eq!(World::answer(&out, "on-branch").0, "end", "{}", out.all());
    let (word, why) = World::answer(&out, "on-none");
    assert_eq!(word, "stays");
    assert!(why.contains("1 unpushed commit(s)"), "{why}");
}

#[test]
fn whoever_uses_the_folder_holds_it() {
    let w = world();
    for id in ["process", "locked", "mounted", "outer"] {
        w.job(id);
    }
    let inner = w.jobs.join("outer/inner");
    fs::create_dir(&inner).unwrap();
    w.lease("inner", &inner, &ended());
    let mut child = Command::new("sleep")
        .arg("60")
        .current_dir(w.jobs.join("process/repo"))
        .stdin(Stdio::null())
        .spawn()
        .unwrap();
    let lock = fs::File::create(w.leases.join("locked.lock")).unwrap();
    lock.lock().unwrap();
    let mount = w.jobs.join("mounted/repo");
    tool(
        &w.fx,
        "docker",
        &format!(
            "case $1 in ps) echo c1 ;; *) printf '/box\\t%s\\n' '{}' ;; esac",
            mount.display()
        ),
    );
    let out = w.end();
    child.kill().unwrap();
    child.wait().unwrap();
    for (id, reason) in [
        ("process", "sleep ("),
        ("locked", "holds its lock"),
        ("mounted", "containers that mount it: box"),
        ("outer", "other leased folders lie inside"),
    ] {
        let (word, why) = World::answer(&out, id);
        assert_eq!(word, "stays", "{id}: {}", out.all());
        assert!(why.contains(reason), "{id}: {why}");
    }
    assert_eq!(World::answer(&out, "inner").0, "end", "{}", out.all());

    tool(&w.fx, "docker", "echo no daemon >&2; exit 1");
    let out = w.end();
    let (word, why) = World::answer(&out, "inner");
    assert_eq!(word, "stays");
    assert!(why.contains("no daemon"), "{why}");
}

#[test]
fn a_branch_ends_its_lease_only_with_a_merged_commit_of_its_own() {
    let w = world();
    let work = w.fx.p("work");
    w.git(&w.fx.root, &["clone", "-q", "origin.git", "work"]);
    let take = |branch: &str, id: &str| {
        w.git(&work, &["checkout", "-q", branch]);
        let args = [
            "room",
            "take",
            id,
            "--gib",
            "1",
            "--until",
            "branch-merged",
            "--why",
            "x",
            "--content",
            "remake",
        ];
        let out = w.fx.run_env(&work, &args, &[]);
        assert_eq!(out.code, Some(0), "{}", out.all());
        // Out of the way of the branches checked out here.
        let to = w.jobs.join(id);
        fs::rename(work.join(id), &to).unwrap();
        let file = w.leases.join(format!("{id}.json"));
        let mut l: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
        l["path"] = json!(to);
        fs::write(&file, l.to_string()).unwrap();
    };
    for b in ["new", "followed", "worked", "ready", "open"] {
        w.git(&work, &["branch", "-q", b, "main"]);
    }
    w.git(&work, &["checkout", "-q", "ready"]);
    w.commit(&work, "ready-1");
    for b in ["new", "followed", "worked", "ready", "open"] {
        take(b, b);
    }
    w.git(&work, &["checkout", "-q", "open"]);
    w.commit(&work, "open-1");
    // `ready` merges with a merge commit, `worked` by fast-forward.
    w.git(&work, &["checkout", "-q", "main"]);
    w.git(&work, &["merge", "-q", "--no-ff", "-m", "merge", "ready"]);
    w.git(&work, &["checkout", "-q", "worked"]);
    w.git(&work, &["merge", "-q", "--ff-only", "main"]);
    w.commit(&work, "worked-1");
    w.git(&work, &["push", "-q", "origin", "worked:main"]);
    w.git(&work, &["checkout", "-q", "followed"]);
    w.git(&work, &["merge", "-q", "--ff-only", "main"]);

    // `stacked` begins on the work of another branch, which is then merged;
    // `moved` follows that branch once more after its lease was taken.
    w.git(&work, &["checkout", "-q", "-b", "base", "main"]);
    w.commit(&work, "base-1");
    for b in ["stacked", "moved"] {
        w.git(&work, &["branch", "-q", b, "base"]);
        take(b, b);
    }
    w.git(&work, &["checkout", "-q", "base"]);
    w.commit(&work, "base-2");
    w.git(&work, &["checkout", "-q", "moved"]);
    w.git(&work, &["merge", "-q", "--ff-only", "base"]);
    w.git(&work, &["checkout", "-q", "main"]);
    w.git(&work, &["pull", "-q", "--ff-only", "origin", "main"]);
    w.git(&work, &["merge", "-q", "--no-ff", "-m", "base", "base"]);
    w.git(&work, &["push", "-q", "origin", "main"]);

    let out = w.end();
    for (id, word, reason) in [
        ("stacked", "keep", "has not moved"),
        ("moved", "keep", "never had a commit of its own"),
        ("new", "keep", "has not moved"),
        ("followed", "keep", "only followed other branches"),
        ("worked", "end", ""),
        ("ready", "end", ""),
        ("open", "keep", "1 commit(s) not in origin/main"),
    ] {
        let got = World::answer(&out, id);
        assert_eq!(got.0, word, "{id}: {}", out.all());
        assert!(got.1.contains(reason), "{id}: {}", got.1);
    }
}

#[test]
fn a_lease_that_cannot_be_read_stays_and_days_need_the_clock() {
    let w = world();
    let plain = w.jobs.join("plain");
    fs::create_dir(&plain).unwrap();
    w.lease("plain", &plain, &json!({ "kind": "days", "days": 1 }));
    fs::write(w.leases.join("half.json"), "{").unwrap();
    let out = w.end();
    // It may be the lease of a folder inside this one.
    let (word, why) = World::answer(&out, "plain");
    assert_eq!(word, "stays", "{}", out.all());
    assert!(why.contains("half.json"), "{why}");
    assert!(
        out.out.contains("its lease cannot be read"),
        "{}",
        out.all()
    );
    fs::remove_file(w.leases.join("half.json")).unwrap();
    assert_eq!(World::answer(&w.end(), "plain").0, "end");
    tool(&w.fx, "timedatectl", "echo no");
    let out = w.end();
    let (word, why) = World::answer(&out, "plain");
    assert_eq!(word, "stays");
    assert!(why.contains("not synchronised"), "{why}");
}

#[test]
fn a_folder_inside_a_checkout_stays_while_git_lacks_a_file_of_it() {
    let w = world();
    let top = w.fx.p("top");
    w.git(&w.fx.root, &["clone", "-q", "origin.git", "top"]);
    let origin = w.fx.p("origin.git");
    let origin = origin.to_str().unwrap();
    for id in ["clean", "changed", "untracked", "nested"] {
        let d = top.join(id);
        fs::create_dir(&d).unwrap();
        fs::write(d.join("in"), "x").unwrap();
    }
    w.git(&top, &["add", "."]);
    w.git(&top, &["commit", "-qm", "folders"]);
    fs::write(top.join("changed/in"), "y").unwrap();
    fs::write(top.join("untracked/new"), "y").unwrap();
    // A clone inside answers for itself, below an ignored folder too.
    w.git(&top, &["clone", "-q", origin, "nested/repo"]);
    fs::create_dir_all(top.join("out/ignored")).unwrap();
    fs::write(top.join("out/ignored/o"), "y").unwrap();
    fs::create_dir_all(top.join("out/cache")).unwrap();
    fs::write(top.join("out/cache/CACHEDIR.TAG"), TAG).unwrap();
    fs::write(top.join("out/cache/o"), "y").unwrap();
    fs::create_dir_all(top.join("out/clone")).unwrap();
    w.git(&top, &["clone", "-q", origin, "out/clone/repo"]);
    // What stands beside a leased folder is not its concern.
    fs::write(top.join("beside"), "y").unwrap();
    for id in ["clean", "changed", "untracked", "nested"] {
        w.lease(id, &top.join(id), &ended());
    }
    for id in ["ignored", "cache", "clone"] {
        w.lease(id, &top.join("out").join(id), &ended());
    }
    let out = w.end();
    for (id, reason) in [
        ("changed", "1 file(s) the repository lacks: changed/in"),
        ("untracked", "1 file(s) the repository lacks: untracked/new"),
        ("ignored", "out/ignored/o (ignored)"),
    ] {
        let (word, why) = World::answer(&out, id);
        assert_eq!(word, "stays", "{id}: {}", out.all());
        assert!(why.contains(reason), "{id}: {why}");
    }
    for id in ["clean", "nested", "cache", "clone"] {
        assert_eq!(World::answer(&out, id).0, "end", "{id}: {}", out.all());
    }
}

#[test]
fn a_newer_lease_inside_a_leased_folder_holds_the_outer_one_only() {
    let w = world();
    for id in ["outer", "beside"] {
        fs::create_dir_all(w.jobs.join(id).join("inner")).unwrap();
        w.lease(id, &w.jobs.join(id), &ended());
    }
    let inner = json!({ "schema": "room-lease.v9", "path": w.jobs.join("outer/inner") });
    fs::write(w.leases.join("inner.json"), inner.to_string()).unwrap();
    let out = w.end();
    let (word, why) = World::answer(&out, "outer");
    assert_eq!(word, "stays", "{}", out.all());
    assert!(why.contains("inner.json"), "{why}");
    assert_eq!(World::answer(&out, "beside").0, "end", "{}", out.all());
}
