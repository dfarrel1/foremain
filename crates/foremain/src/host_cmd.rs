//! `foremain host check` (design 47.6): this machine against what the
//! `work_host` role declared for it. It prints three lists: declared and
//! present, declared and missing, present and not declared; the third is the
//! inventory of hand-built pieces. It changes nothing.
//!
//! It reads names, unit files, timer schedules, cron lines and the first
//! comment line of each script, and follows every `ExecStart` and cron line
//! to the script it runs. It prints the path of that script and never the
//! rest of the line, which may carry a secret, and it opens no file under a
//! credential path.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fs;
use std::io::Read as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Component, Path, PathBuf};
use std::process::Command as Proc;

use clap::{Arg, ArgAction, ArgMatches, Command};
use md5::{Digest as _, Md5};
use serde::{Deserialize, Serialize};

use crate::repo::{Ctx, Io};
use crate::say;

/// Where the role writes what it declared.
const DECLARED: &str = "/etc/foremain/work-host.json";
/// The version of that file this release reads.
const DECLARED_VERSION: u32 = 1;
/// How much of a script is read to find its first comment line.
const HEAD_BYTES: u64 = 4096;
/// How long a printed purpose may be, in characters.
const PURPOSE_CHARS: usize = 120;
/// Unit files a person writes; other suffixes are systemd's own links.
const UNIT_SUFFIXES: [&str; 5] = [".service", ".timer", ".path", ".socket", ".mount"];
/// Where packages and systemd itself keep unit files. A link that leads there
/// enables or renames such a unit.
const STOCK_UNIT_DIRS: [&str; 3] = ["/usr/lib/systemd", "/lib/systemd", "/run/systemd"];
/// The unit settings that run a command.
const EXEC_KEYS: [&str; 7] = [
    "ExecCondition",
    "ExecStartPre",
    "ExecStart",
    "ExecStartPost",
    "ExecReload",
    "ExecStop",
    "ExecStopPost",
];
/// The directories whose scripts cron runs, by how often.
const CRON_DIRS: [&str; 5] = ["hourly", "daily", "weekly", "monthly", "yearly"];
/// How many links are followed before a path counts as leading nowhere.
const LINK_HOPS: usize = 40;
/// Programs whose next argument is the script they run.
const INTERPRETERS: [&str; 8] = [
    "sh", "bash", "dash", "zsh", "python", "python3", "perl", "node",
];
/// Directories that hold sign-ins and keys, by name, at any depth.
const CREDENTIAL_DIRS: [&str; 10] = [
    ".ssh",
    ".gnupg",
    ".aws",
    ".azure",
    ".kube",
    ".docker",
    ".codex",
    ".gemini",
    ".password-store",
    ".config/gh",
];

/// The `host` command tree.
pub fn command() -> Command {
    Command::new("host")
        .about("A work host against what its role declares (design 47)")
        .subcommand_required(true)
        .subcommand(
            Command::new("check")
                .about("List what is declared and present, declared and missing, and present but not declared; read only")
                .arg(crate::output::json_flag())
                .arg(
                    Arg::new("declared")
                        .long("declared")
                        .value_name("FILE")
                        .help("What the role declared [default: /etc/foremain/work-host.json; when absent, everything found is not declared]"),
                )
                .arg(
                    Arg::new("root")
                        .long("root")
                        .value_name("DIR")
                        .default_value("/")
                        .help("Check the machine whose file system is under this directory"),
                )
                .arg(
                    Arg::new("strict")
                        .long("strict")
                        .action(ArgAction::SetTrue)
                        .help("Exit 1 when anything is missing, not declared or not read"),
                ),
        )
}

/// Run `foremain host <verb>`.
pub fn run(m: &ArgMatches, ctx: &Ctx, io: &mut Io<'_>) -> u8 {
    let Some(("check", cm)) = m.subcommand() else {
        return 2;
    };
    match check(cm, ctx) {
        Ok(report) => {
            if cm.get_flag("json") {
                crate::output::write_json(
                    io.out,
                    &crate::output::stamped(foremain_core::schema::Output::HostCheck, &report),
                );
            } else {
                for l in lines(&report) {
                    say!(io.out, "{l}");
                }
            }
            u8::from(cm.get_flag("strict") && !report.clean())
        }
        Err(e) => {
            say!(io.err, "foremain host check: {e}");
            2
        }
    }
}

/// What the role declared: `work-host.json`, written by the role.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Declared {
    schema_version: u32,
    /// The session user's name.
    user: String,
    /// The session user's home directory.
    home: PathBuf,
    /// Unit files in the user's `~/.config/systemd/user`.
    user_units: BTreeSet<String>,
    /// Unit files in `/etc/systemd/system`.
    system_units: BTreeSet<String>,
    /// Programs in the user's `~/.local/bin`.
    tools: BTreeSet<String>,
    /// Absolute paths of managed files.
    files: BTreeSet<PathBuf>,
}

/// The kind of a piece.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Kind {
    UserUnit,
    SystemUnit,
    Program,
    Script,
    Cron,
    File,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Self::UserUnit => "user unit",
            Self::SystemUnit => "system unit",
            Self::Program => "program",
            Self::Script => "script",
            Self::Cron => "cron line",
            Self::File => "file",
        }
    }
}

/// One piece of the machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct Piece {
    kind: Kind,
    /// Its path; for a cron line, the table it is in.
    path: String,
    /// A unit's description or a script's first comment line.
    #[serde(skip_serializing_if = "Option::is_none")]
    purpose: Option<String>,
    /// A timer's or a cron line's schedule.
    #[serde(skip_serializing_if = "Option::is_none")]
    schedule: Option<String>,
    /// The scripts a unit or a cron line runs.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    runs: Vec<String>,
}

#[derive(Debug, Default, Serialize)]
struct Report {
    /// The declaration read; `None` when the machine has none.
    declared: Option<String>,
    present: Vec<Piece>,
    missing: Vec<Piece>,
    undeclared: Vec<Piece>,
    not_read: Vec<String>,
}

impl Report {
    fn clean(&self) -> bool {
        self.missing.is_empty() && self.undeclared.is_empty() && self.not_read.is_empty()
    }
}

/// The machine's file system: `/`, or a directory standing in for it. Paths
/// in a [`Report`] are the machine's own.
struct Machine {
    root: PathBuf,
    home: PathBuf,
}

impl Machine {
    /// Where the machine's `path` is on this file system.
    fn real(&self, path: &Path) -> PathBuf {
        self.root.join(path.strip_prefix("/").unwrap_or(path))
    }

    /// The names in a directory, sorted; an absent directory has none.
    fn names(&self, dir: &Path, not_read: &mut Vec<String>) -> Vec<String> {
        let entries = match fs::read_dir(self.real(dir)) {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
            Err(e) => {
                not_read.push(format!("{}: {e}", dir.display()));
                return Vec::new();
            }
        };
        let mut names: Vec<String> = entries
            .filter_map(|e| Some(e.ok()?.file_name().to_string_lossy().into_owned()))
            .collect();
        names.sort();
        names
    }

    /// Where a path leads once every link in it is followed, the way the
    /// machine itself would: an absolute link starts again at its root.
    /// `None` when it leads to nothing.
    fn follow(&self, path: &Path) -> Option<PathBuf> {
        let mut todo = steps(path);
        let mut at = PathBuf::from("/");
        let mut hops = 0;
        while let Some(step) = todo.pop() {
            if step == ".." {
                at.pop();
                continue;
            }
            let next = at.join(&step);
            if fs::symlink_metadata(self.real(&next)).ok()?.is_symlink() {
                hops += 1;
                if hops > LINK_HOPS {
                    return None;
                }
                let target = fs::read_link(self.real(&next)).ok()?;
                if target.is_absolute() {
                    at = PathBuf::from("/");
                }
                todo.extend(steps(&target));
            } else {
                at = next;
            }
        }
        Some(at)
    }

    /// The file a path leads to; `None` for a directory or a broken link.
    fn file(&self, path: &Path) -> Option<PathBuf> {
        let target = self.follow(path)?;
        fs::metadata(self.real(&target))
            .is_ok_and(|x| x.is_file())
            .then_some(target)
    }

    fn is_dir(&self, path: &Path) -> bool {
        self.follow(path)
            .is_some_and(|t| fs::metadata(self.real(&t)).is_ok_and(|x| x.is_dir()))
    }

    /// Whether an entry of a unit folder is a link that only enables, renames
    /// or masks a unit: to `/dev/null`, to a unit a package or systemd made,
    /// or to a neighbour, which is listed itself. Any other link is how
    /// `systemctl link` adds a unit kept elsewhere.
    fn is_stock_link(&self, path: &Path) -> bool {
        let Ok(target) = fs::read_link(self.real(path)) else {
            return false;
        };
        let dir = path.parent().unwrap_or(Path::new("/"));
        let mut at = PathBuf::from("/");
        for step in steps(&dir.join(target)).into_iter().rev() {
            if step == ".." {
                at.pop();
            } else {
                at.push(step);
            }
        }
        at == Path::new("/dev/null")
            || at.parent() == Some(dir)
            || STOCK_UNIT_DIRS.iter().any(|d| at.starts_with(d))
    }

    /// A script's first comment line after `#!`. A file that is no script
    /// has none, and one under a credential path is not opened.
    fn purpose(&self, path: &Path) -> Option<String> {
        // A link is judged by where it leads as well as by its own name.
        let target = self.file(path)?;
        if is_credential(path) || is_credential(&target) {
            return None;
        }
        let mut head = Vec::new();
        fs::File::open(self.real(&target))
            .ok()?
            .take(HEAD_BYTES)
            .read_to_end(&mut head)
            .ok()?;
        first_comment(&String::from_utf8_lossy(&head))
    }

    /// The text of a unit file or cron table. `None`, with a line in
    /// `not_read` unless nothing is there to read, when it was not read.
    fn text(&self, path: &Path, not_read: &mut Vec<String>) -> Option<String> {
        let target = self.file(path)?;
        if is_credential(path) || is_credential(&target) {
            not_read.push(format!("{}: under a credential path", path.display()));
            return None;
        }
        fs::read_to_string(self.real(&target))
            .map_err(|e| not_read.push(format!("{}: {e}", path.display())))
            .ok()
    }

    /// The scripts a command line runs: files a person put on the machine
    /// that are executable or follow an interpreter.
    fn scripts(&self, line: &str) -> Vec<String> {
        let mut found = Vec::new();
        let mut after_interpreter = false;
        for word in line.split(|c: char| c.is_whitespace() || "'\";&|()`".contains(c)) {
            let word = word.trim_start_matches(['-', '@', ':', '+', '!']);
            if word.is_empty() {
                continue;
            }
            let path = self.expand(word);
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let interpreter = INTERPRETERS.contains(&name.as_ref());
            if by_hand(&path, &self.home)
                && let Some(target) = self.file(&path)
                && let Ok(meta) = fs::metadata(self.real(&target))
                && (after_interpreter || meta.permissions().mode() & 0o111 != 0)
            {
                let p = path.display().to_string();
                if !found.contains(&p) {
                    found.push(p);
                }
            }
            after_interpreter = interpreter;
        }
        found
    }

    /// A word with the home directory written out.
    fn expand(&self, word: &str) -> PathBuf {
        for prefix in ["%h/", "~/", "$HOME/", "${HOME}/"] {
            if let Some(rest) = word.strip_prefix(prefix) {
                return self.home.join(rest);
            }
        }
        PathBuf::from(word)
    }
}

/// The names in a path, last one first; `..` is kept.
fn steps(path: &Path) -> Vec<OsString> {
    let mut steps: Vec<OsString> = path
        .components()
        .filter_map(|c| match c {
            Component::Normal(n) => Some(n.to_owned()),
            Component::ParentDir => Some("..".into()),
            _ => None,
        })
        .collect();
    steps.reverse();
    steps
}

/// Whether a path is where a person, not a package, puts files.
fn by_hand(path: &Path, home: &Path) -> bool {
    path.starts_with(home)
        || ["/usr/local", "/opt", "/srv", "/root"]
            .iter()
            .any(|d| path.starts_with(d))
}

/// Whether a path may hold a sign-in or a key.
fn is_credential(path: &Path) -> bool {
    let text = path.to_string_lossy();
    let in_dir = CREDENTIAL_DIRS
        .iter()
        .any(|d| text.contains(&format!("/{d}/")));
    let account_dir = path.components().any(|c| match c {
        Component::Normal(n) => n.to_string_lossy().starts_with(".claude"),
        _ => false,
    });
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase();
    in_dir
        || account_dir
        || name.starts_with("id_")
        || [".pem", ".key", ".env"].iter().any(|s| name.ends_with(s))
        || ["credential", "secret", "token", "password"]
            .iter()
            .any(|w| name.contains(w))
}

fn first_comment(head: &str) -> Option<String> {
    let mut lines = head.lines();
    if !lines.next()?.starts_with("#!") {
        return None;
    }
    lines
        .map(str::trim)
        .take_while(|l| l.is_empty() || l.starts_with('#'))
        .map(|l| l.trim_start_matches('#').trim())
        .find(|l| !l.is_empty() && !l.starts_with("-*-"))
        .map(|l| l.chars().take(PURPOSE_CHARS).collect())
}

/// The values of `key=` in a unit file, with continued lines joined.
fn unit_values<'a>(text: &'a str, key: &'a str) -> impl Iterator<Item = &'a str> {
    text.lines().filter_map(move |l| {
        let (k, v) = l.split_once('=')?;
        (k.trim() == key).then(|| v.trim())
    })
}

/// A cron line's schedule and command; `None` for a comment, a blank line or
/// a variable. `/etc/crontab` and a table in `/etc/cron.d` name a user before the command.
fn cron_line(line: &str, names_user: bool) -> Option<(String, String)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let words: Vec<&str> = line.split_whitespace().collect();
    let fields = if line.starts_with('@') { 1 } else { 5 };
    if fields == 5 && !words[0].starts_with(|c: char| c.is_ascii_digit() || c == '*') {
        return None;
    }
    let command = words.get(fields + usize::from(names_user)..)?;
    (!command.is_empty()).then(|| (words[..fields].join(" "), command.join(" ")))
}

/// The configuration files packages own, from dpkg's status file, each with
/// the MD5 sum of what the package shipped.
struct Packaged(BTreeMap<PathBuf, String>);

impl Packaged {
    fn read(m: &Machine) -> Self {
        let status = fs::read_to_string(m.real(Path::new("/var/lib/dpkg/status")));
        Self(
            status
                .unwrap_or_default()
                .lines()
                .filter_map(|l| {
                    let mut words = l.strip_prefix(" /")?.split_whitespace();
                    let path = Path::new("/").join(words.next()?);
                    Some((path, words.next()?.to_owned()))
                })
                .collect(),
        )
    }

    /// Whether a file is as its package shipped it. One that was edited since
    /// is hand-built.
    fn holds(&self, m: &Machine, path: &Path) -> bool {
        self.0.get(path).is_some_and(|sum| {
            fs::read(m.real(path)).is_ok_and(|bytes| hex::encode(Md5::digest(bytes)) == *sum)
        })
    }
}

fn read_declared(m: &ArgMatches, root: &Path) -> Result<Option<(String, Declared)>, String> {
    let given = m.get_one::<String>("declared");
    let (shown, path) = match given {
        Some(p) => (p.clone(), PathBuf::from(p)),
        None => (DECLARED.to_owned(), root.join(&DECLARED[1..])),
    };
    let text = match fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if given.is_none() && e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{shown}: {e}")),
    };
    let d: Declared = serde_json::from_str(&text).map_err(|e| format!("{shown}: {e}"))?;
    if d.schema_version != DECLARED_VERSION {
        return Err(format!(
            "{shown}: schema_version {}, this foremain reads {DECLARED_VERSION}",
            d.schema_version
        ));
    }
    Ok(Some((shown, d)))
}

fn check(args: &ArgMatches, ctx: &Ctx) -> Result<Report, String> {
    let root = PathBuf::from(args.get_one::<String>("root").map_or("/", String::as_str));
    if !root.is_dir() {
        return Err(format!("--root {}: not a directory", root.display()));
    }
    let live = root == Path::new("/");
    let declared = read_declared(args, &root)?;
    let mut report = Report {
        declared: declared.as_ref().map(|(p, _)| p.clone()),
        ..Report::default()
    };
    let d = match declared {
        Some((_, d)) => d,
        None if live => Declared {
            home: ctx
                .vars
                .get("HOME")
                .map(PathBuf::from)
                .ok_or("HOME is not set")?,
            user: ctx.vars.get("USER").unwrap_or_default().to_owned(),
            ..Declared::default()
        },
        None => {
            return Err(format!(
                "--root {} holds no {DECLARED}; name one with --declared",
                root.display()
            ));
        }
    };
    let m = Machine {
        root,
        home: d.home.clone(),
    };

    let unit_dirs = unit_dirs(&m);
    let (mut pieces, cron) = found(&m, &d.user, live, &mut report.not_read);

    let mut wanted: BTreeSet<(Kind, PathBuf)> = BTreeSet::new();
    for ((kind, dir), names) in unit_dirs.iter().zip([&d.user_units, &d.system_units]) {
        wanted.extend(names.iter().map(|n| (*kind, dir.join(n))));
    }
    let bin = m.home.join(".local/bin");
    wanted.extend(d.tools.iter().map(|t| (Kind::Program, bin.join(t))));
    for f in &d.files {
        if m.file(f).is_some() {
            pieces.insert((Kind::File, f.clone()), named(Kind::File, f));
        }
        wanted.insert((Kind::File, f.clone()));
    }
    for key in &wanted {
        match pieces.remove(key) {
            // A link that leads nowhere is not the piece.
            Some(p) if m.file(&key.1).is_some() => report.present.push(p),
            _ => report.missing.push(named(key.0, &key.1)),
        }
    }
    report.undeclared = pieces.into_values().chain(cron).collect();
    Ok(report)
}

/// Where each kind of unit file lives: the two folders the role writes, then
/// the others a person can put one in.
fn unit_dirs(m: &Machine) -> [(Kind, PathBuf); 6] {
    [
        (Kind::UserUnit, m.home.join(".config/systemd/user")),
        (Kind::SystemUnit, PathBuf::from("/etc/systemd/system")),
        (Kind::UserUnit, m.home.join(".local/share/systemd/user")),
        (Kind::UserUnit, PathBuf::from("/etc/systemd/user")),
        (Kind::UserUnit, PathBuf::from("/usr/local/lib/systemd/user")),
        (
            Kind::SystemUnit,
            PathBuf::from("/usr/local/lib/systemd/system"),
        ),
    ]
}

type Pieces = BTreeMap<(Kind, PathBuf), Piece>;

/// Every unit, program and script found on the machine, by kind and path,
/// and every cron line.
fn found(m: &Machine, user: &str, live: bool, not_read: &mut Vec<String>) -> (Pieces, Vec<Piece>) {
    let packaged = Packaged::read(m);
    let mut pieces = Pieces::new();
    for (kind, dir) in &unit_dirs(m) {
        let mut paths = Vec::new();
        for name in m.names(dir, not_read) {
            let path = dir.join(&name);
            if path.extension().is_some_and(|x| x == "d") && m.is_dir(&path) {
                // Drop-ins: each changes the unit the folder is named for.
                let confs = m.names(&path, not_read);
                paths.extend(
                    confs
                        .iter()
                        .filter(|n| Path::new(n).extension().is_some_and(|x| x == "conf"))
                        .map(|n| path.join(n)),
                );
            } else if UNIT_SUFFIXES.iter().any(|s| name.ends_with(s)) {
                paths.push(path);
            }
        }
        for path in paths {
            if m.is_stock_link(&path) || packaged.holds(m, &path) {
                continue;
            }
            let text = m.text(&path, not_read).unwrap_or_default();
            if !is_snapd_unit(&path, &text) {
                pieces.insert((*kind, path.clone()), unit_piece(m, *kind, &path, &text));
            }
        }
    }
    for dir in [
        m.home.join("bin"),
        m.home.join(".local/bin"),
        PathBuf::from("/usr/local/bin"),
        PathBuf::from("/usr/local/sbin"),
    ] {
        for name in m.names(&dir, not_read) {
            let path = dir.join(name);
            if m.is_dir(&path) {
                continue;
            }
            let piece = plain(m, Kind::Program, &path);
            pieces.insert((Kind::Program, path), piece);
        }
    }
    for often in CRON_DIRS {
        let dir = PathBuf::from(format!("/etc/cron.{often}"));
        for name in m.names(&dir, not_read) {
            let path = dir.join(&name);
            if name.starts_with('.') || packaged.holds(m, &path) {
                continue;
            }
            let piece = Piece {
                schedule: Some(often.to_owned()),
                ..plain(m, Kind::Script, &path)
            };
            pieces.insert((Kind::Script, path), piece);
        }
    }
    let mut cron = crontabs(m, user, live, not_read);
    let tables = m.names(Path::new("/etc/cron.d"), not_read);
    let tables = tables
        .iter()
        .filter(|n| !n.starts_with('.'))
        .map(|n| Path::new("/etc/cron.d").join(n));
    for path in std::iter::once(PathBuf::from("/etc/crontab")).chain(tables) {
        if !packaged.holds(m, &path)
            && let Some(t) = m.text(&path, not_read)
        {
            cron.extend(cron_pieces(m, &path.display().to_string(), &t, true));
        }
    }
    // The scripts units and cron lines run, wherever they live.
    let ran: BTreeSet<PathBuf> = pieces
        .values()
        .chain(&cron)
        .flat_map(|p| p.runs.iter().map(PathBuf::from))
        .collect();
    for path in ran {
        if !pieces.contains_key(&(Kind::Program, path.clone())) {
            let piece = plain(m, Kind::Script, &path);
            pieces.entry((Kind::Script, path)).or_insert(piece);
        }
    }
    (pieces, cron)
}

/// A piece known only by its path.
fn named(kind: Kind, path: &Path) -> Piece {
    Piece {
        kind,
        path: path.display().to_string(),
        purpose: None,
        schedule: None,
        runs: Vec::new(),
    }
}

/// A program or script with its first comment line.
fn plain(m: &Machine, kind: Kind, path: &Path) -> Piece {
    Piece {
        purpose: m.purpose(path),
        ..named(kind, path)
    }
}

/// Whether snapd wrote a unit: it marks its services and mounts every snap
/// under a `snap` directory. The name alone proves nothing.
fn is_snapd_unit(path: &Path, text: &str) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    (name.starts_with("snap-") || name.starts_with("snap."))
        && (unit_values(text, "X-Snappy").any(|v| v == "yes")
            || unit_values(text, "Where").any(|w| w.contains("/snap/")))
}

fn unit_piece(m: &Machine, kind: Kind, path: &Path, text: &str) -> Piece {
    let text = text.replace("\\\n", " ");
    let mut runs = Vec::new();
    for key in EXEC_KEYS {
        for line in unit_values(&text, key) {
            runs.extend(m.scripts(line));
        }
    }
    runs.dedup();
    let schedule: Vec<String> = ["OnCalendar", "OnUnitActiveSec", "OnUnitInactiveSec"]
        .iter()
        .flat_map(|k| unit_values(&text, k).map(move |v| format!("{k}={v}")))
        .collect();
    Piece {
        purpose: unit_values(&text, "Description")
            .next()
            .map(|d| d.chars().take(PURPOSE_CHARS).collect()),
        schedule: (!schedule.is_empty()).then(|| schedule.join(" ")),
        runs,
        ..named(kind, path)
    }
}

fn cron_pieces(m: &Machine, table: &str, text: &str, names_user: bool) -> Vec<Piece> {
    text.lines()
        .filter_map(|l| cron_line(l, names_user))
        .map(|(schedule, command)| Piece {
            schedule: Some(schedule),
            runs: m.scripts(&command),
            ..named(Kind::Cron, Path::new(table))
        })
        .collect()
}

/// The cron tables of the session user and of root. Only their owner and root
/// may read one, so on the live machine `crontab` is asked, and a table this
/// user may not see is said to be not read.
fn crontabs(m: &Machine, user: &str, live: bool, not_read: &mut Vec<String>) -> Vec<Piece> {
    let me = if live { running_as() } else { None };
    let mut found = Vec::new();
    for owner in BTreeSet::from([user, "root"]) {
        let table = format!("crontab of {owner}");
        let text = if live {
            live_crontab(owner, me.as_deref())
        } else {
            spooled_crontab(m, owner)
        };
        match text {
            Ok(t) => found.extend(cron_pieces(m, &table, &t, false)),
            Err(e) => not_read.push(format!("{table}: {e}")),
        }
    }
    found
}

/// The name of the user this process acts as.
fn running_as() -> Option<String> {
    let o = Proc::new("id").arg("-un").output().ok()?;
    let name = String::from_utf8_lossy(&o.stdout).trim().to_owned();
    (o.status.success() && !name.is_empty()).then_some(name)
}

/// The `crontab` arguments that print `owner`'s table for the user `me`.
/// A bare `crontab -l` is the caller's own table, whoever was asked about.
fn crontab_args<'a>(owner: &'a str, me: Option<&str>) -> Result<Vec<&'a str>, String> {
    match me {
        Some("root") => Ok(vec!["-u", owner, "-l"]),
        Some(me) if me == owner => Ok(vec!["-l"]),
        _ if owner == "root" => Err("only root can read it".to_owned()),
        _ => Err(format!("only {owner} or root can read it")),
    }
}

/// A user's table on the live machine; empty when there is none.
fn live_crontab(owner: &str, me: Option<&str>) -> Result<String, String> {
    // No cron on the machine means no cron lines.
    let absent = |e: &std::io::Error| e.kind() == std::io::ErrorKind::NotFound;
    if Proc::new("crontab")
        .arg("-V")
        .output()
        .is_err_and(|e| absent(&e))
    {
        return Ok(String::new());
    }
    let o = Proc::new("crontab")
        .args(crontab_args(owner, me)?)
        .env("LC_ALL", "C")
        .output()
        .map_err(|e| e.to_string())?;
    if o.status.success() {
        return Ok(String::from_utf8_lossy(&o.stdout).into_owned());
    }
    let err = String::from_utf8_lossy(&o.stderr);
    if err.contains("no crontab for") {
        Ok(String::new())
    } else {
        Err(err.trim().to_owned())
    }
}

/// A user's table on a machine whose file system is under `--root`.
fn spooled_crontab(m: &Machine, owner: &str) -> Result<String, String> {
    match fs::read_to_string(m.real(Path::new("/var/spool/cron/crontabs")).join(owner)) {
        Ok(t) => Ok(t),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(e.to_string()),
    }
}

fn lines(r: &Report) -> Vec<String> {
    let mut out = vec![match &r.declared {
        Some(p) => format!("declared in {p}"),
        None => format!("no {DECLARED}: everything found is listed as not declared"),
    }];
    for (title, list) in [
        ("declared and present", &r.present),
        ("declared and missing", &r.missing),
        ("present and not declared", &r.undeclared),
    ] {
        out.push(String::new());
        out.push(format!("{title}: {}", list.len()));
        for p in list {
            let mut l = format!("  {:<11}  {}", p.kind.name(), p.path);
            if let Some(s) = &p.schedule {
                l.push_str(&format!("  [{s}]"));
            }
            if !p.runs.is_empty() {
                l.push_str(&format!("  runs {}", p.runs.join(", ")));
            }
            if let Some(w) = &p.purpose {
                l.push_str(&format!("  - {w}"));
            }
            out.push(l);
        }
    }
    if !r.not_read.is_empty() {
        out.push(String::new());
        out.push(format!("not read: {}", r.not_read.len()));
        out.extend(r.not_read.iter().map(|n| format!("  {n}")));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::crontab_args;

    #[test]
    fn a_crontab_is_asked_for_by_its_owner_or_by_root() {
        assert_eq!(
            crontab_args("agent", Some("root")).unwrap(),
            ["-u", "agent", "-l"]
        );
        assert_eq!(crontab_args("agent", Some("agent")).unwrap(), ["-l"]);
        assert!(crontab_args("agent", Some("other")).is_err());
        assert!(crontab_args("agent", None).is_err());
    }
}
