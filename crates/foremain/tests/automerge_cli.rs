//! `foremain forge pr automerge` on the built binary, against a fake `gh`
//! that answers `pr view` from files and logs `pr merge` calls: auto-merge
//! is turned on at once, after a passing review round, and never after a
//! failing one or a timeout.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Sb {
    _dir: tempfile::TempDir,
    root: PathBuf,
}

impl Sb {
    fn new(pr_state: &str, reviews: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let sb = Sb { _dir: dir, root };
        let repo = sb.repo();
        fs::create_dir_all(&repo).unwrap();
        let git = |args: &[&str]| {
            let ok = Command::new("git")
                .args(args)
                .current_dir(&repo)
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .status()
                .unwrap()
                .success();
            assert!(ok, "git {args:?}");
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["remote", "add", "origin", "https://github.com/o/r.git"]);
        let gh = sb.root.join("gh");
        fs::create_dir_all(sb.root.join("bin")).unwrap();
        fs::create_dir_all(&gh).unwrap();
        fs::write(
            gh.join("pr.json"),
            format!(
                r#"{{"number":230,"title":"t","state":"{pr_state}","headRefName":"track/x","headRefOid":"abc123","baseRefName":"main"}}"#
            ),
        )
        .unwrap();
        fs::write(
            gh.join("reviews.json"),
            format!(r#"{{"reviews":{reviews}}}"#),
        )
        .unwrap();
        let g = gh.display();
        let script = format!(
            "#!/bin/sh\ncase \"$*\" in\n  --version) echo 'gh version 0.0.0-test' ;;\n  'pr merge'*) echo \"$*\" >> '{g}/merges.log' ;;\n  *'--json reviews'*) cat '{g}/reviews.json' ;;\n  'pr view'*) cat '{g}/pr.json' ;;\n  *) echo \"fake gh: unexpected: $*\" >&2; exit 1 ;;\nesac\n"
        );
        let p = sb.root.join("bin/gh");
        fs::write(&p, script).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        sb
    }

    fn repo(&self) -> PathBuf {
        self.root.join("repo")
    }

    fn cmd(&self, dir: &Path, extra: &[(&str, &str)], args: &[&str]) -> Output {
        let mut c = Command::new(env!("CARGO_BIN_EXE_foremain"));
        c.env_clear().current_dir(dir).args(args);
        let r = |p: &str| self.root.join(p).to_string_lossy().into_owned();
        let path = format!("{}:{}", r("bin"), std::env::var("PATH").unwrap_or_default());
        c.env("HOME", &self.root)
            .env("XDG_STATE_HOME", r("state"))
            .env("XDG_CONFIG_HOME", r("config"))
            .env("FOREMAIN_OWNER", "o")
            .env("FOREMAIN_BUS", "w")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("PATH", path);
        for (k, v) in extra {
            c.env(k, v);
        }
        c.output().unwrap()
    }

    fn automerge(&self, extra: &[&str]) -> Output {
        let mut args = vec!["forge", "pr", "automerge", "230", "--repo", "o/r"];
        args.extend(extra);
        self.cmd(
            &self.repo(),
            &[("FOREMAIN_SESSION_ID", "lane-1-sid")],
            &args,
        )
    }

    fn merges(&self) -> String {
        fs::read_to_string(self.root.join("gh/merges.log")).unwrap_or_default()
    }
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

#[test]
fn without_review_it_turns_auto_merge_on_at_once() {
    let sb = Sb::new("OPEN", "[]");
    let o = sb.automerge(&["--method", "merge"]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert_eq!(out(&o).trim(), "pr #230: auto-merge on");
    assert_eq!(sb.merges().trim(), "pr merge 230 --repo o/r --auto --merge");
}

#[test]
fn a_ready_verdict_on_the_bus_turns_it_on_and_changes_requested_does_not() {
    let sb = Sb::new("OPEN", "[]");
    let post = sb.cmd(
        &sb.repo(),
        &[
            ("FOREMAIN_AGENT_NAME", "reviewer-1"),
            ("FOREMAIN_SESSION_ID", "rev-sid"),
        ],
        &[
            "bus",
            "post",
            "info",
            "review of #230: no findings\nverdict: ready",
        ],
    );
    assert!(post.status.success(), "{}", err(&post));
    let o = sb.automerge(&["--on-review", "--timeout", "30s"]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert_eq!(
        out(&o).trim(),
        "pr #230: auto-merge on (verdict ready from reviewer-1)"
    );
    assert_eq!(sb.merges().trim(), "pr merge 230 --repo o/r --auto");

    let sb = Sb::new(
        "OPEN",
        r#"[{"author":{"login":"bob"},"state":"CHANGES_REQUESTED","commit":{"oid":"abc123"}}]"#,
    );
    let o = sb.automerge(&["--on-review", "--timeout", "30s"]);
    assert_eq!(o.status.code(), Some(1), "{}", err(&o));
    assert_eq!(
        out(&o).trim(),
        "pr #230: changes requested by bob; auto-merge not turned on"
    );
    assert_eq!(sb.merges(), "");
}

#[test]
fn no_verdict_times_out_with_exit_3_and_a_merged_pr_needs_nothing() {
    let sb = Sb::new("OPEN", "[]");
    let o = sb.automerge(&["--on-review", "--timeout", "1s"]);
    assert_eq!(o.status.code(), Some(3), "{}", err(&o));
    assert_eq!(
        out(&o).trim(),
        "timed out after 1s: pr #230: no review verdict yet; auto-merge not turned on"
    );
    assert_eq!(sb.merges(), "");

    let sb = Sb::new("MERGED", "[]");
    let o = sb.automerge(&["--on-review", "--timeout", "30s"]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert_eq!(out(&o).trim(), "pr #230: already merged");
    assert_eq!(sb.merges(), "");
}
