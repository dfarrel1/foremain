//! Drift between two peripheral fingerprints (design 30.3): one row per
//! difference, with which side is newer and how much it matters.

use std::collections::{BTreeMap, BTreeSet};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::peripheral::{FileSig, Fingerprint, HarnessContext, MemorySig, ProjectContext};

/// How much a difference matters (design 30.3).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    /// Sessions on one side start with less, or with other settings.
    Matters,
    /// The same thing at another hash or version.
    Minor,
}

impl Severity {
    /// The word printed in tables.
    pub fn word(self) -> &'static str {
        match self {
            Severity::Matters => "matters",
            Severity::Minor => "minor",
        }
    }
}

/// Which side is newer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Newer {
    /// The first fingerprint.
    A,
    /// The second fingerprint.
    B,
}

/// One difference.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Drift {
    /// The first side's machine.
    pub machine_a: String,
    /// The second side's machine.
    pub machine_b: String,
    /// The harness.
    pub harness: String,
    /// The Claude Code account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// `harness`, `version`, `model`, `effort`, `instructions`, `headings`,
    /// `memory`, `memory-index`, `plugin`, `skill`, `hook`, `mcp`.
    pub kind: String,
    /// What differs: a path, a plugin id, a skill, a hook event.
    pub item: String,
    /// The first side's hash or value; `-` when absent.
    pub a: String,
    /// The second side's.
    pub b: String,
    /// The newer side, when it can be told.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub newer: Option<Newer>,
    /// How much it matters.
    pub severity: Severity,
}

const ABSENT: &str = "-";

/// Collects rows for one harness and account at a time.
struct Rows<'a> {
    left: &'a Fingerprint,
    right: &'a Fingerprint,
    harness: String,
    account: Option<String>,
    out: Vec<Drift>,
}

/// One side's value of a row and the side that is newer.
struct Sides {
    left: String,
    right: String,
    newer: Option<Newer>,
}

fn sides(left: impl Into<String>, right: impl Into<String>, newer: Option<Newer>) -> Sides {
    Sides {
        left: left.into(),
        right: right.into(),
        newer,
    }
}

impl Rows<'_> {
    fn scope(&mut self, harness: &str, account: Option<&String>) {
        harness.clone_into(&mut self.harness);
        self.account = account.cloned();
    }

    fn push(&mut self, kind: &str, item: &str, v: Sides, severity: Severity) {
        self.out.push(Drift {
            machine_a: self.left.machine.clone(),
            machine_b: self.right.machine.clone(),
            harness: self.harness.clone(),
            account: self.account.clone(),
            kind: kind.into(),
            item: item.into(),
            a: v.left,
            b: v.right,
            newer: v.newer,
            severity,
        });
    }

    /// A row for an item present on one side only.
    fn one_sided(
        &mut self,
        kind: &str,
        item: &str,
        left: Option<String>,
        right: Option<String>,
        severity: Severity,
    ) {
        let newer = match (&left, &right) {
            (Some(_), None) => Some(Newer::A),
            (None, Some(_)) => Some(Newer::B),
            _ => None,
        };
        let v = sides(
            left.unwrap_or_else(|| ABSENT.into()),
            right.unwrap_or_else(|| ABSENT.into()),
            newer,
        );
        self.push(kind, item, v, severity);
    }
}

/// Compare dotted version numbers found in two version strings; the side
/// with the larger number is newer.
pub fn newer_version(left: &str, right: &str) -> Option<Newer> {
    fn nums(s: &str) -> Vec<u64> {
        s.split(|c: char| !c.is_ascii_digit() && c != '.')
            .find(|w| w.contains('.') && w.chars().next().is_some_and(|c| c.is_ascii_digit()))
            .unwrap_or("")
            .split('.')
            .filter_map(|p| p.parse().ok())
            .collect()
    }
    let (l, r) = (nums(left), nums(right));
    if l.is_empty() || r.is_empty() {
        return None;
    }
    match l.cmp(&r) {
        std::cmp::Ordering::Greater => Some(Newer::A),
        std::cmp::Ordering::Less => Some(Newer::B),
        std::cmp::Ordering::Equal => None,
    }
}

fn versions(left: Option<&String>, right: Option<&String>) -> Option<Newer> {
    match (left, right) {
        (Some(l), Some(r)) => newer_version(l, r),
        (Some(_), None) => Some(Newer::A),
        (None, Some(_)) => Some(Newer::B),
        (None, None) => None,
    }
}

fn by_mtime(left: Option<i64>, right: Option<i64>) -> Option<Newer> {
    match (left, right) {
        (Some(l), Some(r)) if l > r => Some(Newer::A),
        (Some(l), Some(r)) if l < r => Some(Newer::B),
        _ => None,
    }
}

fn opt(v: Option<&String>) -> String {
    v.cloned().unwrap_or_else(|| ABSENT.into())
}

fn sig(f: &FileSig) -> String {
    format!("{} ({} bytes)", f.sha, f.bytes)
}

fn files(rows: &mut Rows<'_>, left: &[FileSig], right: &[FileSig]) {
    let lm: BTreeMap<&str, &FileSig> = left.iter().map(|f| (f.path.as_str(), f)).collect();
    let rm: BTreeMap<&str, &FileSig> = right.iter().map(|f| (f.path.as_str(), f)).collect();
    let paths: BTreeSet<&str> = lm.keys().chain(rm.keys()).copied().collect();
    for path in paths {
        match (lm.get(path), rm.get(path)) {
            (Some(fl), Some(fr)) if fl.sha != fr.sha => changed_file(rows, path, fl, fr),
            (Some(_), Some(_)) => {}
            (fl, fr) => rows.one_sided(
                "instructions",
                path,
                fl.map(|f| sig(f)),
                fr.map(|f| sig(f)),
                Severity::Matters,
            ),
        }
    }
}

fn changed_file(rows: &mut Rows<'_>, path: &str, fl: &FileSig, fr: &FileSig) {
    let newer = by_mtime(fl.modified, fr.modified);
    let hl: BTreeSet<&String> = fl.headings.iter().collect();
    let hr: BTreeSet<&String> = fr.headings.iter().collect();
    let only_l: Vec<&str> = hl.difference(&hr).map(|s| s.as_str()).collect();
    let only_r: Vec<&str> = hr.difference(&hl).map(|s| s.as_str()).collect();
    if only_l.is_empty() && only_r.is_empty() {
        rows.push(
            "instructions",
            path,
            sides(sig(fl), sig(fr), newer),
            Severity::Minor,
        );
        return;
    }
    let word = |only: &[&str], f: &FileSig| {
        if only.is_empty() {
            sig(f)
        } else {
            format!("only here: {}", only.join("; "))
        }
    };
    rows.push(
        "headings",
        path,
        sides(word(&only_l, fl), word(&only_r, fr), newer),
        Severity::Matters,
    );
}

fn mem_word(m: &MemorySig) -> String {
    format!(
        "{} files, index {} bytes{}",
        m.files,
        m.index_bytes,
        if m.truncated { ", truncated" } else { "" }
    )
}

fn memory(rows: &mut Rows<'_>, item: &str, left: Option<&MemorySig>, right: Option<&MemorySig>) {
    let (ml, mr) = match (left, right) {
        (Some(ml), Some(mr)) => (ml, mr),
        (None, None) => return,
        (ml, mr) => {
            rows.one_sided(
                "memory",
                item,
                ml.map(mem_word),
                mr.map(mem_word),
                Severity::Matters,
            );
            return;
        }
    };
    if ml.sha != mr.sha {
        let kl: BTreeSet<&String> = ml.entries.keys().collect();
        let kr: BTreeSet<&String> = mr.entries.keys().collect();
        let only_l = kl.difference(&kr).count();
        let only_r = kr.difference(&kl).count();
        let changed = kl
            .intersection(&kr)
            .filter(|k| ml.entries[**k] != mr.entries[**k])
            .count();
        let newer = match (only_l, only_r) {
            (0, 0) => None,
            (_, 0) => Some(Newer::A),
            (0, _) => Some(Newer::B),
            _ => None,
        };
        let missing = only_l > 0 || only_r > 0 || ml.files != mr.files;
        rows.push(
            "memory",
            item,
            sides(
                format!("{}; {only_l} only here", mem_word(ml)),
                format!("{}; {only_r} only here; {changed} differ", mem_word(mr)),
                newer,
            ),
            if missing {
                Severity::Matters
            } else {
                Severity::Minor
            },
        );
    }
    // The index is part of the set's hash, so a change in truncation is
    // always a changed set as well; it gets its own row.
    if ml.truncated != mr.truncated {
        rows.push(
            "memory-index",
            item,
            sides(mem_word(ml), mem_word(mr), None),
            Severity::Matters,
        );
    }
}

fn settings(rows: &mut Rows<'_>, hl: &HarnessContext, hr: &HarnessContext) {
    if hl.version != hr.version {
        let newer = versions(hl.version.as_ref(), hr.version.as_ref());
        let item = hl.harness.clone();
        rows.push(
            "version",
            &item,
            sides(opt(hl.version.as_ref()), opt(hr.version.as_ref()), newer),
            Severity::Matters,
        );
    }
    for (kind, l, r) in [
        ("model", &hl.model, &hr.model),
        ("effort", &hl.effort, &hr.effort),
    ] {
        if l != r {
            rows.push(
                kind,
                kind,
                sides(opt(l.as_ref()), opt(r.as_ref()), None),
                Severity::Matters,
            );
        }
    }
}

type Enabled = BTreeMap<String, Option<String>>;

fn enabled(h: &HarnessContext) -> Enabled {
    h.plugins
        .iter()
        .filter(|p| p.enabled)
        .map(|p| (p.id.clone(), p.version.clone()))
        .collect()
}

fn plugins(rows: &mut Rows<'_>, pl: &Enabled, pr: &Enabled) {
    let ids: BTreeSet<&String> = pl.keys().chain(pr.keys()).collect();
    let word = |v: &Option<String>| v.clone().unwrap_or_else(|| "enabled".into());
    for id in ids {
        match (pl.get(id), pr.get(id)) {
            (Some(vl), Some(vr)) if vl != vr => rows.push(
                "plugin",
                id,
                sides(
                    opt(vl.as_ref()),
                    opt(vr.as_ref()),
                    versions(vl.as_ref(), vr.as_ref()),
                ),
                Severity::Minor,
            ),
            (Some(_), Some(_)) => {}
            (vl, vr) => rows.one_sided("plugin", id, vl.map(word), vr.map(word), Severity::Matters),
        }
    }
}

type Skills = BTreeMap<(String, String), (String, Option<String>)>;

fn skill_map(h: &HarnessContext) -> Skills {
    h.skills
        .iter()
        .map(|s| {
            (
                (s.name.clone(), s.source.clone()),
                (s.sha.clone(), s.version.clone()),
            )
        })
        .collect()
}

fn skills(rows: &mut Rows<'_>, sl: &Skills, sr: &Skills, pl: &Enabled, pr: &Enabled) {
    // A skill missing because its whole plugin is missing is said once, by
    // the plugin row.
    let plugin_only_one_side = |src: &str| {
        src.strip_prefix("plugin:")
            .is_some_and(|id| pl.contains_key(id) != pr.contains_key(id))
    };
    let keys: BTreeSet<&(String, String)> = sl.keys().chain(sr.keys()).collect();
    for key in keys {
        let (name, src) = key;
        let item = format!("{name} ({src})");
        match (sl.get(key), sr.get(key)) {
            (Some((shl, vl)), Some((shr, vr))) if shl != shr => rows.push(
                "skill",
                &item,
                sides(
                    format!("{shl} {}", opt(vl.as_ref())),
                    format!("{shr} {}", opt(vr.as_ref())),
                    match (vl, vr) {
                        (Some(l), Some(r)) => newer_version(l, r),
                        _ => None,
                    },
                ),
                Severity::Minor,
            ),
            (Some(_), Some(_)) => {}
            _ if plugin_only_one_side(src) => {}
            (l, r) => {
                let word =
                    |s: &(String, Option<String>)| s.1.clone().unwrap_or_else(|| s.0.clone());
                rows.one_sided("skill", &item, l.map(word), r.map(word), Severity::Matters);
            }
        }
    }
}

fn hooks(rows: &mut Rows<'_>, hl: &HarnessContext, hr: &HarnessContext) {
    let events: BTreeSet<&String> = hl.hooks.keys().chain(hr.hooks.keys()).collect();
    for event in events {
        match (hl.hooks.get(event), hr.hooks.get(event)) {
            (Some(el), Some(er)) if el.sha != er.sha || el.handlers != er.handlers => rows.push(
                "hook",
                event,
                sides(
                    format!("{} handlers {}", el.handlers, el.sha),
                    format!("{} handlers {}", er.handlers, er.sha),
                    None,
                ),
                Severity::Minor,
            ),
            (Some(_), Some(_)) => {}
            (el, er) => {
                let word = |e: &crate::peripheral::HookEvent| format!("{} handlers", e.handlers);
                rows.one_sided("hook", event, el.map(word), er.map(word), Severity::Matters);
            }
        }
    }
    let ml: BTreeSet<&String> = hl.mcp_servers.iter().collect();
    let mr: BTreeSet<&String> = hr.mcp_servers.iter().collect();
    for name in ml.symmetric_difference(&mr) {
        let present = |side: &BTreeSet<&String>| side.contains(name).then(|| "present".to_owned());
        let v = sides(
            present(&ml).unwrap_or_else(|| ABSENT.into()),
            present(&mr).unwrap_or_else(|| ABSENT.into()),
            None,
        );
        rows.push("mcp", name, v, Severity::Minor);
    }
}

fn harness(rows: &mut Rows<'_>, hl: &HarnessContext, hr: &HarnessContext) {
    rows.scope(&hl.harness, hl.account.as_ref());
    if hl.present != hr.present {
        let word = |p: bool| if p { "present" } else { ABSENT };
        let v = sides(word(hl.present), word(hr.present), None);
        rows.push("harness", &hl.config_dir, v, Severity::Matters);
        return;
    }
    if !hl.present {
        return;
    }
    settings(rows, hl, hr);
    files(rows, &hl.instructions, &hr.instructions);
    let (pl, pr) = (enabled(hl), enabled(hr));
    plugins(rows, &pl, &pr);
    skills(rows, &skill_map(hl), &skill_map(hr), &pl, &pr);
    hooks(rows, hl, hr);
}

/// A harness directory one side lacks: an extra account directory is minor
/// (which sign-ins a machine keeps is its own choice), any other matters.
fn one_machine_only(h: &HarnessContext) -> Severity {
    match h.account.as_deref() {
        Some(a) if a != "default" => Severity::Minor,
        _ => Severity::Matters,
    }
}

fn project_key(p: &ProjectContext) -> (String, Option<String>, String) {
    (p.harness.clone(), p.account.clone(), p.cwd.clone())
}

/// Every difference between two fingerprints, harness by harness, then
/// project by project for folders both sides read.
pub fn diff(left: &Fingerprint, right: &Fingerprint) -> Vec<Drift> {
    let mut rows = Rows {
        left,
        right,
        harness: String::new(),
        account: None,
        out: Vec::new(),
    };
    let key = |h: &HarnessContext| (h.harness.clone(), h.account.clone());
    let rm: BTreeMap<_, &HarnessContext> = right.harnesses.iter().map(|h| (key(h), h)).collect();
    let lm: BTreeMap<_, &HarnessContext> = left.harnesses.iter().map(|h| (key(h), h)).collect();
    for hl in &left.harnesses {
        match rm.get(&key(hl)) {
            Some(hr) => harness(&mut rows, hl, hr),
            None if hl.present => {
                rows.scope(&hl.harness, hl.account.as_ref());
                rows.one_sided(
                    "harness",
                    &hl.config_dir,
                    Some("present".into()),
                    None,
                    one_machine_only(hl),
                );
            }
            None => {}
        }
    }
    for hr in &right.harnesses {
        if hr.present && !lm.contains_key(&key(hr)) {
            rows.scope(&hr.harness, hr.account.as_ref());
            rows.one_sided(
                "harness",
                &hr.config_dir,
                None,
                Some("present".into()),
                one_machine_only(hr),
            );
        }
    }
    let pm: BTreeMap<_, &ProjectContext> =
        right.projects.iter().map(|p| (project_key(p), p)).collect();
    for pl in &left.projects {
        if let Some(pr) = pm.get(&project_key(pl)) {
            rows.scope(&pl.harness, pl.account.as_ref());
            files(&mut rows, &pl.instructions, &pr.instructions);
            memory(&mut rows, &pl.cwd, pl.memory.as_ref(), pr.memory.as_ref());
        }
    }
    rows.out
}

/// Text cut to `n` characters, with `…` when cut.
fn cut(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_owned()
    } else {
        let mut t: String = s.chars().take(n.saturating_sub(1)).collect();
        t.push('…');
        t
    }
}

/// The drift rows as a plain table, the rows that matter first.
pub fn render(rows: &[Drift]) -> String {
    let mut rows: Vec<&Drift> = rows.iter().collect();
    rows.sort_by(|x, y| {
        (x.severity, &x.harness, &x.account, &x.kind, &x.item)
            .cmp(&(y.severity, &y.harness, &y.account, &y.kind, &y.item))
    });
    let Some(first) = rows.first() else {
        return "no drift\n".into();
    };
    let (ma, mb) = (first.machine_a.clone(), first.machine_b.clone());
    let head = ["severity", "harness", "kind", "item", &ma, &mb, "newer"];
    let cells: Vec<[String; 7]> = rows
        .iter()
        .map(|d| {
            let h = match &d.account {
                Some(a) if a != "default" => format!("{}/{a}", d.harness),
                _ => d.harness.clone(),
            };
            [
                d.severity.word().into(),
                h,
                d.kind.clone(),
                cut(&d.item, 48),
                cut(&d.a, 44),
                cut(&d.b, 44),
                match d.newer {
                    Some(Newer::A) => d.machine_a.clone(),
                    Some(Newer::B) => d.machine_b.clone(),
                    None => String::new(),
                },
            ]
        })
        .collect();
    let mut w = head.map(|h| h.chars().count());
    for r in &cells {
        for (i, c) in r.iter().enumerate() {
            w[i] = w[i].max(c.chars().count());
        }
    }
    let line = |r: &[&str]| {
        let mut s = String::new();
        for (i, c) in r.iter().enumerate() {
            if i + 1 == r.len() {
                s.push_str(c);
            } else {
                s.push_str(&format!("{c:<width$}  ", width = w[i]));
            }
        }
        s.trim_end().to_owned() + "\n"
    };
    let mut out = line(&head);
    for r in &cells {
        out.push_str(&line(&r.iter().map(String::as_str).collect::<Vec<_>>()));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::peripheral::{HookEvent, Plugin, SCHEMA_VERSION, Skill};

    fn fp(machine: &str) -> Fingerprint {
        Fingerprint {
            schema: "peripheral-fingerprint".into(),
            schema_version: SCHEMA_VERSION,
            machine: machine.into(),
            taken_at: "2026-12-04T00:00:00Z".into(),
            foremain_version: "0".into(),
            harnesses: vec![HarnessContext {
                harness: "claude-code".into(),
                account: Some("default".into()),
                config_dir: "~/.claude".into(),
                present: true,
                version: Some("2.1.336 (Claude Code)".into()),
                model: Some("opus".into()),
                effort: Some("high".into()),
                instructions: vec![],
                plugins: vec![],
                marketplaces: vec![],
                skills: vec![],
                hooks: BTreeMap::new(),
                mcp_servers: vec![],
            }],
            projects: vec![],
            sessions: vec![],
            resources: None,
        }
    }

    fn mem(n: usize, lines: u64) -> MemorySig {
        let e = (0..n)
            .map(|i| (format!("m{i}.md"), format!("h{i}")))
            .collect();
        MemorySig::of(
            "~/.claude/projects/x/memory",
            Some(&"- l\n".repeat(usize::try_from(lines).unwrap())),
            e,
        )
    }

    /// The case measured on 4 Dec 2026: an older user file without a
    /// section, fewer memory files, a plugin off, hook events missing.
    #[test]
    fn the_4_dec_case_is_reported_as_matters() {
        let mut left_fp = fp("host-a");
        let mut right_fp = fp("host-b");
        let mut f = FileSig::of(
            "~/.claude/CLAUDE.md",
            "# U\n## Inchworm: answer or effect?\n",
            Some(20),
        );
        left_fp.harnesses[0].instructions = vec![f.clone()];
        f = FileSig::of("~/.claude/CLAUDE.md", "# U\n", Some(10));
        right_fp.harnesses[0].instructions = vec![f];
        left_fp.harnesses[0].plugins = vec![Plugin {
            id: "skills-x@market".into(),
            enabled: true,
            version: Some("0.1.0".into()),
            commit: None,
        }];
        left_fp.harnesses[0].skills = vec![Skill {
            name: "changelog".into(),
            source: "plugin:skills-x@market".into(),
            version: None,
            sha: "s".into(),
        }];
        for e in ["Stop", "SessionEnd", "PreToolUse"] {
            left_fp.harnesses[0].hooks.insert(
                e.into(),
                HookEvent {
                    handlers: 1,
                    sources: vec!["settings".into()],
                    sha: "x".into(),
                },
            );
        }
        right_fp.harnesses[0].hooks.insert(
            "PreToolUse".into(),
            HookEvent {
                handlers: 1,
                sources: vec!["settings".into()],
                sha: "x".into(),
            },
        );
        let p = |m: MemorySig| ProjectContext {
            cwd: "~/src/repo".into(),
            harness: "claude-code".into(),
            account: Some("default".into()),
            instructions: vec![],
            memory: Some(m),
        };
        left_fp.projects = vec![p(mem(665, 190))];
        right_fp.projects = vec![p(mem(561, 150))];
        let rows = diff(&left_fp, &right_fp);
        let got: Vec<(&str, &str, Severity, Option<Newer>)> = rows
            .iter()
            .map(|d| (d.kind.as_str(), d.item.as_str(), d.severity, d.newer))
            .collect();
        assert!(got.contains(&(
            "headings",
            "~/.claude/CLAUDE.md",
            Severity::Matters,
            Some(Newer::A)
        )));
        assert!(got.contains(&(
            "plugin",
            "skills-x@market",
            Severity::Matters,
            Some(Newer::A)
        )));
        assert!(got.contains(&("hook", "Stop", Severity::Matters, Some(Newer::A))));
        assert!(got.contains(&("hook", "SessionEnd", Severity::Matters, Some(Newer::A))));
        assert!(got.contains(&("memory", "~/src/repo", Severity::Matters, Some(Newer::A))));
        // The plugin's skill is said by the plugin row, not again.
        assert!(!got.iter().any(|g| g.0 == "skill"));
        let heads = rows.iter().find(|d| d.kind == "headings").unwrap();
        assert!(heads.a.contains("## Inchworm: answer or effect?"));
        let table = render(&rows);
        assert!(table.starts_with("severity"));
        assert!(table.contains("host-a") && table.contains("host-b"));
    }

    #[test]
    fn identical_fingerprints_have_no_drift() {
        assert_eq!(diff(&fp("a"), &fp("b")), vec![]);
        assert_eq!(render(&[]), "no drift\n");
    }

    #[test]
    fn versions_order_numerically() {
        assert_eq!(
            newer_version("2.1.336 (Claude Code)", "2.1.40 (Claude Code)"),
            Some(Newer::A)
        );
        assert_eq!(
            newer_version("codex-cli 0.172.0", "codex-cli 0.200.1"),
            Some(Newer::B)
        );
        assert_eq!(newer_version("x", "2.0"), None);
    }

    #[test]
    fn same_headings_other_hash_is_minor_and_model_change_matters() {
        let mut a = fp("a");
        let mut b = fp("b");
        a.harnesses[0].instructions = vec![FileSig::of("~/.claude/CLAUDE.md", "# U\none\n", None)];
        b.harnesses[0].instructions = vec![FileSig::of("~/.claude/CLAUDE.md", "# U\ntwo\n", None)];
        b.harnesses[0].model = Some("sonnet".into());
        let rows = diff(&a, &b);
        let k: Vec<(&str, Severity)> = rows.iter().map(|d| (d.kind.as_str(), d.severity)).collect();
        assert_eq!(
            k,
            vec![
                ("model", Severity::Matters),
                ("instructions", Severity::Minor)
            ]
        );
    }

    /// A second Claude Code account directory on one machine only is a
    /// local choice of sign-ins, not a difference in what sessions load.
    #[test]
    fn an_account_dir_on_one_machine_only_is_minor() {
        let a = fp("a");
        let mut b = fp("b");
        let mut extra = b.harnesses[0].clone();
        extra.account = Some("army".into());
        extra.config_dir = "~/.claude-acct-army".into();
        b.harnesses.push(extra);
        let rows = diff(&a, &b);
        let k: Vec<(&str, &str, Severity)> = rows
            .iter()
            .map(|d| (d.kind.as_str(), d.item.as_str(), d.severity))
            .collect();
        assert_eq!(k, vec![("harness", "~/.claude-acct-army", Severity::Minor)]);
        let rows = diff(&b, &a);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].severity, Severity::Minor);
        // The default directory missing on one side still matters.
        let mut c = fp("c");
        c.harnesses[0].present = false;
        assert_eq!(diff(&a, &c)[0].severity, Severity::Matters);
    }

    #[test]
    fn a_truncated_index_on_one_side_matters() {
        let mut a = fp("a");
        let mut b = fp("b");
        let p = |m: MemorySig| ProjectContext {
            cwd: "~/r".into(),
            harness: "claude-code".into(),
            account: Some("default".into()),
            instructions: vec![],
            memory: Some(m),
        };
        a.projects = vec![p(mem(3, 10))];
        b.projects = vec![p(mem(3, 250))];
        let rows = diff(&a, &b);
        assert!(
            rows.iter()
                .any(|d| d.kind == "memory-index" && d.severity == Severity::Matters)
        );
    }
}
