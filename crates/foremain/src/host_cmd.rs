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
use std::fs;
use std::io::Read as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Component, Path, PathBuf};
use std::process::Command as Proc;

use clap::{Arg, ArgAction, ArgMatches, Command};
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

    fn is_plain_file(&self, path: &Path) -> bool {
        fs::symlink_metadata(self.real(path)).is_ok_and(|m| m.is_file())
    }

    /// A script's first comment line after `#!`. A file that is no script
    /// has none, and one under a credential path is not opened.
    fn purpose(&self, path: &Path) -> Option<String> {
        let real = self.real(path);
        // A link is judged by where it leads as well as by its own name.
        let target = fs::canonicalize(&real).ok()?;
        if is_credential(path) || is_credential(&target) || !target.is_file() {
            return None;
        }
        let mut head = Vec::new();
        fs::File::open(&target)
            .ok()?
            .take(HEAD_BYTES)
            .read_to_end(&mut head)
            .ok()?;
        first_comment(&String::from_utf8_lossy(&head))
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
                && let Ok(meta) = fs::metadata(self.real(&path))
                && meta.is_file()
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
/// a variable. A table in `/etc/cron.d` names a user before the command.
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

/// The configuration files packages own, from dpkg's status file.
fn package_files(m: &Machine) -> BTreeSet<PathBuf> {
    fs::read_to_string(m.real(Path::new("/var/lib/dpkg/status")))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let path = l.strip_prefix(" /")?.split_whitespace().next()?;
            Some(Path::new("/").join(path))
        })
        .collect()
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
        if m.real(f).is_file() {
            pieces.insert((Kind::File, f.clone()), named(Kind::File, f));
        }
        wanted.insert((Kind::File, f.clone()));
    }
    for key in &wanted {
        match pieces.remove(key) {
            Some(p) => report.present.push(p),
            None => report.missing.push(named(key.0, &key.1)),
        }
    }
    report.undeclared = pieces.into_values().chain(cron).collect();
    Ok(report)
}

/// Where each kind of unit file lives.
fn unit_dirs(m: &Machine) -> [(Kind, PathBuf); 2] {
    [
        (Kind::UserUnit, m.home.join(".config/systemd/user")),
        (Kind::SystemUnit, PathBuf::from("/etc/systemd/system")),
    ]
}

type Pieces = BTreeMap<(Kind, PathBuf), Piece>;

/// Every unit, program and script found on the machine, by kind and path,
/// and every cron line.
fn found(m: &Machine, user: &str, live: bool, not_read: &mut Vec<String>) -> (Pieces, Vec<Piece>) {
    let packaged = package_files(m);
    let mut pieces = Pieces::new();
    for (kind, dir) in &unit_dirs(m) {
        for name in m.names(dir, not_read) {
            let path = dir.join(&name);
            // A link is systemd's own (an enabled or masked unit), and
            // snapd writes the units of every snap here.
            if !UNIT_SUFFIXES.iter().any(|s| name.ends_with(s))
                || !m.is_plain_file(&path)
                || name.starts_with("snap-")
                || name.starts_with("snap.")
                || packaged.contains(&path)
            {
                continue;
            }
            match fs::read_to_string(m.real(&path)) {
                Ok(text) => {
                    pieces.insert((*kind, path.clone()), unit_piece(m, *kind, &path, &text));
                }
                Err(e) => not_read.push(format!("{}: {e}", path.display())),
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
            if fs::metadata(m.real(&path)).is_ok_and(|x| x.is_dir()) {
                continue;
            }
            let piece = plain(m, Kind::Program, &path);
            pieces.insert((Kind::Program, path), piece);
        }
    }
    let mut cron = user_cron(m, user, live, not_read);
    for name in m.names(Path::new("/etc/cron.d"), not_read) {
        let path = Path::new("/etc/cron.d").join(&name);
        if name.starts_with('.') || packaged.contains(&path) {
            continue;
        }
        match fs::read_to_string(m.real(&path)) {
            Ok(t) => cron.extend(cron_pieces(m, &path.display().to_string(), &t, true)),
            Err(e) => not_read.push(format!("{}: {e}", path.display())),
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
            pieces.insert((Kind::Script, path), piece);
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

fn unit_piece(m: &Machine, kind: Kind, path: &Path, text: &str) -> Piece {
    let text = text.replace("\\\n", " ");
    let mut runs = Vec::new();
    for key in ["ExecStartPre", "ExecStart", "ExecStartPost"] {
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

/// The session user's own cron table. Only root reads the spool, so the live
/// machine is asked through `crontab -l`.
fn user_cron(m: &Machine, user: &str, live: bool, not_read: &mut Vec<String>) -> Vec<Piece> {
    let table = format!("crontab of {user}");
    if !live {
        let spool = m.real(Path::new("/var/spool/cron/crontabs")).join(user);
        return match fs::read_to_string(spool) {
            Ok(t) => cron_pieces(m, &table, &t, false),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => {
                not_read.push(format!("{table}: {e}"));
                Vec::new()
            }
        };
    }
    match Proc::new("crontab").arg("-l").env("LC_ALL", "C").output() {
        Ok(o) if o.status.success() => {
            cron_pieces(m, &table, &String::from_utf8_lossy(&o.stdout), false)
        }
        Ok(o) => {
            let err = String::from_utf8_lossy(&o.stderr);
            if !err.contains("no crontab for") {
                not_read.push(format!("{table}: {}", err.trim()));
            }
            Vec::new()
        }
        // No cron on the machine means no cron lines.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => {
            not_read.push(format!("{table}: {e}"));
            Vec::new()
        }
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
