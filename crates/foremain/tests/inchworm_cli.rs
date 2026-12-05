//! `foremain inchworm check`, `fix` and `status` (design 38) over a real git
//! repository and a record root laid out as the cloud-horse relay writes it.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

fn git(dir: &Path, args: &[&str]) -> String {
    let o = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .output()
        .expect("git");
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).trim().to_owned()
}

fn commit(dir: &Path, file: &str) -> String {
    let p = dir.join(file);
    fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    let n = fs::read_to_string(&p).unwrap_or_default();
    fs::write(&p, format!("{n}x\n")).expect("write");
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", file]);
    git(dir, &["rev-parse", "HEAD"])
}

fn foremain(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_foremain"))
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("run foremain")
}

fn job(root: &Path, name: &str, commit: &str) -> String {
    let p = root.join("queue").join(name);
    fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    fs::write(
        &p,
        format!("#!/usr/bin/env bash\ngit clone https://github.com/o/r.git r\ngit -C r checkout {commit}\n./founder.sh\n"),
    )
    .expect("job");
    p.to_string_lossy().into_owned()
}

fn out(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

#[test]
fn held_at_step_13_then_released_by_a_fix_and_a_probe_then_approved_from_the_record() {
    let t = tempfile::tempdir().expect("tmp");
    let repo = t.path().join("repo");
    fs::create_dir_all(&repo).expect("mkdir");
    git(&repo, &["init", "-q"]);
    let c0 = commit(&repo, "README");
    let c1 = commit(&repo, "roles/join/tasks/main.yml");
    let c2 = commit(&repo, "docs/notes.md");
    let root = t.path().join("q");
    fs::create_dir_all(&root).expect("mkdir");
    let repo_s = repo.to_string_lossy().into_owned();
    let root_s = root.to_string_lossy().into_owned();

    fs::write(
        root.join("runs.tsv"),
        format!(
            "2026-12-04T20:00:00Z\ta-j15-founder-full-9\ta-j15-founder-full\tk9\t{c0}\t0\t10800\n\
             2026-12-05T01:00:00Z\ta-j15-founder-full-10\ta-j15-founder-full\tk10\t{c0}\t1\t10800\n"
        ),
    )
    .expect("runs");
    fs::write(
        root.join("failures.tsv"),
        format!("2026-12-05T01:00:00Z\ta-j15-founder-full-10\tk10\t{c0}\taaaaaaaaaaaa\t1\ts\t\tbbbbbbbbbbbb\n"),
    )
    .expect("failures");

    // Held: no fix named.
    let script = job(&root, "a-j15-founder-full-11", &c2);
    let args = [
        "inchworm", "check", &script, "--root", &root_s, "--repo", &repo_s,
    ];
    let o = foremain(&args);
    assert_eq!(o.status.code(), Some(3), "{}", out(&o));
    assert!(out(&o).contains("inchworm: held at step 3"), "{}", out(&o));
    let held = fs::read_to_string(root.join("held/a-j15-founder-full-11")).expect("held");
    assert!(
        held.contains("need: aaaaaaaaaaaa - \"no fix named\""),
        "{held}"
    );
    let s = foremain(&["inchworm", "status", "--root", &root_s]);
    assert!(out(&s).contains("a-j15-founder-full-11"), "{}", out(&s));

    // A fix in c1, and a step-13 probe that passed on c1: c2 changed nothing
    // under roles/join, so the probe covers c2.
    let f = foremain(&[
        "inchworm",
        "fix",
        "--root",
        &root_s,
        "--fingerprint",
        "bbbbbbbbbbbb",
        "--class",
        "a-j15-founder-full",
        "--step",
        "join-13",
        "--fix",
        &c1,
        "--probe",
        "a-j15-step13-probe",
        "--path",
        "roles/join/**",
        "--by",
        "test",
    ]);
    assert_eq!(f.status.code(), Some(0), "{}", out(&f));
    let o = foremain(&args);
    assert_eq!(o.status.code(), Some(3), "{}", out(&o));
    assert!(
        out(&o).contains("probe a-j15-step13-probe has not passed"),
        "{}",
        out(&o)
    );
    let mut runs = fs::read_to_string(root.join("runs.tsv")).expect("runs");
    runs.push_str(&format!(
        "2026-12-05T03:00:00Z\ta-j15-step13-probe-1\ta-j15-step13-probe\tkp\t{c1}\t0\t600\n"
    ));
    fs::write(root.join("runs.tsv"), runs).expect("runs");
    let o = foremain(&args);
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    assert!(out(&o).contains("inchworm: approved now"), "{}", out(&o));
    assert!(!root.join("held/a-j15-founder-full-11").exists());
    let approval =
        fs::read_to_string(root.join("approvals/a-j15-founder-full").join(&c2)).expect("approval");
    assert!(approval.contains("path: roles/join/**"), "{approval}");

    // Step 1 now: a later commit outside roles/join is covered by the record.
    let c3 = commit(&repo, "docs/more.md");
    let script = job(&root, "a-j15-founder-full-12", &c3);
    let o = foremain(&[
        "inchworm", "check", &script, "--root", &root_s, "--repo", &repo_s,
    ]);
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    assert!(
        out(&o).contains("inchworm: approved (approvals/a-j15-founder-full/"),
        "{}",
        out(&o)
    );
    let log = fs::read_to_string(root.join("gate.log")).expect("gate.log");
    assert_eq!(log.lines().count(), 4, "{log}");
}

#[test]
fn a_probe_and_an_unreadable_script() {
    let t = tempfile::tempdir().expect("tmp");
    let root_s = t.path().to_string_lossy().into_owned();
    let script = job(t.path(), "a-p13-probe-3", "0123456789abcdef");
    let o = foremain(&["inchworm", "check", &script, "--root", &root_s]);
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    assert!(out(&o).contains("inchworm: probe"), "{}", out(&o));
    let o = foremain(&["inchworm", "check", "/nonexistent/job", "--root", &root_s]);
    assert_eq!(o.status.code(), Some(2), "{}", out(&o));
}
