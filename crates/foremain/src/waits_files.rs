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
pub fn read(home: &Path, c: &Config, s: &mut States) -> (BTreeSet<String>, Vec<String>) {
    let mut done = BTreeSet::new();
    let mut unread = Vec::new();
    let mut note = |name: &str, r: Result<(), String>| match r {
        Ok(()) => {
            done.insert(name.to_owned());
        }
        Err(e) => unread.push(format!("{name}: {e}")),
    };
    for l in &c.looks {
        note(&l.name, looks(home, l).map(|f| s.finished.extend(f)));
    }
    for q in &c.queues {
        note(&q.name, queue(home, q).map(|n| s.nodes.extend(n)));
    }
    (done, unread)
}

/// Each file of the folder as a result; one named in the list of those
/// looked at has its look.
fn looks(home: &Path, l: &Looks) -> Result<Vec<Finished>, String> {
    let list = path(home, &l.looked);
    let names = seen(&text(&list)?, changed(&list)?);
    let mut out = Vec::new();
    for (name, p) in entries(&path(home, &l.folder))? {
        if p.is_dir() {
            continue;
        }
        out.push(Finished {
            looked: names.get(&name).copied(),
            at: changed(&p)?,
            name,
            source: l.name.clone(),
            by: l.by.clone(),
        });
    }
    Ok(out)
}

/// The names looked at, each with the time of the look: a UTC time after a
/// tab, else the time the list itself was last changed.
fn seen(text: &str, changed: i64) -> BTreeMap<String, i64> {
    let mut out = BTreeMap::new();
    for l in lines(text) {
        let (name, at) = match l.split_once('\t') {
            Some((n, t)) => (n.trim(), parse_utc_seconds(t.trim()).unwrap_or(changed)),
            None => (l, changed),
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
        let (done, unread) = read(home, &config(), &mut s);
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
        read(home, &config(), &mut s);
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
        let (done, _) = read(home, &config(), &mut s);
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
        let (done, unread) = read(t.path(), &config(), &mut s);
        assert!(done.is_empty());
        assert!(unread[0].starts_with("drawings: "), "{unread:?}");
        assert!(unread[1].starts_with("orders: "), "{unread:?}");
    }
}
