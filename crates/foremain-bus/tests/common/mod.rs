//! Helpers for the bus tests: a sandbox environment (temporary HOME and XDG
//! directories, no identity variables) and git repositories.
#![allow(dead_code)]

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use foremain_bus::Env;
use foremain_bus::file::{Bus, Layout};
use foremain_core::bus::time::format_ts;
use foremain_core::bus::{Event, legacy_prefix, ulid};

pub struct Sandbox {
    pub dir: tempfile::TempDir,
    pub root: PathBuf,
    pub env: Env,
}

/// A sandbox with HOME and the XDG directories in a temporary directory.
/// `extra` sets more variables.
pub fn sandbox(extra: &[(&str, &str)]) -> Sandbox {
    let dir = tempfile::tempdir().unwrap();
    // git reports real paths; macOS temporary directories sit behind a link.
    let root = fs::canonicalize(dir.path()).unwrap();
    let mut env = Env::from_pairs([
        ("HOME", root.to_string_lossy().into_owned()),
        (
            "XDG_STATE_HOME",
            root.join("state").to_string_lossy().into_owned(),
        ),
        (
            "XDG_CONFIG_HOME",
            root.join("config").to_string_lossy().into_owned(),
        ),
        ("FOREMAIN_OWNER", "o".to_string()),
    ]);
    for (k, v) in extra {
        env.set(k, v);
    }
    Sandbox { dir, root, env }
}

pub fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

pub fn write(path: &Path, content: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

/// A git repository with one commit and the given files.
pub fn repo(parent: &Path, name: &str, files: &[(&str, &str)]) -> PathBuf {
    let r = parent.join(name);
    fs::create_dir_all(&r).unwrap();
    git(&r, &["init", "-q"]);
    git(
        &r,
        &[
            "commit",
            "-q",
            "--allow-empty",
            "--no-gpg-sign",
            "-m",
            "init",
        ],
    );
    for (rel, content) in files {
        write(&r.join(rel), content);
    }
    r
}

pub fn bus(env: &Env, name: &str) -> Bus {
    let cfg = foremain_bus::location::load_config(env).unwrap();
    Bus::new(Layout::new(env, name, cfg.legacy).unwrap())
}

pub fn now_ms() -> i64 {
    (foremain_bus::file::system_clock())()
}

static SEQ: AtomicU64 = AtomicU64::new(0);

/// Append a version 2 line straight to a namespace file (the file is the
/// contract), `age_secs` in the past.
pub fn add_line(
    b: &Bus,
    ns: &str,
    level: &str,
    session: &str,
    msg: &str,
    age_secs: i64,
    to: &[&str],
) {
    b.layout.prepare(ns).unwrap();
    let seq = SEQ.fetch_add(1, Ordering::SeqCst);
    let ts_ms = now_ms() - age_secs * 1000;
    let to: Vec<String> = to.iter().map(|s| (*s).to_string()).collect();
    let ev = Event {
        v: 2,
        id: ulid::new_id(u64::try_from(ts_ms).unwrap() + seq, [7; 10]),
        ts: format_ts(ts_ms.div_euclid(1000)),
        level: level.into(),
        topic: "update".into(),
        msg: format!("{}{msg}", legacy_prefix(&to)),
        ns: ns.into(),
        bus: b.layout.bus.clone(),
        to,
        owner: "o".into(),
        party: if ns == "internal" {
            String::new()
        } else {
            "acme".into()
        },
        session_id: session.into(),
        ..Event::default()
    };
    append_raw(&b.layout.real_file(ns).unwrap(), &[&ev.to_line()]);
}

pub fn append_raw(p: &Path, lines: &[&str]) {
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    let mut f = OpenOptions::new()
        .create(true)
        .append(true)
        .open(p)
        .unwrap();
    for l in lines {
        writeln!(f, "{l}").unwrap();
    }
}

pub fn count(s: &str, sub: &str) -> usize {
    s.matches(sub).count()
}
