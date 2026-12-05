//! `foremain memory seed | budget`: a harness memory directory's seeds and
//! its index budget.
//!
//! A harness that loads a memory index (`MEMORY.md`) at session start loads
//! only its first part; past the cap the rest is dropped without a word, so
//! some of the person's corrections are silently absent. `budget` measures
//! the index against the cap and names the entries that weigh the most.

use std::collections::BTreeSet;

use serde::Serialize;

/// Lines of the index a harness loads (Claude Code: the first 200).
pub const DEFAULT_CAP_LINES: usize = 200;
/// Bytes of the index a harness loads.
pub const DEFAULT_CAP_BYTES: usize = 25_000;
/// The working target, so ordinary additions do not cross the cap.
pub const DEFAULT_TARGET_BYTES: usize = 20_000;

/// Claude Code's project directory name for a path: every character other
/// than an ASCII letter or digit becomes `-`.
pub fn claude_project_slug(path: &str) -> String {
    path.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// `name` and `description` from a memory file's front matter.
pub fn front_matter(text: &str) -> Option<(String, String)> {
    let body = text.strip_prefix("---\n")?;
    let end = body.find("\n---")?;
    let fm = &body[..end];
    let get = |k: &str| {
        fm.lines()
            .find_map(|l| {
                l.strip_prefix(k)?
                    .strip_prefix(':')
                    .map(|v| v.trim().to_owned())
            })
            .filter(|v| !v.is_empty())
    };
    Some((get("name")?, get("description")?))
}

/// The index line for one memory file.
pub fn index_line(name: &str, file: &str, description: &str) -> String {
    format!("- [{name}]({file}) — {description}")
}

/// Relative Markdown link targets on a line (`](file.md)`), ignoring URLs
/// and anchors.
pub fn links(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = line;
    while let Some(i) = rest.find("](") {
        rest = &rest[i + 2..];
        let Some(j) = rest.find(')') else { break };
        let t = &rest[..j];
        if !t.is_empty() && !t.contains("://") && !t.starts_with('#') && !t.starts_with('/') {
            out.push(t.split('#').next().unwrap_or(t).to_owned());
        }
        rest = &rest[j..];
    }
    out
}

/// One heavy index line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FatLine {
    /// 1-based line number.
    pub line: usize,
    /// Bytes.
    pub bytes: usize,
    /// The first 80 characters.
    pub start: String,
}

/// The budget report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Budget {
    /// Index size.
    pub bytes: usize,
    /// Index lines.
    pub lines: usize,
    /// The byte cap.
    pub cap_bytes: usize,
    /// The line cap.
    pub cap_lines: usize,
    /// The working target.
    pub target_bytes: usize,
    /// Past either cap: part of the index is not loaded.
    pub over_cap: bool,
    /// Past the target but under the cap.
    pub over_target: bool,
    /// The heaviest lines, heaviest first.
    pub fattest: Vec<FatLine>,
    /// Links in the index to files that do not exist.
    pub dangling: Vec<String>,
    /// Memory files no index line links to.
    pub orphans: Vec<String>,
}

/// Measure an index. `files` are the memory directory's `.md` file names
/// other than the index.
pub fn budget(
    index: &str,
    files: &[String],
    cap_lines: usize,
    cap_bytes: usize,
    target_bytes: usize,
) -> Budget {
    let lines = index.lines().count();
    let mut fattest: Vec<FatLine> = index
        .lines()
        .enumerate()
        .map(|(i, l)| FatLine {
            line: i + 1,
            bytes: l.len(),
            start: l.chars().take(80).collect(),
        })
        .collect();
    fattest.sort_by(|a, b| b.bytes.cmp(&a.bytes).then(a.line.cmp(&b.line)));
    fattest.truncate(5);
    let have: BTreeSet<&str> = files.iter().map(String::as_str).collect();
    let linked: BTreeSet<String> = index.lines().flat_map(links).collect();
    let dangling = linked
        .iter()
        .filter(|l| !have.contains(l.as_str()))
        .cloned()
        .collect();
    let orphans = files
        .iter()
        .filter(|f| !linked.contains(*f))
        .cloned()
        .collect();
    let over_cap = lines > cap_lines || index.len() > cap_bytes;
    Budget {
        bytes: index.len(),
        lines,
        cap_bytes,
        cap_lines,
        target_bytes,
        over_cap,
        over_target: !over_cap && index.len() > target_bytes,
        fattest,
        dangling,
        orphans,
    }
}

/// Render a budget for a terminal.
pub fn render_budget(b: &Budget, index_path: &str) -> String {
    let verdict = if b.over_cap {
        "OVER CAP: the harness loads only part of the index; the rest is silently absent"
    } else if b.over_target {
        "over target: under the cap, but ordinary additions will cross it"
    } else {
        "ok"
    };
    let mut s = format!(
        "{index_path}: {} bytes, {} lines (cap {} bytes / {} lines; target {} bytes): {verdict}\n",
        b.bytes, b.lines, b.cap_bytes, b.cap_lines, b.target_bytes
    );
    if b.over_cap || b.over_target {
        s.push_str("heaviest lines (shorten each to a hook of about 120 characters; the detail stays in the file):\n");
        for f in &b.fattest {
            s.push_str(&format!("  {:>6}  L{:<4} {}\n", f.bytes, f.line, f.start));
        }
    }
    for d in &b.dangling {
        s.push_str(&format!(
            "  dangling link: {d} (no such file; fix or remove the line)\n"
        ));
    }
    for o in &b.orphans {
        s.push_str(&format!("  orphan: {o} (no index line links to it)\n"));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slug_matches_the_project_directory_shape() {
        assert_eq!(
            claude_project_slug("/srv/a/src/x.y/re_po"),
            "-srv-a-src-x-y-re-po"
        );
    }

    #[test]
    fn front_matter_name_and_description() {
        let t =
            "---\nname: a-b\ndescription: does a thing\nmetadata:\n  type: feedback\n---\n\nbody\n";
        assert_eq!(front_matter(t), Some(("a-b".into(), "does a thing".into())));
        assert_eq!(front_matter("no front matter"), None);
        assert_eq!(index_line("a-b", "f.md", "d"), "- [a-b](f.md) — d");
    }

    #[test]
    fn links_skip_urls_and_anchors() {
        assert_eq!(
            links("- [a](a.md) and [b](https://x.invalid/b) [c](#c) [d](d.md#x)"),
            vec!["a.md", "d.md"]
        );
    }

    #[test]
    fn budget_flags_cap_target_dangling_and_orphans() {
        let idx = "- [a](a.md) — x\n- [gone](gone.md) — y\n";
        let b = budget(
            idx,
            &["a.md".into(), "lonely.md".into()],
            200,
            25_000,
            20_000,
        );
        assert!(!b.over_cap && !b.over_target);
        assert_eq!(b.dangling, vec!["gone.md"]);
        assert_eq!(b.orphans, vec!["lonely.md"]);
        let big = "x".repeat(100) + "\n";
        let b = budget(&big.repeat(201), &[], 200, 25_000, 20_000);
        assert!(b.over_cap, "201 lines is past the line cap");
        let b = budget(&big.repeat(199), &[], 200, 25_000, 20_000);
        assert!(!b.over_cap && b.over_target);
        assert_eq!(b.fattest.len(), 5);
        assert!(render_budget(&b, "M").contains("over target"));
    }
}
