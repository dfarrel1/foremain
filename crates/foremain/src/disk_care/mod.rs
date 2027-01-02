//! Disk care (design 30.10): what on this computer is garbage, what is not
//! and why, and removing the garbage.
//!
//! Finding ([`find`], [`docker`]) proposes; checking ([`guard`],
//! [`in_use`]) keeps whatever holds unsaved work, is in use or cannot be
//! read. Each removal is checked again just before, and written to
//! `${XDG_STATE_HOME}/foremain/disk/cleaned.jsonl` before it happens.

pub mod cmd;
pub mod docker;
pub mod find;
pub mod guard;
pub mod in_use;
pub mod volumes;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Instant;

use foremain_core::user_config::UserConfig;
use serde::{Deserialize, Serialize};
use serde_json::json;

use find::{Candidate, Places};
use in_use::InUse;

/// The log keeps this much before the older half goes.
const LOG_CAP: u64 = 4 * 1024 * 1024;

/// What a thing is. The order is the order of removal: what a program
/// makes again unasked first, what may hold data last.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    /// A browser's or a build tool's temp folder.
    Leftover,
    /// A temp name the person listed in `disk.temp`.
    Named,
    /// An old log in a temp folder.
    Log,
    /// Docker's build cache.
    DockerCache,
    /// An untagged image.
    Image,
    /// A package manager's download cache.
    Package,
    /// A cargo target folder.
    Target,
    /// A finished session's temp folder.
    Session,
    /// A docker volume.
    Volume,
    /// The system journal: root's, so only listed.
    Journal,
    /// Not recognised: never removed.
    Unknown,
}

impl Kind {
    const fn label(self) -> &'static str {
        match self {
            Self::Leftover => "temp folders of browsers and build tools",
            Self::Named => "temp files named in disk.temp",
            Self::Log => "old logs",
            Self::DockerCache => "docker build cache",
            Self::Image => "untagged docker images",
            Self::Package => "package download caches",
            Self::Target => "cargo target folders",
            Self::Session => "temp folders of finished sessions",
            Self::Volume => "unnamed docker volumes with nothing in them",
            Self::Journal => "the system journal",
            Self::Unknown => "not recognised",
        }
    }

    const fn why(self) -> &'static str {
        match self {
            Self::Leftover => "left by a program that has ended",
            Self::Named => "its name is in disk.temp",
            Self::Log => "a log nothing writes to",
            Self::DockerCache => "not used for two days; docker builds it again",
            Self::Image => "no tag and no container",
            Self::Package => "its package manager fetches it again",
            Self::Target => "unused build output; cargo builds it again",
            Self::Session => "its session has ended",
            Self::Volume => "no name, no container, and nothing in it",
            Self::Journal | Self::Unknown => "",
        }
    }

    const fn docker(self) -> bool {
        matches!(self, Self::DockerCache | Self::Image | Self::Volume)
    }
}

/// One thing found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Item {
    pub kind: Kind,
    /// A path, or docker's id or name for it.
    pub what: String,
    pub bytes: u64,
    /// Seconds since anything in it changed.
    pub idle_secs: i64,
    /// Why it is kept; absent when it can go.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kept: Option<String>,
    /// Garbage by its kind, and changed too lately to go.
    #[serde(skip)]
    pub recent: bool,
}

/// The user config's `disk:` section.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    /// The keeper cleans by itself when a disk runs low: `on` or `off`.
    pub clean: Switch,
    /// Low is less than this share free, in percent.
    pub free_below: u64,
    /// A run by the keeper stops at this share free, in percent.
    pub free_to: u64,
    /// Never touched, with everything in them.
    pub skip: Vec<PathBuf>,
    /// Names in the temp folders that are garbage after a day; `*` stands
    /// for anything.
    pub temp: Vec<String>,
    /// The temp folders, when not `TMPDIR` or `/tmp`.
    pub temp_dirs: Vec<PathBuf>,
}

/// `on`, `off`, `true` or `false`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(try_from = "serde_json::Value")]
pub struct Switch(pub bool);

impl TryFrom<serde_json::Value> for Switch {
    type Error = String;
    fn try_from(v: serde_json::Value) -> Result<Self, String> {
        match (v.as_bool(), v.as_str()) {
            (Some(b), _) => Ok(Self(b)),
            (_, Some("on")) => Ok(Self(true)),
            (_, Some("off")) => Ok(Self(false)),
            _ => Err(format!("{v} is neither on nor off")),
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            clean: Switch(false),
            free_below: 15,
            free_to: 25,
            skip: Vec::new(),
            temp: Vec::new(),
            temp_dirs: Vec::new(),
        }
    }
}

/// `disk:` from the user config, `~/` spelled out.
pub fn config(u: &UserConfig, home: &Path) -> Result<Config, String> {
    let mut c: Config = u.parse_section("disk")?.unwrap_or_default();
    if c.free_to < c.free_below || c.free_to > 90 {
        return Err("disk.free_to must be from disk.free_below to 90".into());
    }
    if let Some(p) = c.temp.iter().find(|p| p.trim_matches('*').len() < 2) {
        return Err(format!("disk.temp: `{p}` would match too much"));
    }
    for p in c.skip.iter_mut().chain(&mut c.temp_dirs) {
        if let Ok(rest) = p.strip_prefix("~") {
            *p = home.join(rest);
        }
        if !p.is_absolute() {
            return Err(format!("disk: {} is not a full path", p.display()));
        }
        *p = fs::canonicalize(&*p).unwrap_or_else(|_| p.clone());
    }
    Ok(c)
}

/// The journal shows on the list from this size.
const JOURNAL_BYTES: u64 = 500_000_000;

/// The system journal, when it is large. Trimming it needs root, which
/// nothing here asks for.
pub fn journal() -> Option<Item> {
    let t = std::time::Duration::from_secs(30);
    let said = foremain_git::run("journalctl", ["--disk-usage"], None, t).stdout()?;
    let bytes = journal_bytes(&said).filter(|b| *b >= JOURNAL_BYTES)?;
    Some(Item {
        kind: Kind::Journal,
        what: "the system journal".into(),
        bytes,
        idle_secs: 0,
        kept: Some("root's; `sudo journalctl --vacuum-size=500M` trims it".into()),
        recent: false,
    })
}

/// `Archived and active journals take up 3.9G in the file system.`
fn journal_bytes(said: &str) -> Option<u64> {
    let w = said.split("take up ").nth(1)?.split_whitespace().next()?;
    let at = w.find(|c: char| c.is_ascii_alphabetic())?;
    let unit = match &w[at..=at] {
        "K" => 1024.0,
        "M" => 1024.0 * 1024.0,
        "G" => 1024.0 * 1024.0 * 1024.0,
        "T" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
        _ => 1.0,
    };
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    w[..at].parse::<f64>().ok().map(|n| (n * unit) as u64)
}

/// One run: where, when, and by which rules.
#[derive(Debug)]
pub struct Run {
    pub places: Places,
    pub config: Config,
    pub now: i64,
    /// Looking stops then, and what was not reached is not listed.
    pub until: Instant,
    /// `${XDG_STATE_HOME}/foremain`.
    pub state: PathBuf,
}

/// The log of removals.
pub fn log_path(state: &Path) -> PathBuf {
    state.join("disk/cleaned.jsonl")
}

impl Run {
    /// Check one candidate.
    fn judge(&self, c: &Candidate, used: &InUse) -> Item {
        // New files of a kind nobody knows are not listed: not sized either.
        let since = (c.kind == Kind::Unknown).then_some(self.now - c.idle);
        let s = guard::survey(&c.path, since);
        let idle_secs = self.now - s.newest;
        let mut i = Item {
            kind: c.kind,
            what: c.path.display().to_string(),
            bytes: s.bytes,
            idle_secs,
            kept: None,
            recent: s.blocked.is_none() && idle_secs < c.idle,
        };
        if i.recent {
            i.kept = Some(format!("goes after {} unchanged", cmd::days(c.idle)));
            return i;
        }
        i.kept = if let Some(p) = self
            .config
            .skip
            .iter()
            .find(|p| c.path.starts_with(p) || p.starts_with(&c.path))
        {
            Some(format!("disk.skip names {}", p.display()))
        } else {
            s.blocked
                .clone()
                .or_else(|| used.user_of(&c.path))
                .or_else(|| (c.kind == Kind::Target).then(|| tracked(&c.path)).flatten())
                .or_else(|| guard::unsaved(&c.path, &s).unwrap_or_else(Some))
                .or_else(|| (c.kind == Kind::Unknown).then(|| "not recognised as garbage".into()))
        };
        i
    }

    /// Everything of the `wanted` kinds found in folders, checked.
    pub fn folders(&self, used: &InUse, wanted: impl Fn(Kind) -> bool) -> Vec<(Candidate, Item)> {
        let found = find::candidates(&self.places, &self.config, &wanted, self.until);
        let (next, out) = (Mutex::new(found.into_iter()), Mutex::new(Vec::new()));
        std::thread::scope(|s| {
            for _ in 0..find::THREADS {
                s.spawn(|| {
                    while Instant::now() < self.until {
                        let Some(c) = lock(&next).next() else { break };
                        let i = self.judge(&c, used);
                        lock(&out).push((c, i));
                    }
                });
            }
        });
        out.into_inner()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .into_iter()
            // Someone's new files are nobody's business yet.
            .filter(|(c, i)| !(i.recent && c.kind == Kind::Unknown))
            .collect()
    }

    /// Check a folder again and remove it. `Ok` holds what was removed;
    /// `Err` why nothing was.
    pub fn remove_folder(&self, c: &Candidate, used: &mut InUse) -> Result<Item, String> {
        used.refresh()?;
        let i = self.judge(c, used);
        if let Some(why) = &i.kept {
            return Err(why.clone());
        }
        self.log(&i, None)?;
        let done = if c.path.is_dir() {
            fs::remove_dir_all(&c.path)
        } else {
            fs::remove_file(&c.path)
        };
        done.map_err(|e| self.failed(&i, &e.to_string()))?;
        Ok(i)
    }

    /// Remove one of docker's items.
    pub fn remove_docker(&self, i: &Item) -> Result<Item, String> {
        self.log(i, None)?;
        docker::remove(i, self.now).map_err(|e| self.failed(i, &e))?;
        Ok(i.clone())
    }

    fn failed(&self, i: &Item, why: &str) -> String {
        match self.log(i, Some(why)) {
            Ok(()) => why.to_owned(),
            Err(e) => format!("{why}; and the log: {e}"),
        }
    }

    /// One line per removal, written first: nothing goes unrecorded. A
    /// second line with `failed` follows one that did not work.
    fn log(&self, i: &Item, failed: Option<&str>) -> Result<(), String> {
        let path = log_path(&self.state);
        let mut line = json!({
            "at": foremain_core::time::Timestamp::from_unix(foremain_sys::clock::unix_secs()).to_string(),
            "what": i.what,
            "kind": i.kind,
            "bytes": i.bytes,
            "idle_secs": i.idle_secs,
            "why": i.kind.why(),
        });
        if let Some(f) = failed {
            line["failed"] = f.into();
        }
        fs::create_dir_all(self.state.join("disk"))
            .and_then(|()| foremain_sys::fsx::append_line(&path, &line.to_string(), LOG_CAP))
            .map_err(|e| format!("{}: {e}", path.display()))
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Why a target folder is not only build output: git tracks a file in it.
/// A work tree whose repository is gone tracks nothing.
fn tracked(target: &Path) -> Option<String> {
    let tree = target
        .ancestors()
        .skip(1)
        .find(|a| a.join(".git").exists())?;
    if let Ok(t) = fs::read_to_string(tree.join(".git"))
        && let Some(d) = t.strip_prefix("gitdir: ")
        && !tree.join(d.trim()).exists()
    {
        return None;
    }
    let path = target.display().to_string();
    let t = std::time::Duration::from_secs(60);
    match foremain_git::git_isolated(["ls-files", "--", &path], Some(tree), t) {
        foremain_git::Outcome::Success(o) if o.stdout.is_empty() => None,
        foremain_git::Outcome::Success(_) => Some("git tracks files in it".into()),
        o => Some(crate::tools::common::describe("git ls-files", &o)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Result<Config, String> {
        config(&UserConfig::parse(text).unwrap(), Path::new("/h"))
    }

    #[test]
    fn the_journals_size_is_read_from_what_it_says() {
        let said =
            |s: &str| format!("Archived and active journals take up {s} in the file system.");
        assert_eq!(journal_bytes(&said("1.5G")), Some(1_610_612_736));
        assert_eq!(journal_bytes(&said("48.0M")), Some(50_331_648));
        assert_eq!(journal_bytes("No journal files were found."), None);
    }

    #[test]
    fn the_section_is_off_until_asked_and_refuses_what_it_does_not_know() {
        assert_eq!(parse("{}").unwrap(), Config::default());
        assert!(!Config::default().clean.0);
        assert!(parse("disk: {clean: on}").unwrap().clean.0);
        assert!(parse("disk: {clean: true}").unwrap().clean.0);
        assert_eq!(
            parse("disk: {skip: [~/keep]}").unwrap().skip,
            [PathBuf::from("/h/keep")]
        );
        for bad in [
            "disk: {clean: maybe}",
            "disk: {cleen: on}",
            "disk: {temp: ['*']}",
            "disk: {free_to: 5}",
            "disk: {skip: [keep]}",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }
}
