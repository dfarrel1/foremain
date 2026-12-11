//! Skills for harnesses other than Claude Code (design 4.2, 8.3): `adapter
//! install <harness>` writes the skills embedded in this binary (the
//! repository's `skills/` at build time, so a tagged build writes that tag's
//! skills) into the harness's user skills directory; `uninstall` removes
//! exactly them; `status` says whether they are current.
//!
//! | Harness | Directory |
//! |---|---|
//! | Antigravity | `~/.gemini/config/skills/` (agy's global customization root) |
//! | Codex CLI, Gemini CLI, pi | `~/.agents/skills/` (the Agent Skills location all three read) |
//! | T3 Code (its Claude instances) | `skills/` in the plugin directory `adapter install t3code` writes |
//!
//! Claude Code loads `skills/` in place through its plugin and needs no copy.
//! Each skill foremAIn writes carries a [`STAMP`] file; a skill directory
//! without one is the person's and is never changed. A symbolic link named
//! like a skill and pointing at some `skills/<name>` directory (a link into a
//! foremAIn checkout, made by hand) is replaced by a managed copy.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use foremain_adapters::{Harness, HarnessExt as _};

include!(concat!(env!("OUT_DIR"), "/skills_embedded.rs"));

/// The file that marks a skill directory as foremAIn's.
pub const STAMP: &str = ".foremain-skill";

/// The skills directory foremAIn writes for `harness`, under `home`; `None`
/// for harnesses that get no copy. A harness's directory is
/// [`Harness::skills_dir`]; T3 Code is a host, not a harness, and gets the
/// plugin directory its Claude instances load.
pub fn target(harness: &str, home: &Path) -> Option<PathBuf> {
    if harness == "t3code" {
        return t3code_plugin_dir(home).map(|d| d.join("skills"));
    }
    Harness::parse(harness)?.skills_dir(home)
}

/// The plugin directory `adapter install t3code` writes for T3 Code's
/// Claude instances: `${XDG_DATA_HOME:-<home>/.local/share}/foremain/t3code-plugin`.
pub fn t3code_plugin_dir(home: &Path) -> Option<PathBuf> {
    crate::shim::data_dir(
        std::env::var("XDG_DATA_HOME").ok().as_deref(),
        home.to_str(),
    )
    .map(|d| d.join("t3code-plugin"))
}

/// Skill name → (relative path within the skill → contents).
type Tree = BTreeMap<String, BTreeMap<String, String>>;

/// The embedded skills, grouped by skill.
pub fn embedded() -> Tree {
    tree(SKILL_FILES)
}

fn tree(files: &[(&str, &str)]) -> Tree {
    let mut t: Tree = BTreeMap::new();
    for (rel, text) in files {
        if let Some((name, rest)) = rel.split_once('/') {
            t.entry(name.to_owned())
                .or_default()
                .insert(rest.to_owned(), (*text).to_owned());
        }
    }
    t
}

/// The stamp text for a skill: the build's version and a fingerprint of the
/// skill's files.
fn stamp_for(files: &BTreeMap<String, String>) -> String {
    let mut all = String::new();
    for (p, t) in files {
        all.push_str(p);
        all.push('\0');
        all.push_str(t);
        all.push('\0');
    }
    format!(
        "managed by foremain {}; content {}\nforemain adapter uninstall removes this directory; edits here are replaced on the next install.\n",
        env!("CARGO_PKG_VERSION"),
        foremain_core::coldstart::marker_key(&all)
    )
}

/// What one skill needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Absent: write it.
    Add(String),
    /// foremAIn's copy, out of date: rewrite it.
    Update(String),
    /// A link into some `skills/<name>` directory: replace it with a copy.
    ReplaceLink(String, PathBuf),
    /// foremAIn's copy of a skill this build no longer has: remove it.
    RemoveStale(String),
    /// foremAIn's copy (uninstall): remove it.
    Remove(String),
    /// Already current.
    Current(String),
    /// Not foremAIn's: left alone.
    Foreign(String),
}

fn is_ours(dir: &Path) -> bool {
    dir.join(STAMP).is_file() && !dir.is_symlink()
}

fn links_to_a_skills_dir(link: &Path, name: &str) -> Option<PathBuf> {
    let t = std::fs::read_link(link).ok()?;
    let tail = Path::new("skills").join(name);
    t.ends_with(&tail).then_some(t)
}

/// The files of a managed skill directory, relative to it, without the stamp.
fn read_tree(dir: &Path) -> BTreeMap<String, String> {
    fn walk(base: &Path, d: &Path, out: &mut BTreeMap<String, String>) {
        let Ok(rd) = std::fs::read_dir(d) else { return };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(base, &p, out);
            } else if let Ok(t) = std::fs::read_to_string(&p) {
                let rel = p
                    .strip_prefix(base)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                if rel != STAMP {
                    out.insert(rel, t);
                }
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

/// The steps `install` (or `uninstall`) takes in `dest` for `want`.
pub fn plan(dest: &Path, want: &Tree, install: bool) -> Vec<Step> {
    let mut steps = Vec::new();
    let mut names: BTreeSet<String> = want.keys().cloned().collect();
    if let Ok(rd) = std::fs::read_dir(dest) {
        for e in rd.flatten() {
            if is_ours(&e.path()) {
                names.insert(e.file_name().to_string_lossy().into_owned());
            }
        }
    }
    for name in names {
        let p = dest.join(&name);
        let wanted = want.get(&name);
        let step = if !install {
            if is_ours(&p) {
                Step::Remove(name)
            } else {
                continue;
            }
        } else if let Some(files) = wanted {
            if p.is_symlink() {
                match links_to_a_skills_dir(&p, &name) {
                    Some(t) => Step::ReplaceLink(name, t),
                    None => Step::Foreign(name),
                }
            } else if !p.exists() {
                Step::Add(name)
            } else if !is_ours(&p) {
                Step::Foreign(name)
            } else if read_tree(&p) == *files
                && std::fs::read_to_string(p.join(STAMP)).ok() == Some(stamp_for(files))
            {
                Step::Current(name)
            } else {
                Step::Update(name)
            }
        } else {
            Step::RemoveStale(name)
        };
        steps.push(step);
    }
    steps
}

fn write_skill(dir: &Path, files: &BTreeMap<String, String>) -> std::io::Result<()> {
    if dir.exists() || dir.is_symlink() {
        if dir.is_symlink() {
            std::fs::remove_file(dir)?;
        } else {
            std::fs::remove_dir_all(dir)?;
        }
    }
    for (rel, text) in files {
        let p = dir.join(rel);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&p, text)?;
    }
    std::fs::write(dir.join(STAMP), stamp_for(files))
}

/// Carry out `steps` in `dest`.
pub fn apply(dest: &Path, want: &Tree, steps: &[Step]) -> std::io::Result<()> {
    for s in steps {
        match s {
            Step::Add(n) | Step::Update(n) | Step::ReplaceLink(n, _) => {
                std::fs::create_dir_all(dest)?;
                write_skill(&dest.join(n), &want[n])?;
            }
            Step::RemoveStale(n) | Step::Remove(n) => std::fs::remove_dir_all(dest.join(n))?,
            Step::Current(_) | Step::Foreign(_) => {}
        }
    }
    Ok(())
}

fn describe(dest: &Path, steps: &[Step]) -> Vec<String> {
    let mut out = Vec::new();
    for s in steps {
        let line = match s {
            Step::Add(n) => format!("add {n}"),
            Step::Update(n) => format!("update {n}"),
            Step::ReplaceLink(n, t) => {
                format!("replace {n} (a link to {}) with a copy", t.display())
            }
            Step::RemoveStale(n) => format!("remove {n} (no longer in foremAIn)"),
            Step::Remove(n) => format!("remove {n}"),
            Step::Current(_) => continue,
            Step::Foreign(n) => format!(
                "keep {n}: {} is not foremAIn's (no {STAMP}); move it away to let install write it",
                dest.join(n).display()
            ),
        };
        out.push(line);
    }
    out
}

/// Whether `steps` change anything.
fn changes(steps: &[Step]) -> bool {
    steps
        .iter()
        .any(|s| !matches!(s, Step::Current(_) | Step::Foreign(_)))
}

/// `adapter install|uninstall|status <harness>`'s skills part. Prints what
/// it would do or did; returns success unless it failed (or, for `status`,
/// the skills are not current).
pub fn run(harness: &str, verb: &str, apply_it: bool) -> ExitCode {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        println!("skills: HOME is unset, so the skills directory is unknown");
        return ExitCode::from(1);
    };
    let Some(dest) = target(harness, &home) else {
        return ExitCode::SUCCESS;
    };
    let want = embedded();
    let install = verb != "uninstall";
    let steps = plan(&dest, &want, install);
    let lines = describe(&dest, &steps);
    let current = steps
        .iter()
        .filter(|s| matches!(s, Step::Current(_)))
        .count();
    if verb == "status" {
        let ok = !changes(&steps) && current == want.len();
        println!(
            "{}: {current} of {} foremAIn skills current{}",
            dest.display(),
            want.len(),
            if lines.is_empty() {
                String::new()
            } else {
                format!(" ({})", lines.join("; "))
            }
        );
        return if ok {
            ExitCode::SUCCESS
        } else {
            ExitCode::from(1)
        };
    }
    if !changes(&steps) {
        // Nothing to do and nothing to say: stay quiet, so the wiring's own
        // "nothing to change" is the whole answer.
        if !lines.is_empty() {
            println!(
                "{}: skills unchanged ({})",
                dest.display(),
                lines.join("; ")
            );
        }
        return ExitCode::SUCCESS;
    }
    println!("{}:", dest.display());
    for l in &lines {
        println!("  {l}");
    }
    if !apply_it {
        return ExitCode::SUCCESS;
    }
    match apply(&dest, &want, &steps) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!(
                "foremain adapter {verb}: could not write the skills in {}\nwhy: {e}\nfix: check the directory's permissions, then re-run",
                dest.display()
            );
            ExitCode::from(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn want() -> Tree {
        tree(&[
            ("a/SKILL.md", "---\nname: a\n---\nA\n"),
            ("a/references/x.md", "x"),
            ("b/SKILL.md", "---\nname: b\n---\nB\n"),
        ])
    }

    #[test]
    fn embedded_skills_have_a_skill_md_each() {
        let t = embedded();
        assert!(t.len() >= 10, "{} skills embedded", t.len());
        for (name, files) in &t {
            let md = files
                .get("SKILL.md")
                .unwrap_or_else(|| panic!("{name}: no SKILL.md"));
            assert!(
                md.contains(&format!("name: {name}")),
                "{name}: front matter name"
            );
        }
    }

    #[test]
    fn install_update_foreign_link_stale_and_uninstall() {
        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("skills");
        let w = want();

        // Fresh: everything added; then current.
        let s = plan(&dest, &w, true);
        assert_eq!(s, vec![Step::Add("a".into()), Step::Add("b".into())]);
        apply(&dest, &w, &s).unwrap();
        assert!(dest.join("a/references/x.md").is_file());
        assert!(dest.join("a").join(STAMP).is_file());
        assert!(
            plan(&dest, &w, true)
                .iter()
                .all(|s| matches!(s, Step::Current(_)))
        );

        // An edit in a managed copy is put back; an extra file goes.
        std::fs::write(dest.join("a/SKILL.md"), "edited").unwrap();
        std::fs::write(dest.join("a/extra.md"), "x").unwrap();
        let s = plan(&dest, &w, true);
        assert_eq!(s[0], Step::Update("a".into()));
        apply(&dest, &w, &s).unwrap();
        assert!(!dest.join("a/extra.md").exists());
        assert_eq!(
            std::fs::read_to_string(dest.join("a/SKILL.md")).unwrap(),
            w["a"]["SKILL.md"]
        );

        // The person's own skill of the same name is never touched.
        std::fs::remove_dir_all(dest.join("b")).unwrap();
        std::fs::create_dir_all(dest.join("b")).unwrap();
        std::fs::write(dest.join("b/SKILL.md"), "mine").unwrap();
        let s = plan(&dest, &w, true);
        assert!(s.contains(&Step::Foreign("b".into())));
        apply(&dest, &w, &s).unwrap();
        assert_eq!(
            std::fs::read_to_string(dest.join("b/SKILL.md")).unwrap(),
            "mine"
        );

        // A managed skill this build no longer has is removed on install.
        let fewer = tree(&[
            ("a/SKILL.md", "---\nname: a\n---\nA\n"),
            ("a/references/x.md", "x"),
        ]);
        let s = plan(&dest, &fewer, true);
        assert!(
            !s.contains(&Step::RemoveStale("b".into())),
            "foreign b is not stale"
        );

        // Uninstall removes only foremAIn's.
        let s = plan(&dest, &w, false);
        assert_eq!(s, vec![Step::Remove("a".into())]);
        apply(&dest, &w, &s).unwrap();
        assert!(!dest.join("a").exists());
        assert!(dest.join("b/SKILL.md").is_file());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_into_a_skills_checkout_is_replaced_other_links_are_kept() {
        let tmp = tempfile::tempdir().unwrap();
        let checkout = tmp.path().join("clone/skills/a");
        std::fs::create_dir_all(&checkout).unwrap();
        std::fs::write(checkout.join("SKILL.md"), "old").unwrap();
        let elsewhere = tmp.path().join("mine/b-skill");
        std::fs::create_dir_all(&elsewhere).unwrap();
        let dest = tmp.path().join("skills");
        std::fs::create_dir_all(&dest).unwrap();
        std::os::unix::fs::symlink(&checkout, dest.join("a")).unwrap();
        std::os::unix::fs::symlink(&elsewhere, dest.join("b")).unwrap();
        let w = want();
        let s = plan(&dest, &w, true);
        assert_eq!(s[0], Step::ReplaceLink("a".into(), checkout.clone()));
        assert_eq!(s[1], Step::Foreign("b".into()));
        apply(&dest, &w, &s).unwrap();
        assert!(!dest.join("a").is_symlink());
        assert!(dest.join("a").join(STAMP).is_file());
        assert_eq!(
            std::fs::read_to_string(checkout.join("SKILL.md")).unwrap(),
            "old",
            "the checkout is untouched"
        );
        assert!(dest.join("b").is_symlink());
    }

    #[test]
    fn targets() {
        let h = Path::new("/h");
        assert_eq!(
            target("antigravity", h),
            Some(PathBuf::from("/h/.gemini/config/skills"))
        );
        for x in ["codex", "gemini", "pi"] {
            assert_eq!(target(x, h), Some(PathBuf::from("/h/.agents/skills")));
        }
        assert_eq!(target("claude-code", h), None);
        assert_eq!(target("hermes", h), None);
        assert_eq!(target("git", h), None);
        assert!(target("t3code", h).is_some_and(|d| d.ends_with("t3code-plugin/skills")));
    }
}
