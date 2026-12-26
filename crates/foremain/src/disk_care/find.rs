//! Where garbage is: programs' leftovers and old logs in the temp folders,
//! finished sessions' temp folders, cargo target folders, caches a package
//! manager fills again.

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Instant;

use foremain_core::scratch::SweepAction;

use super::{Config, Kind, lock};

/// How many threads read folders.
pub const THREADS: usize = 4;

const HOUR: i64 = 3600;
const DAY: i64 = 24 * HOUR;

/// A folder or file that may go, once it has passed every check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub kind: Kind,
    pub path: PathBuf,
    /// Seconds nothing in it may have changed.
    pub idle: i64,
}

/// Where to look.
#[derive(Debug, Clone)]
pub struct Places {
    pub home: PathBuf,
    /// Temp folders, links resolved.
    pub temp: Vec<PathBuf>,
}

impl Places {
    /// The home folder, and `disk.temp_dirs`, else `TMPDIR`, else `/tmp`.
    pub fn new(home: &Path, tmpdir: Option<&str>, c: &Config) -> Self {
        let named = if c.temp_dirs.is_empty() {
            vec![PathBuf::from(tmpdir.unwrap_or("/tmp"))]
        } else {
            c.temp_dirs.clone()
        };
        Self {
            home: fs::canonicalize(home).unwrap_or_else(|_| home.to_path_buf()),
            temp: named
                .iter()
                .filter_map(|p| fs::canonicalize(p).ok())
                .filter(|p| p.parent().is_some())
                .collect(),
        }
    }
}

/// Everything of the `wanted` kinds that may go, and top entries of the temp folders nothing
/// here recognises ([`Kind::Unknown`], never removed).
pub fn candidates(
    p: &Places,
    c: &Config,
    wanted: &dyn Fn(Kind) -> bool,
    until: Instant,
) -> Vec<Candidate> {
    let mut out = Vec::new();
    for t in &p.temp {
        temp_entries(t, c, &mut out);
    }
    if wanted(Kind::Session) {
        sessions(p, &mut out);
    }
    packages(&p.home, &mut out);
    let targets = Mutex::new(Vec::new());
    // This reads every folder of the home folder, which takes minutes.
    if wanted(Kind::Target) {
        for root in p.temp.iter().chain([&p.home]) {
            find_targets(root, until, &targets);
        }
    }
    let targets = std::mem::take(&mut *lock(&targets));
    out.extend(targets.into_iter().map(|path| Candidate {
        kind: Kind::Target,
        path,
        idle: 4 * DAY,
    }));
    out.retain(|c| wanted(c.kind));
    out.sort_by(|a, b| (a.kind, &a.path).cmp(&(b.kind, &b.path)));
    out.dedup_by(|a, b| a.path == b.path);
    out
}

/// Names browsers and build tools give their temp folders.
fn leftover(name: &str) -> bool {
    const STARTS: &[&str] = &[
        "playwright-artifacts-",
        "playwright_chromiumdev_profile-",
        "playwright_firefoxdev_profile-",
        "playwright_webkitdev_profile-",
        "puppeteer_dev_",
        ".org.chromium.Chromium.",
        "org.chromium.Chromium.",
        ".com.google.Chrome.",
        "com.google.Chrome.",
        "rust_mozprofile",
        "pip-unpack-",
        "pip-install-",
        "pip-build-env-",
        "pip-ephem-wheel-cache-",
        "pip-req-build-",
        "cargo-install",
    ];
    STARTS.iter().any(|s| name.starts_with(s))
        || name
            .strip_prefix("go-build")
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// `x.log`, `x.log.3`, `x.log.gz`, `x.log.2.gz`.
fn is_log(name: &str) -> bool {
    let n = name.strip_suffix(".gz").unwrap_or(name);
    let n = match n.rsplit_once('.') {
        Some((a, b)) if !b.is_empty() && b.bytes().all(|b| b.is_ascii_digit()) => a,
        _ => n,
    };
    n.strip_suffix(".log").is_some_and(|s| !s.is_empty())
}

/// `pattern` with `*` for any run of characters.
pub fn matches(pattern: &str, name: &str) -> bool {
    match pattern.split_once('*') {
        None => pattern == name,
        Some((head, rest)) => name.strip_prefix(head).is_some_and(|n| {
            (0..=n.len())
                .filter(|i| n.is_char_boundary(*i))
                .any(|i| matches(rest, &n[i..]))
        }),
    }
}

/// A browser's own profile folder, whatever it is called: it holds the
/// port file of a browser started for automation.
fn browser_profile(dir: &Path) -> bool {
    dir.join("DevToolsActivePort").is_file()
        && (dir.join("Default").is_dir() || dir.join("Local State").is_file())
}

fn temp_entries(temp: &Path, c: &Config, out: &mut Vec<Candidate>) {
    let uid = rustix::process::getuid().as_raw();
    let Ok(rd) = fs::read_dir(temp) else { return };
    for e in rd.flatten() {
        let Ok(m) = e.metadata() else { continue };
        if m.uid() != uid || !(m.is_dir() || m.is_file()) {
            continue;
        }
        let (path, name) = (e.path(), e.file_name());
        let name = name.to_string_lossy();
        // Sessions' temp folders are looked at one by one.
        if m.is_dir() && *name == *format!("claude-{uid}") {
            continue;
        }
        let (kind, idle) = if leftover(&name) || (m.is_dir() && browser_profile(&path)) {
            (Kind::Leftover, 6 * HOUR)
        } else if c.temp.iter().any(|p| matches(p, &name)) {
            (Kind::Named, DAY)
        } else if m.is_file() && is_log(&name) {
            (Kind::Log, 7 * DAY)
        } else if m.is_dir() && fs::read_dir(&path).is_ok_and(|mut d| d.next().is_none()) {
            (Kind::Leftover, 7 * DAY)
        } else if m.is_dir() && is_target(&path) {
            continue;
        } else {
            (Kind::Unknown, DAY)
        };
        out.push(Candidate { kind, path, idle });
    }
}

fn sessions(p: &Places, out: &mut Vec<Candidate>) {
    let root = crate::tools::scratch::default_root();
    if !p.temp.iter().any(|t| root.starts_with(t)) {
        return;
    }
    // Which sessions live is unknown without the process list: none go.
    let Ok(live) = crate::tools::scratch::live_sessions() else {
        return;
    };
    let hours = foremain_core::scratch::DEFAULT_STALE_HOURS;
    let dirs = crate::tools::scratch::sessions(&root);
    out.extend(
        foremain_core::scratch::decide_sweep(&dirs, &live, None, hours)
            .iter()
            .filter(|r| r.action == SweepAction::Remove)
            .map(|r| Candidate {
                kind: Kind::Session,
                path: PathBuf::from(&r.dir.path),
                idle: 3 * DAY,
            }),
    );
}

/// Caches their package manager fills again, each known by its contents.
fn packages(home: &Path, out: &mut Vec<Candidate>) {
    let mut add = |path: PathBuf, idle| {
        out.push(Candidate {
            kind: Kind::Package,
            path,
            idle,
        });
    };
    let npm = home.join(".npm/_cacache");
    if npm.join("content-v2").is_dir() && npm.join("index-v5").is_dir() {
        add(npm, 14 * DAY);
    }
    for base in [home.join(".cache"), home.join("Library/Caches")] {
        for d in ["pip/http", "pip/http-v2"] {
            if base.join(d).is_dir() {
                add(base.join(d), 14 * DAY);
            }
        }
        let go = base.join("go-build");
        if fs::read_to_string(go.join("README"))
            .is_ok_and(|t| t.contains("cached build artifacts from the Go build system"))
        {
            add(go, 4 * DAY);
        }
    }
}

/// cargo made this folder: its tag file says so, and rustc's version file
/// is there (cargo's registry carries the same tag without it).
pub fn is_target(dir: &Path) -> bool {
    dir.join(".rustc_info.json").is_file()
        && fs::read_to_string(dir.join("CACHEDIR.TAG"))
            .is_ok_and(|t| t.contains("created by cargo"))
}

/// Folders that hold no target folder and hold very many others.
const SKIP: &[&str] = &[
    ".git",
    "node_modules",
    "site-packages",
    "__pycache__",
    ".terraform",
    ".rustup",
    ".cargo",
    ".npm",
    ".Trash",
    "Library",
    "go-build",
];

/// Every target folder under `root` reached before `until`. A home folder
/// holds millions of folders, so several threads read it.
fn find_targets(root: &Path, until: Instant, out: &Mutex<Vec<PathBuf>>) {
    let Ok(top) = fs::symlink_metadata(root) else {
        return;
    };
    // Folders to read, and how many threads are reading one.
    let work = Mutex::new((vec![root.to_path_buf()], 0_usize));
    std::thread::scope(|s| {
        for _ in 0..THREADS {
            s.spawn(|| {
                while Instant::now() < until {
                    let next = {
                        let mut w = lock(&work);
                        let d = w.0.pop();
                        w.1 += usize::from(d.is_some());
                        if d.is_none() && w.1 == 0 {
                            break;
                        }
                        d
                    };
                    let Some(d) = next else {
                        std::thread::sleep(std::time::Duration::from_millis(1));
                        continue;
                    };
                    let mut inside = Vec::new();
                    if is_target(&d) {
                        lock(out).push(d);
                    } else {
                        folders_in(&d, MetadataExt::dev(&top), &mut inside);
                    }
                    let mut w = lock(&work);
                    w.0.append(&mut inside);
                    w.1 -= 1;
                }
            });
        }
    });
}

/// The folders in `d` worth reading; neither links nor other disks.
fn folders_in(d: &Path, dev: u64, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(d) else { return };
    for e in rd.flatten() {
        if e.file_type().is_ok_and(|t| t.is_dir())
            && !SKIP.iter().any(|s| *e.file_name() == **s)
            && e.metadata().is_ok_and(|m| MetadataExt::dev(&m) == dev)
        {
            out.push(e.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_told_apart() {
        for n in ["go-build123", "org.chromium.Chromium.aBc", "pip-install-x"] {
            assert!(leftover(n), "{n}");
        }
        for n in ["go-build", "go-builder", "chromium", "my-playwright"] {
            assert!(!leftover(n), "{n}");
        }
        for n in ["a.log", "a.log.1", "a.log.2.gz", "a.log.gz"] {
            assert!(is_log(n), "{n}");
        }
        for n in ["log", ".log", "a.logs", "a.1", "changelog", "a.log.md"] {
            assert!(!is_log(n), "{n}");
        }
        assert!(matches("one-*", "one-12") && matches("*x*", "axb"));
        assert!(!matches("one-*", "zone-1") && !matches("one", "one1"));
    }
}
