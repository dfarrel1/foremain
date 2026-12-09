//! Apply the peripheral entries (design 30.4) to this machine's harness
//! directories: user instruction files and memory files written whole when
//! the file on disk still has the last applied hash, memory indexes rebuilt
//! from the union, plugin lists merged into `settings.json`. A file that was
//! changed locally is drift and is not written; a file the state repo drops
//! stops being managed and stays where it is. The record of what was last
//! applied is `${XDG_STATE_HOME}/foremain/converge/peripheral.json`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use foremain_core::converge::{Action, Step};
use foremain_core::converge_peripheral::{self as model, Kind, Targets, Wanted};
use serde::Serialize;

use super::{Paths, Refusal, disk_hash, io_refusal, write_atomic};

/// One thing the peripheral plan does.
#[derive(Debug, Clone, Serialize)]
pub struct PeripheralStep {
    /// `instructions`, `memory`, `memory-index` or `plugins`.
    pub kind: String,
    /// The file on this machine.
    pub path: String,
    /// The path in the state repo, for whole files.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// What happens. `remove` means: no longer managed, the file stays.
    pub action: Action,
    /// For a drift, the change it holds back.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub held: Option<Action>,
    /// What a merge adds, or why an index is reported.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// The peripheral part of a converge run.
#[derive(Debug, Clone, Default, Serialize)]
pub struct PeripheralReport {
    /// Every peripheral file and what happens to it.
    pub steps: Vec<PeripheralStep>,
    /// Entries that could not be placed, and settings files not read.
    pub notes: Vec<String>,
}

impl PeripheralReport {
    /// Text for a person, appended to the converge report.
    pub fn render(&self) -> String {
        let mut o = String::new();
        if self.steps.is_empty() && self.notes.is_empty() {
            return o;
        }
        let changed = self
            .steps
            .iter()
            .filter(|s| s.action != Action::Unchanged)
            .count();
        o.push_str(&format!(
            "  peripheral (design 30.4): {} file(s), {changed} to act on\n",
            self.steps.len()
        ));
        for s in &self.steps {
            let detail = s
                .detail
                .as_ref()
                .map_or(String::new(), |d| format!(" ({d})"));
            match s.action {
                Action::Unchanged => {}
                Action::Add => o.push_str(&format!("  + {} {}{detail}\n", s.kind, s.path)),
                Action::Change => o.push_str(&format!("  ~ {} {}{detail}\n", s.kind, s.path)),
                Action::Remove => o.push_str(&format!(
                    "  - {} {}: no longer in the state repo; left as it is, no longer managed\n",
                    s.kind, s.path
                )),
                Action::Drift => o.push_str(&format!(
                    "  ! drift: {} was changed on this machine since it was applied; not overwritten\n      fix: keep yours by changing {} in the state repo, or take the repo's with `foremain converge --apply --fix-drift`\n",
                    s.path,
                    s.source.as_deref().unwrap_or("the entry")
                )),
                Action::Conflict => o.push_str(&format!(
                    "  ! conflict: {} exists and foremAIn did not write it; not touched\n      fix: make it match {} or move it aside, then re-run\n",
                    s.path,
                    s.source.as_deref().unwrap_or("the entry")
                )),
            }
        }
        for n in &self.notes {
            o.push_str(&format!("  note: {n}\n"));
        }
        o
    }
}

fn record_path(p: &Paths) -> PathBuf {
    p.state.join("converge/peripheral.json")
}

fn read_record(p: &Paths) -> Result<BTreeMap<String, String>, Refusal> {
    let path = record_path(p);
    match fs::read(&path) {
        Ok(b) => serde_json::from_slice(&b).map_err(|e| {
            crate::refusal(
                format!("{} is not readable", path.display()),
                e.to_string(),
                "move it aside and re-run; files written before are then reported as conflicts, never overwritten",
            )
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(e) => Err(io_refusal("read", &path, &e)),
    }
}

fn write_record(p: &Paths, r: &BTreeMap<String, String>) -> Result<(), Refusal> {
    let text = serde_json::to_vec_pretty(r).map_err(|e| {
        crate::refusal(
            "could not encode the peripheral record",
            e.to_string(),
            "re-run",
        )
    })?;
    write_atomic(&record_path(p), &text)
}

/// Write `data` to `path`, keeping the mode of the file it replaces.
fn write_keeping_mode(path: &Path, data: &[u8]) -> Result<(), Refusal> {
    let mode = fs::metadata(path).ok().map(|m| m.permissions());
    write_atomic(path, data)?;
    if let Some(m) = mode {
        fs::set_permissions(path, m).map_err(|e| io_refusal("set the mode of", path, &e))?;
    }
    Ok(())
}

fn kind_word(k: Kind) -> &'static str {
    match k {
        Kind::Instructions => "instructions",
        Kind::Memory => "memory",
    }
}

/// Rebuild each memory set's index from the union of local and wanted
/// files.
fn memory_indexes(w: &Wanted, apply: bool, r: &mut PeripheralReport) -> Result<(), Refusal> {
    for (dir, set) in &w.memory {
        let path = Path::new(dir).join(model::INDEX);
        let local = fs::read_to_string(&path).ok();
        let new = model::rebuild_index(local.as_deref(), set);
        let action = match &local {
            None => Action::Add,
            Some(l) if *l == new => Action::Unchanged,
            Some(_) => Action::Change,
        };
        if apply && action != Action::Unchanged {
            write_keeping_mode(&path, new.as_bytes())?;
        }
        r.steps.push(PeripheralStep {
            kind: "memory-index".into(),
            path: path.display().to_string(),
            source: None,
            action,
            held: None,
            detail: model::index_past_cap(&new).then(|| {
                "past the 200-line or 25,000-byte cap Claude Code loads; run `foremain memory budget`".into()
            }),
        });
    }
    Ok(())
}

/// Add the wanted plugins and marketplaces to each settings file.
fn plugin_settings(w: &Wanted, apply: bool, r: &mut PeripheralReport) -> Result<(), Refusal> {
    for s in &w.settings {
        let path = Path::new(s);
        let text = fs::read_to_string(path).ok();
        match model::merge_settings(text.as_deref(), &w.plugins) {
            Ok((None, _)) => r.steps.push(PeripheralStep {
                kind: "plugins".into(),
                path: s.clone(),
                source: None,
                action: Action::Unchanged,
                held: None,
                detail: None,
            }),
            Ok((Some(new), added)) => {
                if apply {
                    write_keeping_mode(path, new.as_bytes())?;
                }
                r.steps.push(PeripheralStep {
                    kind: "plugins".into(),
                    path: s.clone(),
                    source: None,
                    action: if text.is_some() {
                        Action::Change
                    } else {
                        Action::Add
                    },
                    held: None,
                    detail: Some(format!("adds {}", added.join(", "))),
                });
            }
            Err(e) => r
                .notes
                .push(format!("{s}: {e}; plugin list not applied there")),
        }
    }
    Ok(())
}

/// Plan, and with `apply` write, the peripheral entries in `files` (the
/// commit's peripheral files). `machine_file` is `machines/<machine>.yaml`.
pub fn run(
    p: &Paths,
    files: &BTreeMap<String, String>,
    machine_file: Option<&str>,
    t: &Targets,
    apply: bool,
    fix_drift: bool,
) -> Result<PeripheralReport, Refusal> {
    let want: Wanted = model::wanted(files, machine_file, t).map_err(|e| {
        crate::refusal(
            "the commit's peripheral entries are not usable",
            e,
            "fix them in the state repo with a signed commit, then re-run",
        )
    })?;
    let mut record = read_record(p)?;
    if files.is_empty() && record.is_empty() {
        return Ok(PeripheralReport::default());
    }
    let before = record.clone();
    let mut keys: Vec<&String> = want.files.keys().collect();
    keys.extend(record.keys().filter(|k| !want.files.contains_key(*k)));
    let disk: BTreeMap<String, Option<String>> = keys
        .into_iter()
        .map(|k| (k.clone(), disk_hash(Path::new(k))))
        .collect();
    let steps: Vec<Step> = model::plan(&want, &record, &disk);
    let mut report = PeripheralReport {
        notes: want.notes.clone(),
        ..PeripheralReport::default()
    };
    for s in &steps {
        let f = want.files.get(&s.entry);
        let take = s.action == Action::Drift && fix_drift;
        let effective = if take {
            s.held.as_deref().cloned().unwrap_or(Action::Unchanged)
        } else {
            s.action.clone()
        };
        if apply {
            match (&effective, f) {
                (Action::Add | Action::Change, Some(f)) => {
                    write_keeping_mode(Path::new(&s.entry), f.content.as_bytes())?;
                    record.insert(s.entry.clone(), model_hash(&f.content));
                }
                (Action::Unchanged, Some(f)) => {
                    if take {
                        write_keeping_mode(Path::new(&s.entry), f.content.as_bytes())?;
                    }
                    record.insert(s.entry.clone(), model_hash(&f.content));
                }
                (Action::Remove, _) => {
                    record.remove(&s.entry);
                }
                _ => {}
            }
        }
        report.steps.push(PeripheralStep {
            kind: f.map_or("file", |f| kind_word(f.kind)).to_owned(),
            path: s.entry.clone(),
            source: f.map(|f| f.source.clone()),
            action: s.action.clone(),
            held: s.held.as_deref().cloned(),
            detail: None,
        });
    }
    memory_indexes(&want, apply, &mut report)?;
    plugin_settings(&want, apply, &mut report)?;
    if apply && record != before {
        write_record(p, &record)?;
    }
    Ok(report)
}

fn model_hash(content: &str) -> String {
    foremain_core::converge::sha256_hex(content.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Home {
        _dir: tempfile::TempDir,
        root: PathBuf,
        paths: Paths,
        targets: Targets,
    }

    fn home() -> Home {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let h = root.display().to_string();
        Home {
            paths: Paths {
                config: root.join("cfg"),
                state: root.join("state"),
            },
            targets: Targets {
                home: h.clone(),
                claude_dirs: vec![("default".into(), format!("{h}/.claude"))],
                codex_dir: format!("{h}/.codex"),
                gemini_dir: format!("{h}/.gemini"),
            },
            root,
            _dir: dir,
        }
    }

    fn files(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    #[test]
    fn apply_writes_then_holds_local_edits_and_keeps_local_memory() {
        let h = home();
        let mem =
            h.root
                .join(".claude/projects/")
                .join(foremain_core::memory::claude_project_slug(&format!(
                    "{}/src/r",
                    h.root.display()
                )));
        let mem = mem.join("memory");
        fs::create_dir_all(&mem).unwrap();
        fs::write(mem.join("mine.md"), "local only").unwrap();
        fs::write(mem.join("MEMORY.md"), "- [Mine](mine.md) — mine\n").unwrap();
        fs::create_dir_all(h.root.join(".claude")).unwrap();
        fs::write(
            h.root.join(".claude/settings.json"),
            r#"{"enabledPlugins":{"z@m":false}}"#,
        )
        .unwrap();
        let f = files(&[
            ("instructions/user/claude-code.md", "# User v1\n"),
            ("memory/r.yaml", "target: ~/src/r\n"),
            ("memory/r/shared.md", "shared v1"),
            ("plugins/default.yaml", "plugins: [a@m]\n"),
        ]);
        // Report only: nothing written.
        let r = run(&h.paths, &f, None, &h.targets, false, false).unwrap();
        assert!(!h.root.join(".claude/CLAUDE.md").exists());
        assert!(r.render().contains("+ instructions"), "{}", r.render());
        // Apply.
        run(&h.paths, &f, None, &h.targets, true, false).unwrap();
        let user = h.root.join(".claude/CLAUDE.md");
        assert_eq!(fs::read_to_string(&user).unwrap(), "# User v1\n");
        assert_eq!(
            fs::read_to_string(mem.join("shared.md")).unwrap(),
            "shared v1"
        );
        assert_eq!(
            fs::read_to_string(mem.join("mine.md")).unwrap(),
            "local only"
        );
        assert_eq!(
            fs::read_to_string(mem.join("MEMORY.md")).unwrap(),
            "- [Mine](mine.md) — mine\n- [shared.md](shared.md)\n"
        );
        let s: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(h.root.join(".claude/settings.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(s["enabledPlugins"]["a@m"], true);
        assert_eq!(s["enabledPlugins"]["z@m"], false);
        // A local edit, then a new version in the repo: held as drift.
        fs::write(&user, "# User, edited here\n").unwrap();
        let f2 = files(&[
            ("instructions/user/claude-code.md", "# User v2\n"),
            ("memory/r.yaml", "target: ~/src/r\n"),
            ("memory/r/shared.md", "shared v2"),
        ]);
        let r = run(&h.paths, &f2, None, &h.targets, true, false).unwrap();
        assert_eq!(fs::read_to_string(&user).unwrap(), "# User, edited here\n");
        assert_eq!(
            fs::read_to_string(mem.join("shared.md")).unwrap(),
            "shared v2"
        );
        assert!(r.render().contains("! drift"), "{}", r.render());
        // --fix-drift takes the repo's.
        run(&h.paths, &f2, None, &h.targets, true, true).unwrap();
        assert_eq!(fs::read_to_string(&user).unwrap(), "# User v2\n");
        // Dropped from the repo: forgotten, the file stays.
        let r = run(&h.paths, &BTreeMap::new(), None, &h.targets, true, false).unwrap();
        assert!(user.exists() && mem.join("shared.md").exists());
        assert!(r.render().contains("no longer managed"), "{}", r.render());
        let rec = read_record(&h.paths).unwrap();
        assert!(rec.is_empty(), "{rec:?}");
    }

    #[test]
    fn a_file_foremain_did_not_write_is_a_conflict_and_untouched() {
        let h = home();
        fs::create_dir_all(h.root.join(".codex")).unwrap();
        fs::write(h.root.join(".codex/AGENTS.md"), "theirs\n").unwrap();
        let f = files(&[("instructions/user/codex.md", "ours\n")]);
        let r = run(&h.paths, &f, None, &h.targets, true, false).unwrap();
        assert_eq!(r.steps[0].action, Action::Conflict);
        assert_eq!(
            fs::read_to_string(h.root.join(".codex/AGENTS.md")).unwrap(),
            "theirs\n"
        );
    }

    #[test]
    fn unreadable_settings_are_a_note_not_a_failure() {
        let h = home();
        fs::create_dir_all(h.root.join(".claude")).unwrap();
        fs::write(h.root.join(".claude/settings.json"), "{ not json").unwrap();
        let f = files(&[("plugins/default.yaml", "plugins: [a@m]\n")]);
        let r = run(&h.paths, &f, None, &h.targets, true, false).unwrap();
        assert!(r.notes[0].contains("not JSON"), "{:?}", r.notes);
        assert_eq!(
            fs::read_to_string(h.root.join(".claude/settings.json")).unwrap(),
            "{ not json"
        );
    }
}
