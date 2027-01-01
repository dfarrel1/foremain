//! `foremain scratch clean` and the keeper's run of it (design 30.10), in a
//! world of its own: a temporary home and temp folder, and a fake docker.
#![cfg(unix)]

mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use common::Fx;
use serde_json::Value;

/// Set the time of last change of everything under `p` to 2020.
fn age(p: &Path) {
    if p.is_dir() && !p.is_symlink() {
        for e in fs::read_dir(p).unwrap().flatten() {
            age(&e.path());
        }
    }
    let ok = Command::new("touch")
        .args(["-h", "-t", "202001010000"])
        .arg(p)
        .status()
        .unwrap()
        .success();
    assert!(ok, "touch {}", p.display());
}

fn file(p: &Path, text: &str) {
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
}

fn target(dir: &Path) -> PathBuf {
    file(
        &dir.join("CACHEDIR.TAG"),
        "Signature: 8a477f597d28d172789f06886806bc55\n# This file is a cache directory tag created by cargo.\n",
    );
    file(&dir.join(".rustc_info.json"), "{}");
    file(&dir.join("debug/app"), &"x".repeat(50_000));
    age(dir);
    dir.to_path_buf()
}

fn world() -> Fx {
    let fx = Fx::new();
    fs::create_dir_all(fx.config.join("foremain")).unwrap();
    fx
}

fn configure(fx: &Fx, text: &str) {
    fs::write(fx.config.join("foremain/config.yaml"), text).unwrap();
}

fn json(fx: &Fx, args: &[&str]) -> Value {
    let mut a = vec!["scratch", "clean", "--json"];
    a.extend(args);
    let out = fx.run(&fx.root, &a);
    assert_eq!(out.code, Some(0), "{}", out.all());
    serde_json::from_str(&out.out).unwrap()
}

/// Why `what` is kept.
fn kept(v: &Value, what: &Path) -> String {
    let w = what.display().to_string();
    v["kept"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["what"] == *w)
        .and_then(|i| i["kept"].as_str())
        .unwrap_or_else(|| panic!("{w} is not on the kept list: {v:#}"))
        .to_owned()
}

fn goes(v: &Value, what: &Path) -> bool {
    let w = what.display().to_string();
    v["garbage"]
        .as_array()
        .unwrap()
        .iter()
        .any(|i| i["what"] == *w)
}

fn log(fx: &Fx) -> Vec<Value> {
    fs::read_to_string(fx.state.join("foremain/disk/cleaned.jsonl"))
        .unwrap_or_default()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

#[test]
fn a_list_removes_nothing_and_a_run_removes_and_logs_the_garbage() {
    let fx = world();
    let garbage = [
        target(&fx.home.join("old/target")),
        fx.tmp.join("org.chromium.Chromium.aBcDeF"),
        fx.tmp.join("one-12"),
        fx.tmp.join("run.log"),
        fx.home.join(".npm/_cacache"),
    ];
    file(&garbage[1].join("Default/Cookies"), "x");
    file(&garbage[2].join("DevToolsActivePort"), "1");
    fs::create_dir_all(garbage[2].join("Default")).unwrap();
    file(&garbage[3], "line\n");
    file(&garbage[4].join("content-v2/a"), "x");
    file(&garbage[4].join("index-v5/a"), "x");
    for g in &garbage {
        age(g);
    }
    let fresh = target(&fx.home.join("new/target"));
    fs::write(fresh.join("debug/app"), "just built").unwrap();

    let v = json(&fx, &[]);
    for g in &garbage {
        assert!(goes(&v, g), "{} should go: {v:#}", g.display());
        assert!(g.exists(), "a list removes nothing");
    }
    assert!(!goes(&v, &fresh));
    let recent = &v["recent"][0];
    assert_eq!(recent["what"], fresh.display().to_string());
    assert_eq!(recent["kept"], "goes after 4 days unchanged");
    assert_eq!(log(&fx).len(), 0);

    let out = fx.run(&fx.root, &["scratch", "clean", "--apply"]);
    assert_eq!(out.code, Some(0), "{}", out.all());
    assert!(garbage.iter().all(|g| !g.exists()), "{}", out.all());
    assert!(fresh.join("debug/app").exists());
    assert!(fx.home.join("old").exists(), "only the target folder goes");
    let log = log(&fx);
    assert_eq!(log.len(), garbage.len());
    for l in &log {
        assert!(l["at"].is_string() && l["bytes"].is_u64());
        assert!(!l["what"].as_str().unwrap().is_empty() && !l["why"].as_str().unwrap().is_empty());
    }
}

#[test]
fn unsaved_git_work_in_a_folder_that_would_go_is_kept() {
    let fx = world();
    configure(&fx, "disk: {temp: ['scrap-*']}\n");
    fx.git(&fx.root, &["init", "-q", "--bare", "origin.git"]);
    let origin = fx.p("origin.git").display().to_string();
    let clone = |name: &str| {
        let r = fx.tmp.join(name).join("inner/repo");
        fs::create_dir_all(&r).unwrap();
        fx.git(&r, &["init", "-q"]);
        fx.git(&r, &["remote", "add", "origin", &origin]);
        fx.commit(&r, "a", name, "first");
        fx.git(&r, &["push", "-q", "origin", &format!("HEAD:{name}")]);
        r
    };
    clone("scrap-pushed");
    let r = clone("scrap-unpushed");
    fx.commit(&r, "b", "b", "never pushed");
    let r = clone("scrap-changed");
    fs::write(r.join("a"), "changed").unwrap();
    let r = clone("scrap-untracked");
    fs::write(r.join("notes"), "new").unwrap();
    let r = clone("scrap-stashed");
    fs::write(r.join("a"), "changed").unwrap();
    fx.git(&r, &["stash", "-q"]);
    // A target folder holding a repository is no different.
    let t = target(&fx.home.join("p/target"));
    fx.git(&t, &["init", "-q", "fixture"]);
    fx.commit(&t.join("fixture"), "a", "a", "only here");
    age(&t);
    age(&fx.tmp);

    let v = json(&fx, &["--apply"]);
    assert!(goes(&v, &fx.tmp.join("scrap-pushed")), "{v:#}");
    assert!(!fx.tmp.join("scrap-pushed").exists());
    for (n, why) in [
        ("scrap-unpushed", "is on no remote"),
        ("scrap-changed", "uncommitted"),
        ("scrap-untracked", "uncommitted"),
        ("scrap-stashed", "a stash"),
    ] {
        let p = fx.tmp.join(n);
        assert!(kept(&v, &p).contains(why), "{n}: {}", kept(&v, &p));
        assert!(p.join("inner/repo/a").exists());
    }
    assert!(kept(&v, &t).contains("is on no remote"));
    assert!(t.join("fixture/a").exists());
}

#[test]
fn what_is_unknown_skipped_tracked_or_in_use_is_kept() {
    let fx = world();
    configure(&fx, "disk: {skip: [~/precious]}\n");
    let unknown = fx.tmp.join("thesis");
    file(&unknown.join("chapter.txt"), "words");
    age(&unknown);
    let skipped = target(&fx.home.join("precious/target"));
    let repo = fx.newrepo("home/tracked");
    let tracked = target(&repo.join("target"));
    fx.git(&repo, &["add", "-f", "target/debug/app"]);
    let busy = target(&fx.home.join("busy/target"));
    let mut child = Command::new("sleep")
        .arg("60")
        .current_dir(busy.join("debug"))
        .spawn()
        .unwrap();
    let linked = target(&fx.home.join("linked/target"));
    fs::create_dir_all(fx.home.join("bin")).unwrap();
    std::os::unix::fs::symlink(linked.join("debug/app"), fx.home.join("bin/app")).unwrap();

    let v = json(&fx, &["--apply"]);
    child.kill().unwrap();
    child.wait().unwrap();
    for (p, why) in [
        (&unknown, "not recognised"),
        (&skipped, "disk.skip"),
        (&tracked, "git tracks"),
        (&busy, "a running process uses"),
        (&linked, "a command is linked"),
    ] {
        assert!(kept(&v, p).contains(why), "{}", kept(&v, p));
        assert!(p.exists());
    }
    assert_eq!(log(&fx).len(), 0, "nothing removed, nothing logged");
}

#[test]
fn a_target_of_a_work_tree_whose_repository_is_gone_goes() {
    let fx = world();
    let t = target(&fx.home.join("tree/target"));
    file(
        &fx.home.join("tree/.git"),
        "gitdir: /no/such/repo/.git/worktrees/tree\n",
    );
    let v = json(&fx, &["--apply", "--kind", "target"]);
    assert!(goes(&v, &t) && !t.exists(), "{v:#}");
}

/// The journal is root's: its size is listed, and nothing is run to trim it.
#[test]
fn a_large_journal_is_listed_and_never_trimmed() {
    let fx = world();
    let asked = fx.p("asked");
    for tool in ["journalctl", "sudo"] {
        let bin = fx.bin.join(tool);
        file(
            &bin,
            &format!(
                "#!/bin/sh\necho {tool} \"$@\" >> {}\necho 'Archived and active journals take up 3.9G in the file system.'\n",
                asked.display()
            ),
        );
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let v = json(&fx, &["--apply"]);
    assert!(kept(&v, Path::new("the system journal")).contains("--vacuum-size"));
    assert_eq!(
        fs::read_to_string(asked).unwrap(),
        "journalctl --disk-usage\n"
    );
}

/// A docker that answers from files and records what it is asked to do.
fn fake_docker(fx: &Fx, ps_fails: bool) -> (String, PathBuf) {
    let anon = "a".repeat(64);
    let mounted = fx.home.join("mounted");
    let df = serde_json::json!({
        "Images": [
            {"ID": "sha256:untagged", "Repository": "<none>", "Tag": "<none>", "Containers": "0", "CreatedAt": "2020-01-01 00:00:00 +0000 UTC", "UniqueSize": "1GB"},
            {"ID": "sha256:running", "Repository": "<none>", "Tag": "<none>", "Containers": "1", "CreatedAt": "2020-01-01 00:00:00 +0000 UTC", "UniqueSize": "1GB"},
        ],
        "Volumes": [
            {"Name": anon, "Links": "0", "Labels": "com.docker.volume.anonymous=", "Size": "5MB"},
            {"Name": "b".repeat(64), "Links": "1", "Labels": "com.docker.volume.anonymous=", "Size": "5MB"},
            {"Name": "pgdata", "Links": "0", "Labels": "", "Size": "7GB"},
        ],
        "BuildCache": [],
    });
    let asked = fx.p("docker-asked");
    file(&fx.p("docker-look"), "0 empty\n");
    file(
        &fx.p("docker-made"),
        &format!("{anon} 2020-01-01T00:00:00Z\n"),
    );
    file(&fx.p("docker-df.json"), &df.to_string());
    let ps = if ps_fails {
        "echo broken >&2; exit 1"
    } else {
        "echo c1"
    };
    let script = format!(
        "#!/bin/sh\ncase \"$1 $2\" in\n'ps '*) {ps} ;;\n'images '*) echo busybox:latest ;;\n'run '*) cat {} ;;\n'inspect '*) echo 'true true {}' ;;\n'system df') cat {} ;;\n'volume inspect') cat {} ;;\n'info '*) echo {} ;;\n*) echo \"$@\" >> {} ;;\nesac\n",
        fx.p("docker-look").display(),
        mounted.display(),
        fx.p("docker-df.json").display(),
        fx.p("docker-made").display(),
        fx.root.display(),
        asked.display()
    );
    let bin = fx.bin.join("docker");
    file(&bin, &script);
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
    (anon, asked)
}

#[test]
fn docker_loses_only_unnamed_and_unused_things_and_mounted_folders_stay() {
    let fx = world();
    let (anon, asked) = fake_docker(&fx, false);
    let mounted = target(&fx.home.join("mounted/app/target"));
    let v = json(&fx, &["--apply"]);
    let asked = fs::read_to_string(asked).unwrap();
    assert_eq!(
        asked.lines().collect::<Vec<_>>(),
        [
            "image rm sha256:untagged".to_owned(),
            format!("volume rm {anon}")
        ]
    );
    assert!(kept(&v, Path::new("pgdata")).contains("named volume"));
    assert!(kept(&v, &mounted).contains("a running container mounts"));
    assert!(mounted.exists());
    assert_eq!(log(&fx).len(), 2);
}

#[test]
fn an_empty_volume_made_lately_or_at_an_unknown_time_is_kept() {
    for made in ["", "2099-01-01T00:00:00Z"] {
        let fx = world();
        let (anon, asked) = fake_docker(&fx, false);
        file(&fx.p("docker-made"), &format!("{anon} {made}\n"));
        let v = json(&fx, &["--apply", "--kind", "volume"]);
        assert_eq!(v["recent"][0]["what"], anon, "{v:#}");
        assert!(!asked.exists(), "docker was asked to remove something");
    }
}

#[test]
fn an_unnamed_volume_with_anything_in_it_or_that_cannot_be_read_is_kept() {
    for (said, why) in [
        ("0 files dump.sql\n", "dump.sql"),
        ("0 data \n", "a Postgres database"),
        ("", "could not be read"),
    ] {
        let fx = world();
        let (anon, asked) = fake_docker(&fx, false);
        file(&fx.p("docker-look"), said);
        let v = json(&fx, &["--apply", "--kind", "volume"]);
        assert!(kept(&v, Path::new(&anon)).contains(why), "{v:#}");
        assert!(!asked.exists(), "docker was asked to remove something");
    }
}

#[test]
fn nothing_goes_when_the_containers_cannot_be_read_or_the_log_cannot_be_written() {
    let fx = world();
    let t = target(&fx.home.join("p/target"));
    fake_docker(&fx, true);
    let out = fx.run(&fx.root, &["scratch", "clean", "--apply"]);
    assert_eq!(out.code, Some(2), "{}", out.all());
    assert!(out.err.contains("nothing was removed") && t.exists());

    fs::remove_file(fx.bin.join("docker")).unwrap();
    file(
        &fx.state.join("foremain/disk"),
        "a file where the log folder goes",
    );
    let v = json(&fx, &["--apply"]);
    assert!(kept(&v, &t).contains("disk") && t.exists());
}

/// The keeper cleans by itself: every disk counts as low when low is under
/// 90 % free.
#[test]
fn the_keeper_cleans_a_low_disk_when_told_to() {
    let fx = world();
    for tool in ["df", "touch"] {
        let p = std::env::split_paths(&std::env::var_os("PATH").unwrap())
            .map(|d| d.join(tool))
            .find(|p| p.is_file())
            .unwrap();
        std::os::unix::fs::symlink(p, fx.bin.join(tool)).unwrap();
    }
    let t = target(&fx.home.join("p/target"));
    let keep = fx.tmp.join("unknown");
    file(&keep.join("f"), "x");
    age(&keep);
    let once = || {
        let out = fx.run(&fx.root, &["sessions", "keeper", "run", "--once"]);
        assert_eq!(out.code, Some(0), "{}", out.all());
        out.all()
    };
    let last = fx.state.join("foremain/disk/last.json");
    configure(&fx, "disk: {free_below: 90, free_to: 90}\n");
    assert!(!once().contains("disk care"));
    assert!(t.exists() && !last.exists(), "off unless turned on");

    configure(&fx, "disk: {clean: on, free_below: 90, free_to: 90}\n");
    let said = once();
    assert!(said.contains("disk care"), "{said}");
    for _ in 0..300 {
        if last.exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let own = fs::read_to_string(fx.state.join("foremain/disk-care.log")).unwrap_or_default();
    assert!(!t.exists(), "{said}\n{own}");
    assert!(keep.join("f").exists());
    assert_eq!(log(&fx).len(), 1);
    assert!(!once().contains("disk care"), "not again at once");
}
