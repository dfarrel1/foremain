//! One bus on this computer: namespace files, appends and cursors.
//!
//! Agents append one line per event to a per-namespace file and read by byte
//! offset. The layout is the contract shared with today's `abus` and `abusd`:
//! `buses/<bus>/internal.jsonl`, `buses/<bus>/shared/<space>.jsonl`, and
//! `cursors/<bus>/<ns>/<session>` under the bus state directory.

use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow, bail};
use foremain_core::bus::time::{format_ts, parse_ts};
use foremain_core::bus::{Event, INTERNAL, derived_id, space_of, ulid, valid_name, validate_ns};

use crate::env::Env;
use crate::identity::Identity;
use crate::location::legacy_file;

/// Window in which an identical (level, owner, msg) event is refused.
pub const RATE_LIMIT_SECS: i64 = 60;
/// Largest line a reader accepts.
const MAX_LINE: usize = 1 << 20;

/// Milliseconds since the epoch, from a clock tests can replace.
pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

/// The system clock.
pub fn system_clock() -> Clock {
    Arc::new(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
    })
}

/// Create a directory and its parents, mode 0700 for those created.
pub fn mkdirs(p: &Path) -> std::io::Result<()> {
    let mut b = fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        b.mode(0o700);
    }
    b.create(p)
}

fn open_append(p: &Path) -> std::io::Result<File> {
    let mut o = OpenOptions::new();
    o.append(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o.open(p)
}

/// Write a file atomically (temporary file and rename), mode 0600.
pub fn write_atomic(p: &Path, data: &[u8]) -> Result<()> {
    if let Some(d) = p.parent() {
        mkdirs(d)?;
    }
    let tmp = p.with_extension("tmp");
    let _ = fs::remove_file(&tmp);
    let mut o = OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    let mut f = o
        .open(&tmp)
        .with_context(|| format!("create {}", tmp.display()))?;
    f.write_all(data)?;
    drop(f);
    fs::rename(&tmp, p).with_context(|| format!("rename {} to {}", tmp.display(), p.display()))?;
    Ok(())
}

/// An event read from a file, with where it was found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    /// The parsed event.
    pub event: Event,
    /// The exact stored line, without the newline.
    pub line: String,
    /// Byte offset of the line's first byte.
    pub offset: u64,
}

impl Record {
    /// A version 1 line (no `v`).
    pub fn legacy(&self) -> bool {
        self.event.v == 0
    }

    /// The event's ID, or the derived ID of a version 1 line.
    pub fn effective_id(&self) -> String {
        if self.event.id.is_empty() {
            derived_id(&self.line)
        } else {
            self.event.id.clone()
        }
    }
}

/// The resolved paths of one bus.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    /// Bus name.
    pub bus: String,
    /// `${XDG_STATE_HOME}/agent-bus`.
    pub state: PathBuf,
    /// Version 1 file layout.
    pub legacy: bool,
    /// The version 1 file of this bus (used in legacy mode).
    pub legacy_file: PathBuf,
}

fn ns_rel(ns: &str) -> Result<PathBuf> {
    validate_ns(ns).map_err(|e| anyhow!(e))?;
    Ok(match space_of(ns) {
        Some(space) => Path::new("shared").join(space),
        None => PathBuf::from("internal"),
    })
}

/// A session ID made safe as a file name: anything but `[A-Za-z0-9._-]`
/// becomes `_`, and a leading `.` becomes `_`.
pub fn safe_name(s: &str) -> String {
    if s.is_empty() {
        return "_".into();
    }
    let mut out: String = s
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if out.starts_with('.') {
        out.replace_range(..1, "_");
    }
    out
}

impl Layout {
    /// The layout of `bus` in this environment.
    pub fn new(env: &Env, bus: &str, legacy: bool) -> Result<Layout> {
        Ok(Layout {
            bus: bus.into(),
            state: env.state_dir()?,
            legacy,
            legacy_file: legacy_file(env, bus)?,
        })
    }

    /// The path agents use for a namespace file.
    pub fn file(&self, ns: &str) -> Result<PathBuf> {
        let mut p = self.state.join("buses").join(&self.bus).join(ns_rel(ns)?);
        p.set_extension("jsonl");
        Ok(p)
    }

    /// The regular file that holds a namespace's events: the version 1 file
    /// for internal in legacy mode, else [`Layout::file`].
    pub fn real_file(&self, ns: &str) -> Result<PathBuf> {
        if self.legacy && ns == INTERNAL {
            ns_rel(ns)?;
            Ok(self.legacy_file.clone())
        } else {
            self.file(ns)
        }
    }

    /// A session's cursor file for a namespace.
    pub fn cursor_file(&self, ns: &str, session: &str) -> Result<PathBuf> {
        Ok(self
            .state
            .join("cursors")
            .join(&self.bus)
            .join(ns_rel(ns)?)
            .join(safe_name(session)))
    }

    /// Create directories and, in legacy mode, the link from the new
    /// internal path to the version 1 file. Refuses a layout that would
    /// split the bus across two files.
    pub fn prepare(&self, ns: &str) -> Result<()> {
        let real = self.real_file(ns)?;
        if let Some(d) = real.parent() {
            mkdirs(d)?;
        }
        let link = self.file(ns)?;
        if link == real {
            if fs::symlink_metadata(&link).is_ok_and(|m| m.file_type().is_symlink()) {
                bail!(
                    "{} is a symbolic link, which means this bus used the version 1 layout, but legacy mode is off\n  fix: add `legacy: true` to the bus config.yaml, or move the file it points to into its place",
                    link.display()
                );
            }
            return Ok(());
        }
        if let Some(d) = link.parent() {
            mkdirs(d)?;
        }
        match fs::symlink_metadata(&link) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                #[cfg(unix)]
                std::os::unix::fs::symlink(&real, &link)?;
                Ok(())
            }
            Err(e) => Err(e.into()),
            Ok(m) if m.file_type().is_symlink() => {
                let target = fs::read_link(&link)?;
                if target != real {
                    bail!(
                        "{} points to {}, expected {}; remove the link and run again",
                        link.display(),
                        target.display(),
                        real.display()
                    );
                }
                Ok(())
            }
            Ok(_) => bail!(
                "{} is a regular file but legacy mode is on, so events go to {}\n  fix: merge the two files and remove {}, or set legacy: false in the bus config.yaml",
                link.display(),
                real.display(),
                link.display()
            ),
        }
    }
}

/// One bus on this computer.
#[derive(Clone)]
pub struct Bus {
    /// Paths.
    pub layout: Layout,
    /// The clock; tests replace it.
    pub clock: Clock,
}

impl std::fmt::Debug for Bus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Bus")
            .field("layout", &self.layout)
            .finish_non_exhaustive()
    }
}

fn random10() -> Result<[u8; 10]> {
    let mut b = [0u8; 10];
    getrandom::fill(&mut b).map_err(|e| anyhow!("no randomness for an event id: {e}"))?;
    Ok(b)
}

impl Bus {
    /// A bus with the system clock.
    pub fn new(layout: Layout) -> Bus {
        Bus {
            layout,
            clock: system_clock(),
        }
    }

    /// Now, in milliseconds.
    pub fn now_ms(&self) -> i64 {
        (self.clock)()
    }

    /// A new version 2 event filled from an identity. The caller sets the
    /// level, message, topic, namespace, recipients and references.
    pub fn new_event(&self, id: &Identity) -> Result<Event> {
        let ms = self.now_ms();
        Ok(Event {
            v: foremain_core::bus::FORMAT_VERSION,
            id: ulid::new_id(u64::try_from(ms).unwrap_or(0), random10()?),
            ts: format_ts(ms.div_euclid(1000)),
            level: "info".into(),
            topic: "update".into(),
            ns: INTERNAL.into(),
            bus: self.layout.bus.clone(),
            owner: id.owner.clone(),
            party: id.party.clone(),
            provider: id.provider.clone(),
            agent: id.agent.clone(),
            session_id: id.session_id.clone(),
            track: id.track.clone(),
            host: id.host.clone(),
            cwd: id.cwd.clone(),
            branch: id.branch.clone(),
            ..Event::default()
        })
    }

    /// Validate, rotate, rate-limit and append one event with a single
    /// write. `force` skips the rate limit. Events in shared namespaces lose
    /// `host` and `cwd`: they leave this party.
    pub fn append(&self, ev: &Event, force: bool) -> Result<()> {
        let mut ev = ev.clone();
        if ev.ns != INTERNAL {
            ev.host.clear();
            ev.cwd.clear();
        }
        ev.validate().map_err(|e| anyhow!(e))?;
        self.layout.prepare(&ev.ns)?;
        let path = self.layout.real_file(&ev.ns)?;
        if let Err(e) = rotate_if_needed(&path, self.now_ms()) {
            eprintln!("warning: bus rotation of {} failed: {e}", path.display());
        }
        if !force {
            rate_limit_check(&path, &ev, self.now_ms())?;
        }
        let mut line = ev.to_line();
        line.push('\n');
        let mut f =
            open_append(&path).with_context(|| format!("open bus file {}", path.display()))?;
        f.write_all(line.as_bytes())
            .with_context(|| format!("write event to {}", path.display()))?;
        Ok(())
    }

    /// Size of a namespace file, 0 when absent.
    pub fn size(&self, ns: &str) -> Result<u64> {
        match fs::metadata(self.layout.real_file(ns)?) {
            Ok(m) => Ok(m.len()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(0),
            Err(e) => Err(e.into()),
        }
    }

    /// The records of a namespace file from byte offset `since` up to the
    /// size the file had when reading started, and that end offset. Lines
    /// that are not JSON objects are skipped; a partial last line is left
    /// for the next read; a `since` past the end means the file was rotated,
    /// and reading restarts at 0.
    pub fn read(&self, ns: &str, since: u64) -> Result<(Vec<Record>, u64)> {
        let path = self.layout.real_file(ns)?;
        let mut f = match File::open(&path) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((vec![], 0)),
            Err(e) => return Err(e.into()),
        };
        let end = f.metadata()?.len();
        let since = if since > end { 0 } else { since };
        f.seek(SeekFrom::Start(since))?;
        let mut r = BufReader::new(f.take(end - since));
        let mut out = vec![];
        let mut off = since;
        let mut buf = Vec::new();
        loop {
            buf.clear();
            let n = r.read_until(b'\n', &mut buf)?;
            if n == 0 {
                break;
            }
            if buf.last() != Some(&b'\n') {
                // A partial last line is still being written.
                return Ok((out, off));
            }
            let start = off;
            off += n as u64;
            if buf.len() > MAX_LINE {
                continue;
            }
            let raw = String::from_utf8_lossy(&buf);
            let raw = raw.trim_end_matches(['\r', '\n']);
            if let Some(event) = Event::from_line(raw) {
                out.push(Record {
                    event,
                    line: raw.to_string(),
                    offset: start,
                });
            }
        }
        Ok((out, end))
    }

    /// The last record in a namespace file whose ID (or derived ID) or `ts`
    /// equals `reference`.
    pub fn find(&self, ns: &str, reference: &str) -> Result<Record> {
        let (recs, _) = self.read(ns, 0)?;
        recs.into_iter()
            .rev()
            .find(|r| r.effective_id() == reference || r.event.ts == reference)
            .ok_or_else(|| {
                let path = self.layout.real_file(ns).unwrap_or_default();
                anyhow!(
                    "no event with id or ts {reference:?} in {} (archived months are not searched); list ids with: foremain bus tail --ns {ns} --format text",
                    path.display()
                )
            })
    }

    /// A session's stored cursor for a namespace, 0 when none.
    pub fn load_cursor(&self, ns: &str, session: &str) -> Result<u64> {
        match fs::read_to_string(self.layout.cursor_file(ns, session)?) {
            Ok(t) => Ok(t.trim().parse().unwrap_or(0)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(0),
            Err(e) => Err(e.into()),
        }
    }

    /// Store a session's cursor for a namespace.
    pub fn store_cursor(&self, ns: &str, session: &str, off: u64) -> Result<()> {
        write_atomic(
            &self.layout.cursor_file(ns, session)?,
            format!("{off}\n").as_bytes(),
        )
    }

    /// Whether a session has a stored cursor for a namespace.
    pub fn has_cursor(&self, ns: &str, session: &str) -> bool {
        self.layout
            .cursor_file(ns, session)
            .is_ok_and(|p| p.exists())
    }

    /// The namespaces that have a file: internal first, then shared spaces
    /// in name order.
    pub fn namespaces(&self) -> Result<Vec<String>> {
        let mut out = vec![INTERNAL.to_string()];
        let dir = self
            .layout
            .state
            .join("buses")
            .join(&self.layout.bus)
            .join("shared");
        let rd = match fs::read_dir(&dir) {
            Ok(rd) => rd,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
            Err(e) => return Err(e.into()),
        };
        let mut spaces: Vec<String> = rd
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| !t.is_dir()))
            .filter_map(|e| {
                let n = e.file_name().to_string_lossy().into_owned();
                n.strip_suffix(".jsonl")
                    .filter(|s| valid_name(s))
                    .map(String::from)
            })
            .collect();
        spaces.sort();
        out.extend(spaces.into_iter().map(|s| format!("shared/{s}")));
        Ok(out)
    }
}

fn month_of(secs: i64) -> String {
    format_ts(secs)[..7].to_string()
}

/// Rename `path` to `path-YYYY-MM` when it was last modified in an earlier
/// UTC month than now: the version 1 rotation rule.
fn rotate_if_needed(path: &Path, now_ms: i64) -> Result<()> {
    let m = match fs::metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    let mtime = m
        .modified()?
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0));
    let (then, now) = (month_of(mtime), month_of(now_ms.div_euclid(1000)));
    if then == now {
        return Ok(());
    }
    let mut archived = path.as_os_str().to_owned();
    archived.push(format!("-{then}"));
    fs::rename(path, PathBuf::from(archived))?;
    Ok(())
}

/// Refuse an event whose (level, owner, msg) matches one in the last 16 KiB
/// of the file written within the rate-limit window.
fn rate_limit_check(path: &Path, ev: &Event, now_ms: i64) -> Result<()> {
    let mut f = match File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    let size = f.metadata()?.len();
    f.seek(SeekFrom::Start(size.saturating_sub(16 * 1024)))?;
    let mut text = String::new();
    let mut bytes = Vec::new();
    f.read_to_end(&mut bytes)?;
    text.push_str(&String::from_utf8_lossy(&bytes));
    let cutoff = now_ms.div_euclid(1000) - RATE_LIMIT_SECS;
    for l in text.lines() {
        let Some(prior) = Event::from_line(l) else {
            continue;
        };
        if prior.level != ev.level || prior.owner != ev.owner || prior.msg != ev.msg {
            continue;
        }
        if parse_ts(&prior.ts).is_some_and(|t| t > cutoff) {
            bail!(
                "rate-limited: identical (level={}, owner={}, msg) written at {}, within {RATE_LIMIT_SECS}s; pass --force to write it anyway",
                ev.level,
                ev.owner,
                prior.ts
            );
        }
    }
    Ok(())
}
