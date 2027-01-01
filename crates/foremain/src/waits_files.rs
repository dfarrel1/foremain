//! Waits read from files by configuration (54.2): a folder of files laid out
//! for a look, and a queue of work kept as a list.
//!
//! Nothing here knows whose files they are. A source that cannot be read is
//! named with why, so its waits neither end nor count as none.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use foremain_core::time::parse_utc_seconds;
use foremain_workgraph::waits::config::{Config, Looks, Queue};
use foremain_workgraph::waits::{Finished, Node, States};

/// Add what the configured folders and lists hold to `s`. Returns the names
/// of the sources that were read, and what could not be read.
pub fn read(home: &Path, c: &Config, now: i64, s: &mut States) -> (BTreeSet<String>, Vec<String>) {
    let mut done = BTreeSet::new();
    let mut unread = Vec::new();
    let mut note = |name: &str, r: Result<(), String>| match r {
        Ok(()) => {
            done.insert(name.to_owned());
        }
        Err(e) => unread.push(format!("{name}: {e}")),
    };
    for l in &c.looks {
        note(&l.name, looks(home, l, now).map(|f| s.finished.extend(f)));
    }
    for q in &c.queues {
        note(&q.name, queue(home, q).map(|n| s.nodes.extend(n)));
    }
    (done, unread)
}

/// Each file of the folder as a result; one named in the list of those
/// looked at has its look. One dated ahead of `now` and a link that leads
/// nowhere have no time.
fn looks(home: &Path, l: &Looks, now: i64) -> Result<Vec<Finished>, String> {
    let list = path(home, &l.looked);
    let (text, at) = (text(&list)?, changed(&list)?);
    let mut files = entries(&path(home, &l.folder))?;
    files.retain(|(_, p)| !p.is_dir());
    let names = seen(&text, at, &files.iter().map(|(n, _)| n.as_str()).collect());
    let mut out = Vec::new();
    for (name, p) in files {
        let at = match changed(&p) {
            Ok(at) => Some(at).filter(|at| *at <= now),
            Err(e) => match std::fs::symlink_metadata(&p) {
                Ok(m) if m.is_symlink() => None,
                // It went while the folder was read.
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                _ => return Err(e),
            },
        };
        out.push(Finished {
            looked: names.get(&name).copied(),
            at,
            name,
            source: l.name.clone(),
            by: l.by.clone(),
        });
    }
    Ok(out)
}

/// The names looked at, each with the time of the look: a UTC time after a
/// tab, else the time the list itself was last changed. A line that is one
/// of `files` as it stands, whole or before its last tab, is that name;
/// only another is trimmed, or left out as a comment.
fn seen(text: &str, changed: i64, files: &BTreeSet<&str>) -> BTreeMap<String, i64> {
    let time = |t: &str| parse_utc_seconds(t.trim()).unwrap_or(changed);
    let mut out = BTreeMap::new();
    for raw in text.lines() {
        let before_tab = raw.rsplit_once('\t').filter(|(n, _)| files.contains(n));
        let (name, at) = if files.contains(raw) {
            (raw, changed)
        } else if let Some((n, t)) = before_tab {
            (n, time(t))
        } else if let Some(l) = lines(raw).next() {
            match l.split_once('\t') {
                Some((n, t)) => (n.trim(), time(t)),
                None => (l, changed),
            }
        } else {
            continue;
        };
        let latest = out.entry(name.to_owned()).or_insert(at);
        *latest = at.max(*latest);
    }
    out
}

/// Each entry of the list without a result as work that nobody started.
fn queue(home: &Path, q: &Queue) -> Result<Vec<Node>, String> {
    let list = text(&path(home, &q.list))?;
    let results = entries(&path(home, &q.results))?;
    let has = |name: &str| {
        results.iter().any(|(r, _)| {
            r.strip_prefix(name)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
        })
    };
    let names: BTreeSet<&str> = lines(&list)
        .filter_map(|l| l.split_whitespace().next())
        .collect();
    Ok(names
        .into_iter()
        .filter(|n| !has(n))
        .map(|n| Node {
            id: n.to_owned(),
            program: q.name.clone(),
            owner: None,
            after: Vec::new(),
            free: true,
            // The list does not say; the record keeps when it was first seen.
            since: None,
            deadline: None,
        })
        .collect())
}

/// The lines that carry something: no empty ones, no `#` comments.
fn lines(text: &str) -> impl Iterator<Item = &str> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
}

/// The entries of a folder by name, hidden ones left out.
fn entries(dir: &Path) -> Result<Vec<(String, PathBuf)>, String> {
    let err = |e: std::io::Error| format!("{}: {e}", dir.display());
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).map_err(err)? {
        let e = e.map_err(err)?;
        let name = e.file_name().to_string_lossy().into_owned();
        if !name.starts_with('.') {
            out.push((name, e.path()));
        }
    }
    out.sort();
    Ok(out)
}

fn text(p: &Path) -> Result<String, String> {
    std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))
}

/// When a file was last changed, Unix seconds.
fn changed(p: &Path) -> Result<i64, String> {
    let t = std::fs::metadata(p)
        .and_then(|m| m.modified())
        .map_err(|e| format!("{}: {e}", p.display()))?;
    Ok(t.duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_secs()).ok())
        .unwrap_or(0))
}

/// `p`, with a leading `~/` in the home folder.
fn path(home: &Path, p: &str) -> PathBuf {
    p.strip_prefix("~/")
        .map_or_else(|| PathBuf::from(p), |rest| home.join(rest))
}

#[cfg(test)]
mod tests {
    use super::*;
    use foremain_workgraph::waits::{Kind, waits};
    use std::fs;
    use std::time::{Duration, SystemTime};

    const NOW: i64 = 1_800_000_000;

    fn put(p: &Path, text: &str, at: i64) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
        let at = SystemTime::UNIX_EPOCH + Duration::from_secs(at.unsigned_abs());
        let f = fs::File::options().write(true).open(p).unwrap();
        f.set_modified(at).unwrap();
    }

    fn config() -> Config {
        serde_json::from_str(
            r#"{"looks":[{"name":"drawings","folder":"~/out","looked":"~/looked.txt"}],
                "queues":[{"name":"orders","list":"~/list.txt","results":"~/done"}]}"#,
        )
        .unwrap()
    }

    #[test]
    fn a_file_waits_for_a_look_until_it_is_named_and_again_when_made_anew() {
        let t = tempfile::tempdir().unwrap();
        let home = t.path();
        for (name, at) in [
            ("a.png", 900),
            ("b.png", 900),
            ("c.png", 100),
            (".tmp", 900),
        ] {
            put(&home.join("out").join(name), "", NOW - at);
        }
        let look = "# seen\nb.png\nc.png\t1999-01-01T00:00:00Z\n";
        put(&home.join("looked.txt"), look, NOW - 500);
        let mut s = States::default();
        let (done, unread) = read(home, &config(), NOW, &mut s);
        assert!(done.contains("drawings"));
        assert_eq!(unread.len(), 1, "{unread:?}");
        let w = waits(&s, NOW);
        let who: Vec<(&str, bool)> = w
            .iter()
            .map(|w| (w.who.as_str(), w.overdue.is_some()))
            .collect();
        assert_eq!(who, [("a.png", true), ("c.png", false)]);
        assert!(w.iter().all(|w| w.kind == Kind::Look));

        put(&home.join("out/b.png"), "", NOW - 60);
        let mut s = States::default();
        read(home, &config(), NOW, &mut s);
        assert_eq!(waits(&s, NOW).len(), 3);
    }

    #[test]
    fn an_entry_of_a_list_waits_for_its_start_until_it_has_a_result() {
        let t = tempfile::tempdir().unwrap();
        let home = t.path();
        let list = "# order\none a red hat\ntwo\n\nthree\ntwo\n";
        put(&home.join("list.txt"), list, NOW);
        put(&home.join("done/one.png"), "", NOW);
        put(&home.join("done/twofold"), "", NOW);
        fs::create_dir_all(home.join("done/three")).unwrap();
        let mut s = States::default();
        let (done, _) = read(home, &config(), NOW, &mut s);
        assert!(done.contains("orders"));
        let w = waits(&s, NOW);
        assert_eq!(w.len(), 1, "{w:?}");
        assert_eq!(
            (w[0].key.as_str(), w[0].kind),
            ("start:orders/two", Kind::Start)
        );
    }

    #[test]
    fn a_missing_file_is_named_and_not_taken_for_an_empty_one() {
        let t = tempfile::tempdir().unwrap();
        let mut s = States::default();
        let (done, unread) = read(t.path(), &config(), NOW, &mut s);
        assert!(done.is_empty());
        assert!(unread[0].starts_with("drawings: "), "{unread:?}");
        assert!(unread[1].starts_with("orders: "), "{unread:?}");
    }

    /// The files of `drawings` that wait at `NOW`.
    fn waiting(home: &Path) -> Vec<(String, Option<i64>)> {
        let mut s = States::default();
        let (done, unread) = read(home, &config(), NOW, &mut s);
        assert!(done.contains("drawings"), "{unread:?}");
        let w = waits(&s, NOW).into_iter();
        w.map(|w| (w.who, w.since)).collect()
    }

    #[test]
    fn a_name_is_matched_as_it_stands_before_it_is_taken_for_a_comment() {
        let t = tempfile::tempdir().unwrap();
        let home = t.path();
        let names = ["#1.png", " b.png ", "c\td.png", "#2.png", "e.png"];
        for name in names {
            put(&home.join("out").join(name), "", NOW - 900);
        }
        let look = "#1.png\n b.png \nc\td.png\n#2.png\t2027-01-15T08:00:00Z\n  e.png  \n# end\n";
        put(&home.join("looked.txt"), look, NOW - 500);
        assert_eq!(waiting(home), []);
    }

    #[test]
    fn a_file_without_a_usable_time_waits_from_now_until_any_look() {
        let t = tempfile::tempdir().unwrap();
        let home = t.path();
        put(&home.join("out/ahead.png"), "", NOW + 9000);
        std::os::unix::fs::symlink("nowhere", home.join("out/link.png")).unwrap();
        put(&home.join("looked.txt"), "", NOW - 500);
        let both = ["ahead.png", "link.png"].map(|n| (n.to_owned(), None));
        assert_eq!(waiting(home), both);
        put(&home.join("looked.txt"), "ahead.png\nlink.png\n", NOW - 500);
        assert_eq!(waiting(home), []);
    }
}
