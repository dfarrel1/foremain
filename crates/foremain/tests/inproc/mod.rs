//! Fixture repos and an in-process runner for the track, config and adopt tests.

#![allow(dead_code)]

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use foremain::repo::{Ctx, Io};
use foremain_core::time::Timestamp;

pub const NOW: &str = "2026-06-01T12:00:00Z";

/// A git repo in a temporary directory, with an identity for commits.
pub struct Fixture {
    pub root: PathBuf,
    _tmp: tempfile::TempDir,
}

pub fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

impl Fixture {
    pub fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(tmp.path()).unwrap().join("repo");
        fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        git(&root, &["config", "user.name", "t"]);
        git(
            &root,
            &["config", "user.email", &format!("t@{}", "example.com")],
        );
        git(&root, &["commit", "-q", "--allow-empty", "-m", "seed"]);
        Self { root, _tmp: tmp }
    }

    pub fn write(&self, rel: &str, text: &str) -> PathBuf {
        let p = self.root.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, text).unwrap();
        p
    }

    pub fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.root.join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
    }

    pub fn exists(&self, rel: &str) -> bool {
        self.root.join(rel).exists()
    }

    pub fn git(&self, args: &[&str]) -> String {
        git(&self.root, args)
    }

    pub fn run(&self, args: &[&str]) -> Run {
        run(&self.root, args, false)
    }

    /// Run as the `work` alias.
    pub fn work(&self, args: &[&str]) -> Run {
        run(&self.root, args, true)
    }
}

pub struct Run {
    pub code: u8,
    pub out: String,
    pub err: String,
}

pub fn run(cwd: &Path, args: &[&str], alias: bool) -> Run {
    let mut vars = BTreeMap::new();
    vars.insert("FOREMAIN_OWNER".to_owned(), "alice".to_owned());
    let ctx = Ctx {
        cwd: cwd.to_path_buf(),
        now: Timestamp::parse(NOW).unwrap(),
        host: "host-a".into(),
        vars,
        work_alias: alias,
    };
    let command_line: Vec<OsString> = if alias {
        let mut a: Vec<OsString> = vec!["work".into()];
        a.extend(args.iter().map(OsString::from));
        foremain::work_alias(a).expect("a work verb")
    } else {
        let mut a: Vec<OsString> = vec!["foremain".into()];
        a.extend(args.iter().map(OsString::from));
        a
    };
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = {
        let mut io = Io {
            out: &mut out,
            err: &mut err,
        };
        foremain::run_with(command_line, &ctx, &mut io)
    };
    Run {
        code,
        out: String::from_utf8(out).unwrap(),
        err: String::from_utf8(err).unwrap(),
    }
}
