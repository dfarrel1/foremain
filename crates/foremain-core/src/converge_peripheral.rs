//! The peripheral entries of the desired-state repo (design 30.4): user
//! instruction files, memory sets and plugin lists, applied to each
//! harness's own directories rather than under the converge root.
//!
//! | Path in the state repo | Applied to |
//! |---|---|
//! | `instructions/user/<harness>.md` | the user instruction file of that harness, in each Claude Code config directory |
//! | `memory/<project>/` with `memory/<project>.yaml` | `<config dir>/projects/<slug>/memory/`, merged by file |
//! | `plugins/<group>.yaml` | `enabledPlugins` and `extraKnownMarketplaces` in each Claude Code `settings.json` |
//!
//! No I/O: the caller reads the files, hashes what is on disk and writes.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::converge::{self, MachineFile, Step};
use crate::memory;

/// User instruction files, one per harness.
pub const USER_INSTRUCTIONS: &str = "instructions/user/";
/// Memory sets.
pub const MEMORY: &str = "memory/";
/// Plugin lists, one per machine group.
pub const PLUGINS: &str = "plugins/";
/// A memory folder's index file, rebuilt rather than copied.
pub const INDEX: &str = "MEMORY.md";

/// Whether a state-repo path is one of the peripheral entries.
pub fn is_peripheral(path: &str) -> bool {
    [USER_INSTRUCTIONS, MEMORY, PLUGINS]
        .iter()
        .any(|p| path.starts_with(p))
}

/// Where this machine keeps each harness's files.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Targets {
    /// Home directory, for `~/` in a memory target.
    pub home: String,
    /// Claude Code config directories: (account, absolute directory).
    pub claude_dirs: Vec<(String, String)>,
    /// Codex's home.
    pub codex_dir: String,
    /// Gemini CLI's user directory.
    pub gemini_dir: String,
}

/// What kind of file a whole-file entry is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    /// A user instruction file.
    Instructions,
    /// One memory file.
    Memory,
}

/// One file the state repo asks for, at its place on this machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WantedFile {
    /// The path in the state repo.
    pub source: String,
    /// The content.
    pub content: String,
    /// What it is.
    pub kind: Kind,
}

/// One memory folder on this machine and the files the repo gives it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MemorySet {
    /// The repo's `MEMORY.md` for the set, when it has one.
    pub repo_index: Option<String>,
    /// File name → content.
    pub files: BTreeMap<String, String>,
}

/// `memory/<project>.yaml`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct MemoryTarget {
    /// The folder whose memory it is (`~/` allowed).
    target: String,
}

/// `plugins/<group>.yaml`.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginList {
    /// Plugin ids (`name@marketplace`) to add and enable.
    #[serde(default)]
    pub plugins: Vec<String>,
    /// Marketplaces to add, by name: the `extraKnownMarketplaces` value.
    #[serde(default)]
    pub marketplaces: BTreeMap<String, serde_json::Value>,
}

/// Everything the peripheral entries ask of this machine.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Wanted {
    /// Absolute target path → the file asked for.
    pub files: BTreeMap<String, WantedFile>,
    /// Absolute memory folder → its set.
    pub memory: BTreeMap<String, MemorySet>,
    /// The plugin lists of this machine's groups, merged.
    pub plugins: PluginList,
    /// The Claude Code `settings.json` files the plugin list goes to.
    pub settings: Vec<String>,
    /// What could not be placed, and why.
    pub notes: Vec<String>,
}

fn yaml<T: for<'de> Deserialize<'de>>(path: &str, text: &str) -> Result<T, String> {
    serde_norway::from_str(text).map_err(|e| format!("{path}: {e}"))
}

fn expand(home: &str, p: &str) -> String {
    match p.strip_prefix("~/") {
        Some(rest) => format!("{}/{rest}", home.trim_end_matches('/')),
        None if p == "~" => home.to_owned(),
        None => p.to_owned(),
    }
}

fn join(dir: &str, name: &str) -> String {
    format!("{}/{name}", dir.trim_end_matches('/'))
}

/// The user instruction files of a harness on this machine.
fn instruction_targets(harness: &str, t: &Targets) -> Option<Vec<String>> {
    match harness {
        "claude-code" => Some(
            t.claude_dirs
                .iter()
                .map(|(_, d)| join(d, "CLAUDE.md"))
                .collect(),
        ),
        "codex" => Some(vec![join(&t.codex_dir, "AGENTS.md")]),
        "gemini" => Some(vec![join(&t.gemini_dir, "GEMINI.md")]),
        _ => None,
    }
}

/// The memory sets of a commit, for each Claude Code config directory: a
/// set applies only when `memory/<project>.yaml` names its folder.
fn add_memory(
    w: &mut Wanted,
    sets: BTreeMap<&str, BTreeMap<String, String>>,
    targets: &BTreeMap<&str, String>,
    t: &Targets,
) {
    for (project, mut names) in sets {
        let Some(target) = targets.get(project) else {
            w.notes.push(format!(
                "memory/{project}/: no memory/{project}.yaml names the folder whose memory it is; not applied"
            ));
            continue;
        };
        let slug = memory::claude_project_slug(&expand(&t.home, target));
        let repo_index = names.remove(INDEX);
        for (_, dir) in &t.claude_dirs {
            let mdir = join(dir, &format!("projects/{slug}/memory"));
            for (name, content) in &names {
                w.files.insert(
                    join(&mdir, name),
                    WantedFile {
                        source: format!("{MEMORY}{project}/{name}"),
                        content: content.clone(),
                        kind: Kind::Memory,
                    },
                );
            }
            w.memory.insert(
                mdir,
                MemorySet {
                    repo_index: repo_index.clone(),
                    files: names.clone(),
                },
            );
        }
    }
}

/// Work out what the peripheral entries of a commit ask of this machine.
/// `files` holds the commit's peripheral files; `machine_file` is the text
/// of `machines/<machine>.yaml`, which names the groups.
pub fn wanted(
    files: &BTreeMap<String, String>,
    machine_file: Option<&str>,
    t: &Targets,
) -> Result<Wanted, String> {
    let mut w = Wanted::default();
    let groups = match machine_file {
        Some(text) => yaml::<MachineFile>("machines file", text)?
            .groups
            .unwrap_or_else(|| vec!["default".into()]),
        None => vec!["default".into()],
    };
    let mut sets: BTreeMap<&str, BTreeMap<String, String>> = BTreeMap::new();
    let mut targets: BTreeMap<&str, String> = BTreeMap::new();
    for (path, text) in files {
        if let Some(rest) = path.strip_prefix(USER_INSTRUCTIONS) {
            let Some(harness) = rest.strip_suffix(".md").filter(|h| converge::name_ok(h)) else {
                w.notes
                    .push(format!("{path}: expected instructions/user/<harness>.md"));
                continue;
            };
            let Some(dests) = instruction_targets(harness, t) else {
                w.notes.push(format!(
                    "{path}: {harness} is not a harness with a user instruction file (claude-code, codex, gemini)"
                ));
                continue;
            };
            for d in dests {
                w.files.insert(
                    d,
                    WantedFile {
                        source: path.clone(),
                        content: text.clone(),
                        kind: Kind::Instructions,
                    },
                );
            }
        } else if let Some(rest) = path.strip_prefix(MEMORY) {
            if let Some(project) = rest.strip_suffix(".yaml").filter(|p| !p.contains('/')) {
                let m: MemoryTarget = yaml(path, text)?;
                targets.insert(project, m.target);
            } else if let Some((project, name)) = rest.split_once('/')
                && !name.contains('/')
                && converge::name_ok(project)
                && converge::name_ok(name)
            {
                sets.entry(project)
                    .or_default()
                    .insert(name.to_owned(), text.clone());
            } else {
                w.notes.push(format!(
                    "{path}: expected memory/<project>.yaml or memory/<project>/<file>"
                ));
            }
        } else if let Some(rest) = path.strip_prefix(PLUGINS) {
            let Some(group) = rest.strip_suffix(".yaml") else {
                w.notes
                    .push(format!("{path}: expected plugins/<group>.yaml"));
                continue;
            };
            if groups.iter().any(|g| g == group) {
                let l: PluginList = yaml(path, text)?;
                for p in l.plugins {
                    if !w.plugins.plugins.contains(&p) {
                        w.plugins.plugins.push(p);
                    }
                }
                w.plugins.marketplaces.extend(l.marketplaces);
            }
        }
    }
    add_memory(&mut w, sets, &targets, t);
    if !w.plugins.plugins.is_empty() || !w.plugins.marketplaces.is_empty() {
        w.settings = t
            .claude_dirs
            .iter()
            .map(|(_, d)| join(d, "settings.json"))
            .collect();
    }
    Ok(w)
}

/// The plan for the whole-file entries: [`converge::plan`] over the target
/// paths. A `Remove` here means only "no longer managed": the caller drops
/// the record and leaves the file, since these are the person's own files.
pub fn plan(
    w: &Wanted,
    recorded: &BTreeMap<String, String>,
    disk: &BTreeMap<String, Option<String>>,
) -> Vec<Step> {
    let desired: BTreeMap<String, String> = w
        .files
        .iter()
        .map(|(k, f)| (k.clone(), f.content.clone()))
        .collect();
    converge::plan(&desired, recorded, disk)
}

/// A memory folder's index after a merge: the local index kept as it is,
/// then a line for each repo file it does not link yet, taken from the
/// repo's index, else from the file's front matter, else the bare name.
pub fn rebuild_index(local: Option<&str>, set: &MemorySet) -> String {
    let mut out = local.unwrap_or_default().to_owned();
    let linked: BTreeSet<String> = out.lines().flat_map(memory::links).collect();
    let repo_lines: Vec<&str> = set
        .repo_index
        .as_deref()
        .map_or_default(|i| i.lines().collect());
    for (name, content) in &set.files {
        if linked.contains(name) {
            continue;
        }
        let line = repo_lines
            .iter()
            .find(|l| memory::links(l).iter().any(|x| x == name))
            .map(|l| (*l).to_owned())
            .or_else(|| {
                memory::front_matter(content).map(|(n, d)| memory::index_line(&n, name, &d))
            })
            .unwrap_or_else(|| format!("- [{name}]({name})"));
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(&line);
        out.push('\n');
    }
    out
}

/// Whether an index is past the length Claude Code loads.
pub fn index_past_cap(text: &str) -> bool {
    crate::peripheral::index_truncated(text.lines().count() as u64, text.len() as u64)
}

/// Add and enable the listed plugins and add the listed marketplaces in a
/// Claude Code `settings.json`; never disable or remove anything. Returns
/// the new text when something changed, and what was added.
pub fn merge_settings(
    text: Option<&str>,
    l: &PluginList,
) -> Result<(Option<String>, Vec<String>), String> {
    let mut v: serde_json::Value = match text.map(str::trim) {
        None | Some("") => serde_json::json!({}),
        Some(t) => serde_json::from_str(t).map_err(|e| format!("not JSON: {e}"))?,
    };
    let root = v
        .as_object_mut()
        .ok_or_else(|| "not a JSON object".to_owned())?;
    let mut added = Vec::new();
    if !l.plugins.is_empty() {
        let ep = root
            .entry("enabledPlugins")
            .or_insert_with(|| serde_json::json!({}))
            .as_object_mut()
            .ok_or_else(|| "enabledPlugins is not an object".to_owned())?;
        for p in &l.plugins {
            if ep.get(p) != Some(&serde_json::Value::Bool(true)) {
                ep.insert(p.clone(), serde_json::Value::Bool(true));
                added.push(format!("plugin {p}"));
            }
        }
    }
    if !l.marketplaces.is_empty() {
        let mk = root
            .entry("extraKnownMarketplaces")
            .or_insert_with(|| serde_json::json!({}))
            .as_object_mut()
            .ok_or_else(|| "extraKnownMarketplaces is not an object".to_owned())?;
        for (name, val) in &l.marketplaces {
            if !mk.contains_key(name) {
                mk.insert(name.clone(), val.clone());
                added.push(format!("marketplace {name}"));
            }
        }
    }
    if added.is_empty() {
        return Ok((None, added));
    }
    let mut out = serde_json::to_string_pretty(&v).map_err(|e| e.to_string())?;
    out.push('\n');
    Ok((Some(out), added))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::converge::{Action, sha256_hex};

    fn targets() -> Targets {
        Targets {
            home: "/h".into(),
            claude_dirs: vec![
                ("default".into(), "/h/.claude".into()),
                ("army".into(), "/h/.claude-acct-army".into()),
            ],
            codex_dir: "/h/.codex".into(),
            gemini_dir: "/h/.gemini".into(),
        }
    }

    fn files(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    #[test]
    fn only_the_three_prefixes_are_peripheral() {
        assert!(is_peripheral("instructions/user/claude-code.md"));
        assert!(is_peripheral("memory/foremain/a.md"));
        assert!(is_peripheral("plugins/default.yaml"));
        assert!(!is_peripheral("instructions/team.md"));
        assert!(!is_peripheral("skills/x/SKILL.md"));
    }

    #[test]
    fn a_user_file_goes_to_every_claude_dir_and_to_codex() {
        let w = wanted(
            &files(&[
                ("instructions/user/claude-code.md", "# U\n"),
                ("instructions/user/codex.md", "# C\n"),
                ("instructions/user/pi.md", "# P\n"),
            ]),
            None,
            &targets(),
        )
        .unwrap();
        let keys: Vec<&str> = w.files.keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            vec![
                "/h/.claude-acct-army/CLAUDE.md",
                "/h/.claude/CLAUDE.md",
                "/h/.codex/AGENTS.md"
            ]
        );
        assert!(w.notes[0].contains("pi is not a harness"), "{:?}", w.notes);
    }

    #[test]
    fn a_memory_set_lands_in_each_config_dirs_project_folder() {
        let w = wanted(
            &files(&[
                ("memory/foremain.yaml", "target: ~/src/foremain\n"),
                ("memory/foremain/a.md", "A"),
                ("memory/foremain/MEMORY.md", "- [A](a.md) — a\n"),
                ("memory/orphan/b.md", "B"),
            ]),
            None,
            &targets(),
        )
        .unwrap();
        let dir = "/h/.claude/projects/-h-src-foremain/memory";
        assert_eq!(w.files[&format!("{dir}/a.md")].kind, Kind::Memory);
        assert!(!w.files.contains_key(&format!("{dir}/MEMORY.md")));
        assert_eq!(
            w.memory[dir].repo_index.as_deref(),
            Some("- [A](a.md) — a\n")
        );
        assert!(
            w.memory
                .contains_key("/h/.claude-acct-army/projects/-h-src-foremain/memory")
        );
        assert!(w.notes.iter().any(|n| n.contains("memory/orphan/")));
    }

    #[test]
    fn plugin_lists_follow_the_machine_groups() {
        let f = files(&[
            ("plugins/default.yaml", "plugins: [a@m]\n"),
            (
                "plugins/gpu.yaml",
                "plugins: [b@m]\nmarketplaces:\n  m:\n    source: {source: github, repo: o/m}\n",
            ),
        ]);
        let w = wanted(&f, None, &targets()).unwrap();
        assert_eq!(w.plugins.plugins, vec!["a@m"]);
        assert_eq!(w.settings.len(), 2);
        let w = wanted(
            &f,
            Some("schema_version: 1\ngroups: [default, gpu]\n"),
            &targets(),
        )
        .unwrap();
        assert_eq!(w.plugins.plugins, vec!["a@m", "b@m"]);
        assert!(w.plugins.marketplaces.contains_key("m"));
    }

    /// The local copy wins until it is back at the last applied hash; a
    /// file the repo dropped is only forgotten.
    #[test]
    fn a_locally_changed_file_is_drift_and_never_overwritten() {
        let w = wanted(
            &files(&[("instructions/user/codex.md", "new\n")]),
            None,
            &targets(),
        )
        .unwrap();
        let p = "/h/.codex/AGENTS.md".to_owned();
        let rec = BTreeMap::from([(p.clone(), sha256_hex(b"old\n"))]);
        let disk = BTreeMap::from([(p.clone(), Some(sha256_hex(b"mine\n")))]);
        let s = plan(&w, &rec, &disk);
        assert_eq!(s[0].action, Action::Drift);
        let disk = BTreeMap::from([(p.clone(), Some(sha256_hex(b"old\n")))]);
        assert_eq!(plan(&w, &rec, &disk)[0].action, Action::Change);
        let disk = BTreeMap::from([(p.clone(), Some(sha256_hex(b"other\n")))]);
        assert_eq!(
            plan(&w, &BTreeMap::new(), &disk)[0].action,
            Action::Conflict
        );
    }

    #[test]
    fn the_index_keeps_local_lines_and_adds_the_repos() {
        let set = MemorySet {
            repo_index: Some("- [A](a.md) — from the repo\n".into()),
            files: BTreeMap::from([
                ("a.md".into(), "A".into()),
                (
                    "b.md".into(),
                    "---\nname: Bee\ndescription: the b one\n---\nB".into(),
                ),
                ("c.md".into(), "C".into()),
                ("mine.md".into(), "M".into()),
            ]),
        };
        let local = "- [Mine](mine.md) — kept as written";
        let got = rebuild_index(Some(local), &set);
        assert_eq!(
            got,
            "- [Mine](mine.md) — kept as written\n- [A](a.md) — from the repo\n- [Bee](b.md) — the b one\n- [c.md](c.md)\n"
        );
        assert_eq!(rebuild_index(Some(&got), &set), got);
        assert!(!index_past_cap(&got));
        assert!(index_past_cap(&"- x\n".repeat(201)));
    }

    #[test]
    fn settings_gain_plugins_and_never_lose_any() {
        let l = PluginList {
            plugins: vec!["a@m".into(), "b@m".into()],
            marketplaces: BTreeMap::from([("m".into(), serde_json::json!({"source": "x"}))]),
        };
        let before = r#"{"model":"opus","enabledPlugins":{"a@m":true,"z@m":false}}"#;
        let (after, added) = merge_settings(Some(before), &l).unwrap();
        let v: serde_json::Value = serde_json::from_str(&after.unwrap()).unwrap();
        assert_eq!(v["model"], "opus");
        assert_eq!(v["enabledPlugins"]["z@m"], false);
        assert_eq!(v["enabledPlugins"]["b@m"], true);
        assert_eq!(v["extraKnownMarketplaces"]["m"]["source"], "x");
        assert_eq!(added, vec!["plugin b@m", "marketplace m"]);
        let (again, none) = merge_settings(Some(&serde_json::to_string(&v).unwrap()), &l).unwrap();
        assert_eq!((again, none), (None, vec![]));
        assert!(merge_settings(Some("[1]"), &l).is_err());
        assert!(merge_settings(None, &l).unwrap().0.is_some());
    }
}
