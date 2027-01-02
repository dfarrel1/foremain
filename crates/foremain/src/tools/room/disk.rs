//! Disk as a [`Resource`]: free room on one file system, and the leases on it
//! as its promises (design 52.6, 52.10).

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use foremain_core::resource::{Entry, Kind, Reading, Resource, Use};

use foremain_core::room::{self, Lease, Phase, Until};

use crate::tools::common::{free_bytes, size_bytes};
use crate::tools::procs;

/// How long the sizes of all leased folders may take to read.
pub const MEASURE_SECS: u64 = 10;

/// What a granted entry's promise is written with.
pub type Write<'a> = dyn Fn(&Entry) -> Result<(), String> + 'a;

/// What takes back a promise by its name.
pub type Undo<'a> = dyn Fn(&str) -> Result<(), String> + 'a;

/// The disk of the file system that holds `at`.
pub struct Disk<'a> {
    /// The lease files.
    pub leases: PathBuf,
    /// A folder on the file system: where the new folder goes.
    pub at: PathBuf,
    /// The file system's device.
    pub device: u64,
    /// `fleet.min_disk_gib`, in bytes.
    pub floor: std::cell::Cell<u64>,
    /// The boot this machine runs in and its uptime, to tell whether a
    /// lease's job still runs.
    pub boot: String,
    /// Writes the lease of a granted entry.
    pub write: Box<Write<'a>>,
    /// Takes back what `write` wrote.
    pub undo: Box<Undo<'a>>,
}

impl Disk<'_> {
    /// Whether the holder of a lease may still write to its folder, read
    /// from what is quick to read: a job that has ended, or a folder whose
    /// removal has begun, takes nothing more.
    fn writes(&self, l: &Lease, uptime: Option<i64>) -> bool {
        if l.phase == Phase::Ending {
            return false;
        }
        if let Some(s) = &l.starting
            && s.boot == self.boot
            && uptime.is_none_or(|u| u < s.by_uptime)
        {
            return true;
        }
        match &l.until {
            Until::Job { pid, start, boot } => {
                *boot == self.boot && procs::start_ticks(*pid) == Some(*start)
            }
            _ => true,
        }
    }

    /// The leases on this file system and the lease files that could not be
    /// read and may name a folder on it.
    fn leases(&self) -> (Vec<Lease>, Vec<String>) {
        let (good, bad) = super::leases(&self.leases);
        let here = |p: &Path| fs::metadata(p).map(|m| MetadataExt::dev(&m) == self.device);
        let unread = bad
            .into_iter()
            .filter(|b| b.path.as_deref().is_none_or(|p| here(p).unwrap_or(true)))
            .map(|b| b.why)
            .collect();
        let good = good
            .into_iter()
            .filter(|l| l.device == self.device)
            .collect();
        (good, unread)
    }
}

/// Whole seconds since boot.
pub(super) fn uptime() -> Option<i64> {
    let t = fs::read_to_string("/proc/uptime").ok()?;
    let whole = t.split_whitespace().next()?.split('.').next()?;
    whole.parse().ok()
}

impl Resource for Disk<'_> {
    fn measure(&self, before: Option<&Reading>) -> Reading {
        let (leases, unread) = self.leases();
        let up = uptime();
        let measured: BTreeMap<&str, Use> = before.map_or_else(BTreeMap::new, |b| {
            b.claims.iter().map(|c| (c.id.as_str(), c.used)).collect()
        });
        let until = Instant::now() + Duration::from_secs(MEASURE_SECS);
        let claims = leases
            .iter()
            .map(|l| {
                let used = match before {
                    // A lease written since the first reading: nothing of
                    // it is counted as used.
                    Some(_) => measured
                        .get(l.id.as_str())
                        .copied()
                        .unwrap_or(Use::AtLeast(0)),
                    None => size(Path::new(&l.path), self.device, until),
                };
                room::claim(l, used, self.writes(l, up))
            })
            .collect();
        let free = free_bytes(&self.at)
            .ok_or_else(|| format!("the free room of {} cannot be read", self.at.display()));
        let now = Reading {
            kind: Kind::Disk,
            free,
            claims,
            unread,
        };
        match before {
            Some(b) => now.lower(&b.free),
            None => now,
        }
    }

    fn limit(&self) -> u64 {
        self.floor.get()
    }

    fn most(&self) -> Result<u64, String> {
        size_bytes(&self.at)
            .map(|s| s.saturating_sub(self.floor.get()))
            .ok_or_else(|| format!("the size of {} cannot be read", self.at.display()))
    }

    fn promise(&self, granted: &Entry) -> Result<(), String> {
        (self.write)(granted)
    }

    fn take_back(&self, id: &str) -> Result<(), String> {
        (self.undo)(id)
    }
}

/// The bytes a folder takes on disk: blocks, a file with several names
/// once, nothing on another file system. A folder that is not there uses
/// nothing; one that cannot be opened is unknown; one read in part before
/// `until`, or with parts that could not be read, is at least what was read.
pub fn size(root: &Path, device: u64, until: Instant) -> Use {
    let m = match fs::symlink_metadata(root) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Use::Known(0),
        Err(_) => return Use::Unknown,
    };
    if !m.is_dir() {
        return Use::Known(m.blocks().saturating_mul(512));
    }
    if fs::read_dir(root).is_err() {
        return Use::Unknown;
    }
    let mut seen = HashSet::new();
    let mut total = m.blocks().saturating_mul(512);
    let mut whole = true;
    let mut todo = vec![root.to_path_buf()];
    while let Some(d) = todo.pop() {
        if Instant::now() >= until {
            whole = false;
            break;
        }
        let Ok(entries) = fs::read_dir(&d) else {
            whole = false;
            continue;
        };
        for e in entries {
            let Ok(m) = e.and_then(|e| e.metadata().map(|m| (e.path(), m))) else {
                whole = false;
                continue;
            };
            let (p, m) = m;
            if MetadataExt::dev(&m) != device {
                continue;
            }
            if m.nlink() > 1 && !m.is_dir() && !seen.insert(m.ino()) {
                continue;
            }
            total = total.saturating_add(m.blocks().saturating_mul(512));
            if m.is_dir() {
                todo.push(p);
            }
        }
    }
    if whole {
        Use::Known(total)
    } else {
        Use::AtLeast(total)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_is_counted_by_its_blocks_and_a_second_name_once() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("f");
        fs::create_dir_all(root.join("a/b")).unwrap();
        fs::write(root.join("a/b/x"), vec![1u8; 200_000]).unwrap();
        fs::hard_link(root.join("a/b/x"), root.join("y")).unwrap();
        let dev = MetadataExt::dev(&fs::metadata(&root).unwrap());
        let far = Instant::now() + Duration::from_secs(30);
        let Use::Known(n) = size(&root, dev, far) else {
            panic!("not read whole");
        };
        assert!((200_000..400_000).contains(&n), "{n}");
        assert_eq!(size(&t.path().join("none"), dev, far), Use::Known(0));
        // Out of time: what was read is a minimum.
        assert!(matches!(size(&root, dev, Instant::now()), Use::AtLeast(_)));
    }
}
