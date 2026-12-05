//! `foremain asks list|answer|dismiss|raise` and the `asks.deliver` hook
//! handler (design 8.1, 9, 10).
//!
//! foremAIn's asks live one per file in `${XDG_STATE_HOME}/foremain/asks/`.
//! lens's asks (`~/.claude/lens/asks/`) are listed and can be answered here;
//! an answer to a lens ask is written back in lens's format, and lens
//! delivers it as it always has, so no ask is delivered twice.

use std::fs;
use std::path::{Path, PathBuf};

use foremain_core::ask::{self, Ask, AskStatus, Format, Raise};

use crate::hook::state;

/// One ask with where it was read from.
#[derive(Debug, Clone)]
pub struct Loaded {
    /// The ask.
    pub ask: Ask,
    /// Its file.
    pub path: PathBuf,
    /// Its format.
    pub format: Format,
    /// The file's text as read (for writing a lens ask back).
    pub original: String,
}

/// Read every `*.json` in `dir`, one file at a time; a file that does not
/// parse is skipped and reported in `skipped`.
pub fn load_dir(dir: &Path, skipped: &mut Vec<String>) -> Vec<Loaded> {
    let mut out = Vec::new();
    let Ok(rd) = fs::read_dir(dir) else {
        return out;
    };
    let mut files: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    files.sort();
    for p in files {
        let Ok(text) = fs::read_to_string(&p) else {
            continue;
        };
        match ask::parse(&text) {
            Ok((a, format)) if ask::valid_id(&a.id) => out.push(Loaded {
                ask: a,
                path: p,
                format,
                original: text,
            }),
            Ok((a, _)) => skipped.push(format!(
                "{}: id '{}' is not a safe file name",
                p.display(),
                a.id
            )),
            Err(e) => skipped.push(format!("{}: {e}", p.display())),
        }
    }
    out
}

/// foremAIn's asks and lens's, foremAIn's first.
pub fn load_all(asks_dir: &Path, lens_dir: &Path, skipped: &mut Vec<String>) -> Vec<Loaded> {
    let mut v = load_dir(asks_dir, skipped);
    v.extend(load_dir(lens_dir, skipped));
    v
}

/// Write an ask back in the format it was read from.
pub fn save(l: &Loaded, now: i64) -> Result<(), String> {
    let text = match l.format {
        Format::V1 => {
            let mut t = serde_json::to_string_pretty(&l.ask).map_err(|e| e.to_string())?;
            t.push('\n');
            t
        }
        Format::Lens => ask::write_back_lens(&l.original, &l.ask, now * 1000)?,
    };
    state::write_private(&l.path, text.as_bytes())
        .map_err(|e| format!("write {}: {e}", l.path.display()))
}

/// Remove asks [`ask::prunable`] says are done with (foremAIn's own only;
/// lens prunes its own). Returns how many were removed.
pub fn prune(asks_dir: &Path, now: i64) -> usize {
    let mut skipped = Vec::new();
    let mut n = 0;
    for l in load_dir(asks_dir, &mut skipped) {
        if ask::prunable(&l.ask, now) && fs::remove_file(&l.path).is_ok() {
            let _ = fs::remove_file(claim_path(asks_dir, &l.ask.id));
            n += 1;
        }
    }
    n
}

/// Find one ask by id or unique id prefix.
pub fn find<'a>(all: &'a mut [Loaded], id: &str) -> Result<&'a mut Loaded, String> {
    let exact = all.iter().position(|l| l.ask.id == id);
    let idx = if let Some(i) = exact {
        i
    } else {
        let hits: Vec<usize> = all
            .iter()
            .enumerate()
            .filter(|(_, l)| l.ask.id.starts_with(id))
            .map(|(i, _)| i)
            .collect();
        match hits[..] {
            [i] => i,
            [] => {
                return Err(format!(
                    "no ask with id '{id}'\nfix: foremain asks list shows the ids"
                ));
            }
            _ => {
                return Err(format!(
                    "'{id}' matches {} asks\nfix: give more of the id (foremain asks list)",
                    hits.len()
                ));
            }
        }
    };
    Ok(&mut all[idx])
}

/// Raise an ask: write it, and mark the same session's older open ask
/// replaced. Returns the new ask.
pub fn raise(asks_dir: &Path, r: &Raise, now_ms: i64) -> Result<Ask, String> {
    let mut a = ask::raise(r, now_ms)?;
    // Two asks in the same millisecond from one session get distinct ids.
    let mut n = 1;
    while asks_dir.join(format!("{}.json", a.id)).exists() {
        a.id = format!("{}-{n}", ask::new_id(now_ms, &r.session_id));
        n += 1;
    }
    let now = now_ms.div_euclid(1000);
    let mut skipped = Vec::new();
    let existing = load_dir(asks_dir, &mut skipped);
    let olds: Vec<Ask> = ask::superseded(
        &existing.iter().map(|l| l.ask.clone()).collect::<Vec<_>>(),
        &a,
    )
    .into_iter()
    .cloned()
    .collect();
    let mut text = serde_json::to_string_pretty(&a).map_err(|e| e.to_string())?;
    text.push('\n');
    state::write_private(&asks_dir.join(format!("{}.json", a.id)), text.as_bytes())
        .map_err(|e| format!("write the ask: {e}"))?;
    for old in olds {
        if let Some(l) = existing.iter().find(|l| l.ask.id == old.id) {
            let mut l = l.clone();
            ask::supersede(&mut l.ask, &a.id, now);
            save(&l, now)?;
        }
    }
    prune(asks_dir, now);
    Ok(a)
}

fn claim_path(asks_dir: &Path, id: &str) -> PathBuf {
    asks_dir.join(format!(".{id}.delivered"))
}

/// The `asks.deliver` handler: the answers waiting for this session, as
/// context text, each claimed exactly once. The claim is an exclusive file
/// create, so two hooks of the same session racing cannot both deliver.
pub fn deliver(
    asks_dir: &Path,
    harness: &str,
    session_id: &str,
    now: i64,
) -> Result<Option<String>, String> {
    if session_id.is_empty() || !asks_dir.is_dir() {
        return Ok(None);
    }
    let mut skipped = Vec::new();
    let mut due = Vec::new();
    for mut l in load_dir(asks_dir, &mut skipped) {
        if l.format != Format::V1 || !ask::due_for(&l.ask, harness, session_id) {
            continue;
        }
        let claim = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(claim_path(asks_dir, &l.ask.id));
        match claim {
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("claim ask {}: {e}", l.ask.id)),
        }
        ask::mark_delivered(&mut l.ask, now);
        save(&l, now)?;
        due.push(l.ask);
    }
    if due.is_empty() {
        return Ok(None);
    }
    due.sort_by(|a, b| a.raised_at.cmp(&b.raised_at));
    Ok(Some(ask::delivery_text(&due.iter().collect::<Vec<_>>())))
}

/// One line per ask for `asks list`.
pub fn list_line(a: &Ask, now: i64) -> String {
    use foremain_core::session_view::{ago, clip, one_line};
    let raised = foremain_core::time::Timestamp::parse(&a.raised_at).map_or(0, |t| t.unix);
    let mut s = format!(
        "{:<10} {}  {}  ({} · {} · {} · {} ago)",
        a.status.word(),
        a.id,
        clip(&one_line(&a.title), 90),
        if a.session.is_empty() {
            clip(&a.session_id, 8)
        } else {
            &a.session
        },
        if a.harness.is_empty() {
            "?"
        } else {
            &a.harness
        },
        if a.machine.is_empty() {
            "?"
        } else {
            &a.machine
        },
        ago(now, raised)
    );
    if a.status == AskStatus::Open {
        for (i, o) in a.options.iter().enumerate() {
            s.push_str(&format!(
                "\n             {}. {}{}",
                i + 1,
                o.name,
                if o.recommended { "  (recommended)" } else { "" }
            ));
        }
        if !a.why.is_empty() {
            s.push_str(&format!(
                "\n             why: {}",
                clip(&one_line(&a.why), 200)
            ));
        }
    } else if let Some(ans) = &a.answer {
        s.push_str(&format!(
            "\n             answer: {}{}",
            clip(&one_line(ans), 200),
            if a.delivered { "  (delivered)" } else { "" }
        ));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(sid: &str) -> Raise {
        Raise {
            harness: "codex".into(),
            session_id: sid.into(),
            title: "Proceed?".into(),
            options: vec!["yes".into(), "no".into()],
            ..Raise::default()
        }
    }

    #[test]
    #[allow(clippy::many_single_char_names)]
    fn raise_answer_deliver_exactly_once_and_prune() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("asks");
        let lens = t.path().join("lens");
        let a = raise(&dir, &r("s-1"), 1_800_000_000_000).unwrap();
        assert_eq!(
            deliver(&dir, "codex", "s-1", 1_800_000_001).unwrap(),
            None,
            "open: nothing to deliver"
        );
        let mut skipped = vec![];
        let mut all = load_all(&dir, &lens, &mut skipped);
        let l = find(&mut all, &a.id[..6]).unwrap();
        ask::answer(&mut l.ask, "1", "terminal", 1_800_000_002).unwrap();
        save(l, 1_800_000_002).unwrap();
        let text = deliver(&dir, "codex", "s-1", 1_800_000_003)
            .unwrap()
            .unwrap();
        assert!(text.contains("answered \"yes\""));
        assert_eq!(
            deliver(&dir, "codex", "s-1", 1_800_000_004).unwrap(),
            None,
            "exactly once"
        );
        // A second ask from the same session replaces the first only while open.
        let b = raise(&dir, &r("s-1"), 1_800_000_010_000).unwrap();
        let c = raise(&dir, &r("s-1"), 1_800_000_020_000).unwrap();
        let all = load_all(&dir, &lens, &mut skipped);
        let get = |id: &str| all.iter().find(|l| l.ask.id == id).unwrap().ask.clone();
        assert_eq!(get(&b.id).status, AskStatus::Dismissed);
        assert_eq!(get(&c.id).status, AskStatus::Open);
        assert_eq!(
            get(&a.id).status,
            AskStatus::Answered,
            "an answered ask is not replaced"
        );
        assert_eq!(
            deliver(&dir, "codex", "s-1", 1_800_000_021).unwrap(),
            None,
            "replaced ask is not delivered"
        );
        assert_eq!(
            prune(&dir, 1_800_000_003 + ask::RESOLVED_RETENTION_SECS + 60),
            2
        );
    }

    #[test]
    fn bad_file_does_not_hide_others() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("asks");
        raise(&dir, &r("s-1"), 1000).unwrap();
        raise(&dir, &r("s-2"), 2000).unwrap();
        fs::write(dir.join("broken.json"), "{").unwrap();
        let mut skipped = vec![];
        assert_eq!(load_dir(&dir, &mut skipped).len(), 2);
        assert_eq!(skipped.len(), 1);
    }
}
