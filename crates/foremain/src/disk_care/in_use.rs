//! What running processes, containers, services and shells point at, so a
//! folder one of them uses is never removed.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use foremain_git::{Outcome, run};

/// A process list older than this is read again before a removal.
const FRESH: Duration = Duration::from_secs(5);

/// Paths in use, by whom.
#[derive(Debug)]
pub struct InUse {
    read: Instant,
    /// Open files, working folders, programs, mapped files and paths named
    /// on command lines.
    processes: BTreeSet<PathBuf>,
    /// Folders containers mount.
    containers: Vec<PathBuf>,
    /// Folders a running container can write anything under.
    writable: Vec<PathBuf>,
    /// Targets of links in the program folders.
    links: Vec<PathBuf>,
    /// Service files, shell start-up files and the crontab.
    texts: Vec<(String, String)>,
    home: PathBuf,
}

/// Anything in `set` that is `dir` or inside it.
fn inside<'a>(set: &'a BTreeSet<PathBuf>, dir: &Path) -> Option<&'a PathBuf> {
    // `Path` orders by component, so what is inside follows the folder.
    set.range(dir.to_path_buf()..)
        .next()
        .filter(|p| p.starts_with(dir))
}

impl InUse {
    /// Read everything. `Err` when the process list or the containers could
    /// not be read: nothing is removed then.
    pub fn read(home: &Path) -> Result<Self, String> {
        let (containers, writable) = container_mounts()?;
        Ok(Self {
            read: Instant::now(),
            processes: processes()?,
            containers,
            writable,
            links: program_links(home),
            texts: start_up_texts(home),
            home: home.to_path_buf(),
        })
    }

    /// Nothing in use, for a test.
    #[cfg(test)]
    pub fn none(home: &Path) -> Self {
        Self {
            read: Instant::now(),
            processes: BTreeSet::new(),
            containers: Vec::new(),
            writable: Vec::new(),
            links: Vec::new(),
            texts: Vec::new(),
            home: home.to_path_buf(),
        }
    }

    /// Read the processes and containers again when they are more than a few
    /// seconds old.
    pub fn refresh(&mut self) -> Result<(), String> {
        if self.read.elapsed() > FRESH {
            (self.containers, self.writable) = container_mounts()?;
            self.processes = processes()?;
            self.read = Instant::now();
        }
        Ok(())
    }

    /// Who uses `dir`, when anything does. `dir` is absolute, with no link
    /// in it.
    pub fn user_of(&self, dir: &Path) -> Option<String> {
        if let Some(p) = inside(&self.processes, dir) {
            return Some(format!("a running process uses {}", p.display()));
        }
        if let Some(p) = self.containers.iter().find(|p| p.starts_with(dir)) {
            return Some(format!("a container mounts {}", p.display()));
        }
        if let Some(p) = self.writable.iter().find(|p| dir.starts_with(p)) {
            return Some(format!("a running container mounts {}", p.display()));
        }
        if let Some(p) = self.links.iter().find(|p| p.starts_with(dir)) {
            return Some(format!("a command is linked to {}", p.display()));
        }
        let full = dir.display().to_string();
        let short = dir
            .strip_prefix(&self.home)
            .ok()
            .map(|p| format!("/{}", p.display()));
        self.texts
            .iter()
            .find(|(_, t)| names(t, &full) || short.as_deref().is_some_and(|s| names(t, s)))
            .map(|(f, _)| format!("{f} names it"))
    }
}

/// `text` holds `path` as a whole path or as the start of one.
fn names(text: &str, path: &str) -> bool {
    text.match_indices(path).any(|(i, _)| {
        text[i + path.len()..]
            .chars()
            .next()
            .is_none_or(|c| !(c.is_alphanumeric() || "-_.".contains(c)))
    })
}

/// Every absolute path on a command line, links resolved where it exists.
fn paths_in(word: &str, out: &mut BTreeSet<PathBuf>) {
    let cut = |c: char| c.is_whitespace() || "=:,;'\"`()<>|&".contains(c);
    for piece in word.split(cut) {
        let Some(p) = piece.find('/').map(|i| Path::new(&piece[i..])) else {
            continue;
        };
        if p.components().count() < 2 {
            continue;
        }
        if let Ok(c) = fs::canonicalize(p) {
            out.insert(c);
        }
        out.insert(p.to_path_buf());
    }
}

fn processes() -> Result<BTreeSet<PathBuf>, String> {
    let mut out = BTreeSet::new();
    let own = std::process::id().to_string();
    let Ok(rd) = fs::read_dir("/proc") else {
        return listed(&own);
    };
    let mut seen = 0;
    for e in rd.flatten() {
        let pid = e.file_name().to_string_lossy().into_owned();
        if pid == own || !pid.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let p = e.path();
        // Any user's command line is readable; the links are for our own.
        if let Ok(b) = fs::read(p.join("cmdline")) {
            seen += 1;
            for w in b.split(|b| *b == 0) {
                paths_in(&String::from_utf8_lossy(w), &mut out);
            }
        }
        for l in ["cwd", "exe", "root"] {
            out.extend(fs::read_link(p.join(l)).ok());
        }
        if let Ok(fds) = fs::read_dir(p.join("fd")) {
            out.extend(fds.flatten().filter_map(|f| fs::read_link(f.path()).ok()));
        }
        if let Ok(maps) = fs::read_to_string(p.join("maps")) {
            out.extend(
                maps.lines()
                    .filter_map(|l| l.find('/').map(|i| PathBuf::from(&l[i..]))),
            );
        }
    }
    if seen == 0 {
        return Err("no process in /proc could be read".into());
    }
    out.retain(|p| p.is_absolute() && p.parent().is_some());
    Ok(out)
}

/// The same from `lsof` and `ps`, where there is no `/proc`.
fn listed(own: &str) -> Result<BTreeSet<PathBuf>, String> {
    let mut out = BTreeSet::new();
    let t = Duration::from_secs(60);
    let open = match run("lsof", ["-nP", "-w", "-Fpn"], None, t) {
        Outcome::Success(o) => o.stdout,
        // It exits 1 when it could not read some processes.
        Outcome::Failed(o) if !o.stdout.is_empty() => o.stdout,
        o => return Err(crate::tools::common::describe("lsof", &o)),
    };
    let mut mine = false;
    for l in open.lines() {
        if let Some(pid) = l.strip_prefix('p') {
            mine = pid == own;
        } else if let Some(n) = l.strip_prefix('n')
            && !mine
            && n.starts_with('/')
            && n.len() > 1
        {
            out.insert(PathBuf::from(n));
        }
    }
    match run("ps", ["axww", "-o", "pid=,command="], None, t) {
        Outcome::Success(o) => {
            for l in o.stdout.lines() {
                let l = l.trim_start();
                if l.split_whitespace().next() != Some(own) {
                    paths_in(l, &mut out);
                }
            }
        }
        o => return Err(crate::tools::common::describe("ps", &o)),
    }
    Ok(out)
}

/// The host folders containers mount: all of them, and those a running one
/// can write to. No docker, or a docker that is not running, mounts nothing.
#[allow(clippy::type_complexity)]
fn container_mounts() -> Result<(Vec<PathBuf>, Vec<PathBuf>), String> {
    let t = Duration::from_secs(30);
    let ids = match run("docker", ["ps", "-aq", "--no-trunc"], None, t) {
        Outcome::Success(o) => o.stdout,
        Outcome::NotFound => return Ok((Vec::new(), Vec::new())),
        Outcome::Failed(o) if super::docker::not_running(&o.stderr) => {
            return Ok((Vec::new(), Vec::new()));
        }
        o => return Err(crate::tools::common::describe("docker ps", &o)),
    };
    let ids: Vec<&str> = ids.split_whitespace().collect();
    if ids.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let format = "{{$r := .State.Running}}{{range .Mounts}}{{if eq .Type \"bind\"}}{{$r}} {{.RW}} {{.Source}}{{\"\\n\"}}{{end}}{{end}}";
    let args = ["inspect", "--type", "container", "-f", format];
    let text = match run("docker", args.into_iter().chain(ids), None, t) {
        Outcome::Success(o) => o.stdout,
        // A container that ended since the list was made.
        Outcome::Failed(o) if o.stderr.contains("No such container") => o.stdout,
        o => return Err(crate::tools::common::describe("docker inspect", &o)),
    };
    Ok(parse_mounts(&text))
}

fn parse_mounts(text: &str) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let (mut all, mut writable) = (Vec::new(), Vec::new());
    for l in text.lines() {
        let mut w = l.splitn(3, ' ');
        let (Some(running), Some(rw), Some(p)) = (w.next(), w.next(), w.next()) else {
            continue;
        };
        let p = fs::canonicalize(p).unwrap_or_else(|_| PathBuf::from(p));
        if running == "true" && rw == "true" {
            writable.push(p.clone());
        }
        all.push(p);
    }
    (all, writable)
}

fn program_links(home: &Path) -> Vec<PathBuf> {
    [
        home.join("bin"),
        home.join(".local/bin"),
        home.join(".cargo/bin"),
        PathBuf::from("/usr/local/bin"),
        PathBuf::from("/opt/homebrew/bin"),
    ]
    .iter()
    .filter_map(|d| fs::read_dir(d).ok())
    .flatten()
    .flatten()
    .filter(|e| e.file_type().is_ok_and(|t| t.is_symlink()))
    .filter_map(|e| fs::canonicalize(e.path()).ok())
    .collect()
}

fn start_up_texts(home: &Path) -> Vec<(String, String)> {
    let mut files: Vec<PathBuf> = [
        ".bashrc",
        ".bash_profile",
        ".profile",
        ".zshrc",
        ".zprofile",
        ".zshenv",
        ".gitconfig",
        ".cargo/config.toml",
        ".claude/settings.json",
        ".codex/config.toml",
    ]
    .iter()
    .map(|f| home.join(f))
    .collect();
    for d in [
        home.join(".config/systemd/user"),
        home.join(".config/autostart"),
        home.join("Library/LaunchAgents"),
        PathBuf::from("/etc/systemd/system"),
        PathBuf::from("/Library/LaunchDaemons"),
        PathBuf::from("/etc/cron.d"),
    ] {
        files.extend(
            fs::read_dir(d)
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_file()),
        );
    }
    let mut out: Vec<(String, String)> = files
        .iter()
        .filter_map(|f| Some((f.display().to_string(), fs::read_to_string(f).ok()?)))
        .collect();
    if let Outcome::Success(o) = run("crontab", ["-l"], None, Duration::from_secs(10)) {
        out.push(("the crontab".into(), o.stdout));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_a_process_works_in_or_names_is_in_use() {
        let tmp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(tmp.path()).unwrap();
        for d in ["busy/in", "named", "named-not", "idle"] {
            fs::create_dir_all(root.join(d)).unwrap();
        }
        let mut a = std::process::Command::new("sleep")
            .arg("30")
            .current_dir(root.join("busy/in"))
            .spawn()
            .unwrap();
        let mut b = std::process::Command::new("sh")
            .args(["-c", "sleep 30; :"])
            .arg(format!("--dir={}/named/x", root.display()))
            .spawn()
            .unwrap();
        std::thread::sleep(Duration::from_millis(300));
        let mut u = InUse::none(&root);
        u.processes = processes().unwrap();
        let used = |d: &str| u.user_of(&root.join(d)).is_some();
        let got = [used("busy"), used("named"), used("named-not"), used("idle")];
        for c in [&mut a, &mut b] {
            c.kill().unwrap();
            c.wait().unwrap();
        }
        assert_eq!(got, [true, true, false, false]);
    }

    #[test]
    fn a_folder_a_container_mounts_or_can_write_under_is_in_use() {
        let mut u = InUse::none(Path::new("/h"));
        (u.containers, u.writable) =
            parse_mounts("true true /h/run/data\nfalse true /h/stopped/data\ntrue false /\n");
        for (d, used) in [
            ("/h/run", true),
            ("/h/run/data/sub", true),
            ("/h/stopped", true),
            ("/h/stopped/data/sub", false),
            ("/h/other", false),
        ] {
            assert_eq!(u.user_of(Path::new(d)).is_some(), used, "{d}");
        }
    }

    #[test]
    fn a_folder_a_link_or_a_start_up_file_points_into_is_in_use() {
        let tmp = tempfile::tempdir().unwrap();
        let home = fs::canonicalize(tmp.path()).unwrap();
        for d in ["bin", "a/target", "b/target", "c/target"] {
            fs::create_dir_all(home.join(d)).unwrap();
        }
        fs::write(home.join("a/target/tool"), "").unwrap();
        std::os::unix::fs::symlink(home.join("a/target/tool"), home.join("bin/tool")).unwrap();
        fs::write(home.join(".bashrc"), "PATH=$HOME/b/target/debug:$PATH\n").unwrap();
        let mut u = InUse::none(&home);
        (u.links, u.texts) = (program_links(&home), start_up_texts(&home));
        let used = |d: &str| u.user_of(&home.join(d)).is_some();
        assert_eq!(
            [used("a/target"), used("b/target"), used("c/target")],
            [true, true, false]
        );
    }
}
