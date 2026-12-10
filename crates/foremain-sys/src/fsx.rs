//! Files the way foremAIn writes them: whole-file replacement through a
//! temporary file and a rename (a reader never sees half a file), an
//! explicit choice of durability and mode, logs capped by size, and reads
//! with a size limit.

use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

/// How hard a write tries to survive a crash.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Durability {
    /// Flush the data to the disk before the rename (`fsync`, or
    /// `F_FULLFSYNC` on macOS, 5 to 10 ms there). For records a person
    /// relies on: track records, desired state, keys.
    Durable,
    /// Rename only: atomic for readers, and a crash may keep the previous
    /// copy. For state rewritten often: the session registry, throttles.
    Atomic,
}

/// The permission bits a written file gets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// 0600 in directories created 0700: foremAIn's own state.
    Private,
    /// 0644: files meant to be read by others or committed.
    Shared,
    /// The existing file's mode, 0644 for a new file: a person's project
    /// files that foremAIn edits.
    Keep,
}

/// Create `dir` and its missing parents, each created one with mode 0700.
pub fn ensure_private_dir(dir: &Path) -> io::Result<()> {
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
    }
}

fn ensure_parent(path: &Path, mode: Mode) -> io::Result<()> {
    match path.parent().filter(|p| !p.as_os_str().is_empty()) {
        Some(dir) if mode == Mode::Private => ensure_private_dir(dir),
        Some(dir) => fs::create_dir_all(dir),
        None => Ok(()),
    }
}

#[cfg(unix)]
fn bits(path: &Path, mode: Mode) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    match mode {
        Mode::Private => 0o600,
        Mode::Shared => 0o644,
        Mode::Keep => fs::metadata(path).map_or(0o644, |m| m.permissions().mode() & 0o777),
    }
}

/// A temporary file name beside `path`, unique within this process too.
fn temp_beside(path: &Path) -> std::path::PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    let name = path
        .file_name()
        .map_or_else(|| "f".into(), |n| n.to_string_lossy().into_owned());
    path.with_file_name(format!(
        ".{name}.tmp-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ))
}

/// Replace `path` with `data` through a temporary file beside it and a
/// rename. On failure the temporary file is removed and `path` is
/// unchanged.
pub fn write_atomic(
    path: &Path,
    data: &[u8],
    mode: Mode,
    durability: Durability,
) -> io::Result<()> {
    ensure_parent(path, mode)?;
    let tmp = temp_beside(path);
    let result = (|| {
        let mut o = OpenOptions::new();
        o.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.mode(bits(path, mode));
        }
        let mut f = o.open(&tmp)?;
        #[cfg(unix)]
        {
            // The creation mode is filtered by the umask; set it exactly.
            use std::os::unix::fs::PermissionsExt;
            f.set_permissions(fs::Permissions::from_mode(bits(path, mode)))?;
        }
        f.write_all(data)?;
        if durability == Durability::Durable {
            f.sync_all()?;
        }
        drop(f);
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Append `line` (newlines in it become spaces) to a private log, keeping
/// the log near `cap` bytes: past the cap, the older half is dropped first,
/// cut at a line boundary. The cut works on bytes, so text of any encoding,
/// or none, is safe.
pub fn append_line(path: &Path, line: &str, cap: u64) -> io::Result<()> {
    let mut f = open_log(path, cap)?;
    // One write call: appends under the pipe-buffer size do not interleave.
    let mut buf = line.replace(['\n', '\r'], " ");
    buf.push('\n');
    f.write_all(buf.as_bytes())
}

/// Open a private log for appending, first keeping it near `cap` bytes as
/// [`append_line`] does: past the cap, the older half is dropped, cut at a
/// line boundary. For a log another process writes to, such as a child's
/// redirected output, so it is capped each time it is opened.
pub fn open_log(path: &Path, cap: u64) -> io::Result<fs::File> {
    ensure_parent(path, Mode::Private)?;
    if fs::metadata(path).is_ok_and(|m| m.len() > cap) {
        let bytes = fs::read(path)?;
        let half = bytes.len() / 2;
        let cut = bytes[half..]
            .iter()
            .position(|&b| b == b'\n')
            .map_or(bytes.len(), |i| half + i + 1);
        write_atomic(path, &bytes[cut..], Mode::Private, Durability::Atomic)?;
    }
    let mut o = OpenOptions::new();
    o.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o.open(path)
}

/// Read a whole file of at most `max` bytes; a larger file is an
/// `InvalidData` error, read no further than `max + 1` bytes.
pub fn read_limited(path: &Path, max: u64) -> io::Result<Vec<u8>> {
    let mut buf = Vec::new();
    fs::File::open(path)?
        .take(max.saturating_add(1))
        .read_to_end(&mut buf)?;
    if buf.len() as u64 > max {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{} is larger than {max} bytes", path.display()),
        ));
    }
    Ok(buf)
}

/// When `path` was last modified, in seconds since the Unix epoch; `None`
/// when it cannot be read or its time is before the epoch.
pub fn mtime(path: &Path) -> Option<i64> {
    let modified = fs::metadata(path).ok()?.modified().ok()?;
    let since = modified.duration_since(std::time::UNIX_EPOCH).ok()?;
    i64::try_from(since.as_secs()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn mode_of(p: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(p).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn atomic_write_modes_and_no_leftovers() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("a/b/state.json");
        write_atomic(&p, b"one", Mode::Private, Durability::Durable).unwrap();
        write_atomic(&p, b"two", Mode::Private, Durability::Atomic).unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"two");
        let names: Vec<_> = fs::read_dir(p.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names.len(), 1, "no temp file left: {names:?}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(mode_of(&p), 0o600);
            assert_eq!(mode_of(&t.path().join("a")), 0o700);

            let shared = t.path().join("rec.yaml");
            write_atomic(&shared, b"x", Mode::Shared, Durability::Durable).unwrap();
            assert_eq!(mode_of(&shared), 0o644);

            let kept = t.path().join("script.sh");
            fs::write(&kept, "old").unwrap();
            fs::set_permissions(&kept, fs::Permissions::from_mode(0o750)).unwrap();
            write_atomic(&kept, b"new", Mode::Keep, Durability::Atomic).unwrap();
            assert_eq!(mode_of(&kept), 0o750);
            write_atomic(
                &t.path().join("new.md"),
                b"n",
                Mode::Keep,
                Durability::Atomic,
            )
            .unwrap();
            assert_eq!(mode_of(&t.path().join("new.md")), 0o644);
        }
    }

    #[test]
    fn a_failed_write_leaves_the_old_file_and_no_temp() {
        let t = tempfile::tempdir().unwrap();
        // The target is a directory, so the rename fails.
        let p = t.path().join("dir");
        fs::create_dir(&p).unwrap();
        fs::write(p.join("inside"), "keep").unwrap();
        assert!(write_atomic(&p, b"x", Mode::Shared, Durability::Atomic).is_err());
        assert_eq!(fs::read_to_string(p.join("inside")).unwrap(), "keep");
        assert_eq!(fs::read_dir(t.path()).unwrap().count(), 1);
    }

    #[test]
    fn open_log_caps_a_log_before_another_writer_appends() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("logs/child.log");
        let text = (0..100).fold(String::new(), |mut t, i| {
            t.push_str("line ");
            t.push_str(&i.to_string());
            t.push('\n');
            t
        });
        {
            let mut f = open_log(&p, 10_000).unwrap();
            f.write_all(text.as_bytes()).unwrap();
        }
        let before = fs::metadata(&p).unwrap().len();
        let mut f = open_log(&p, 200).unwrap();
        f.write_all(b"next\n").unwrap();
        let after = fs::read_to_string(&p).unwrap();
        assert!((after.len() as u64) < before);
        assert!(after.starts_with("line "), "{after}");
        assert!(after.ends_with("line 99\nnext\n"));
        #[cfg(unix)]
        assert_eq!(mode_of(&p) & 0o777, 0o600);
    }

    #[test]
    fn capped_log_cuts_on_bytes_at_a_line() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("l.log");
        let cap = 4096;
        // A two-byte character straddles every possible half-way point.
        let mut text = String::from("a");
        while text.len() as u64 <= cap {
            text.push_str(&"\u{e9}".repeat(40));
            text.push('\n');
        }
        while text.is_char_boundary(text.len() / 2) {
            text.insert(0, 'a');
        }
        fs::write(&p, &text).unwrap();
        append_line(&p, "next\nline \u{2026}", cap).unwrap();
        let after = fs::read_to_string(&p).unwrap();
        assert!(after.len() < text.len());
        assert!(after.starts_with('\u{e9}'));
        assert!(after.ends_with("next line \u{2026}\n"));

        let mut bytes = vec![0xff_u8; 5000];
        bytes.extend_from_slice(b"\nkept\n");
        fs::write(&p, &bytes).unwrap();
        append_line(&p, "x", cap).unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"kept\nx\n");
        #[cfg(unix)]
        assert_eq!(mode_of(&p), 0o600);
    }

    #[test]
    fn read_limited_refuses_larger_files() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("f");
        fs::write(&p, b"12345").unwrap();
        assert_eq!(read_limited(&p, 5).unwrap(), b"12345");
        let e = read_limited(&p, 4).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidData);
        assert_eq!(
            read_limited(&t.path().join("missing"), 4)
                .unwrap_err()
                .kind(),
            io::ErrorKind::NotFound
        );
    }

    #[test]
    fn mtime_is_the_file_time_in_seconds_and_none_for_a_missing_file() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("f");
        fs::write(&p, b"x").unwrap();
        let at = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_123);
        fs::File::options()
            .write(true)
            .open(&p)
            .unwrap()
            .set_modified(at)
            .unwrap();
        assert_eq!(mtime(&p), Some(1_700_000_123));
        assert_eq!(mtime(&t.path().join("missing")), None);
    }
}
