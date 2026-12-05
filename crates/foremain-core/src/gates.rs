//! `foremain ci instructions-size` and `foremain ci agent-refs` decisions.

use std::sync::LazyLock;

use regex::Regex;

/// Instruction-file size at which the gate fails.
pub const DEFAULT_TRIP_BYTES: usize = 35_000;
/// The size a curation pass brings the file down to.
pub const DEFAULT_TARGET_BYTES: usize = 25_000;

/// The instruction files the size gate checks when none is named.
pub const INSTRUCTION_FILES: &[&str] = &["AGENTS.md", "CLAUDE.md", "GEMINI.md", "CONVENTIONS.md"];

/// The size gate's verdict for one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SizeVerdict {
    /// Within the trip line.
    pub ok: bool,
    /// What to print.
    pub message: String,
}

/// Judge one instruction file's size. Hysteresis, not a single line: the
/// file may drift up to `trip`; crossing it calls for one curation pass down
/// to `target`, not byte-shaving in every change.
pub fn instructions_size(name: &str, text: &str, trip: usize, target: usize) -> SizeVerdict {
    let size = text.len();
    if size <= trip {
        return SizeVerdict {
            ok: true,
            message: format!("ok: {name} is {size} bytes (trip {trip}; curation target {target})"),
        };
    }
    let mut lines: Vec<(usize, usize, String)> = text
        .lines()
        .enumerate()
        .map(|(i, l)| (l.len(), i + 1, l.chars().take(80).collect()))
        .collect();
    lines.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    let mut message = format!(
        "FAIL: {name} is {size} bytes, over the {trip} trip line.\n\
         why: an instruction file is loaded into every session as standing context; past the line it crowds out the work.\n\
         fix: curate it to {target} bytes or below by moving narrative to the document that owns it and leaving a one-line pointer.\n\
         Largest lines:\n"
    );
    for (len, n, start) in lines.into_iter().take(5) {
        message.push_str(&format!("  {len:>6}  L{n:<4} {start}\n"));
    }
    SizeVerdict { ok: false, message }
}

/// Agent-tooling references the opt-in gate refuses in committed text.
static AGENT_REF: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"claude\.ai|Claude-Session:|anthropic\.com|\]\([^)]*\.claude/projects")
        .expect("valid regex")
});

/// The matching part of a line, when it carries an agent-tooling reference.
pub fn agent_ref_in(line: &str) -> Option<&str> {
    AGENT_REF.find(line).map(|m| m.as_str())
}

/// A path the agent-refs gate always allows: instruction files and harness
/// config directories, which exist for the tooling.
pub fn agent_refs_builtin_allowed(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    INSTRUCTION_FILES.contains(&name)
        || [".claude/", ".codex/", ".gemini/", ".cursor/", ".foremain/"]
            .iter()
            .any(|d| path.starts_with(d) || path.contains(&format!("/{d}")))
}

/// Shell-style glob match where `*` and `?` also match `/` (as a shell
/// `case` pattern does).
pub fn glob_match(pattern: &str, text: &str) -> bool {
    let (p, t): (Vec<char>, Vec<char>) = (pattern.chars().collect(), text.chars().collect());
    let (mut pi, mut ti) = (0, 0);
    let (mut star, mut mark) = (None, 0);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// Globs from an allow file: one per line, `#` comments and blanks skipped.
pub fn parse_allow(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_passes_under_trip_and_names_largest_lines_over() {
        assert!(instructions_size("AGENTS.md", "short\n", 35_000, 25_000).ok);
        let text = format!("{}\nsmall\n", "x".repeat(50));
        let v = instructions_size("AGENTS.md", &text, 10, 5);
        assert!(!v.ok);
        assert!(v.message.contains("over the 10 trip line"));
        assert!(v.message.contains("fix: curate it to 5 bytes"));
        assert!(v.message.contains("    50  L1"));
    }

    #[test]
    fn agent_refs_match_the_listed_patterns_only() {
        let url = ["https://", "claude", ".ai/x"].concat();
        assert!(agent_ref_in(&url).is_some());
        assert!(agent_ref_in("Claude-Session: abc").is_some());
        assert!(agent_ref_in("[m](../.claude/projects/x/memory/a.md)").is_some());
        assert!(agent_ref_in("we use claude code").is_none());
    }

    #[test]
    fn builtin_allowed_paths() {
        assert!(agent_refs_builtin_allowed("CLAUDE.md"));
        assert!(agent_refs_builtin_allowed("sub/AGENTS.md"));
        assert!(agent_refs_builtin_allowed(".claude/settings.json"));
        assert!(agent_refs_builtin_allowed("pkg/.codex/hooks.json"));
        assert!(!agent_refs_builtin_allowed("src/main.rs"));
    }

    #[test]
    fn globs() {
        assert!(glob_match("docs/*", "docs/a/b.md"));
        assert!(glob_match("*.md", "x/y.md"));
        assert!(glob_match("a?c", "abc"));
        assert!(!glob_match("docs/*", "src/docs/a"));
        assert!(glob_match("*", ""));
        assert_eq!(parse_allow("# c\n\ndocs/*\n  x  \n"), vec!["docs/*", "x"]);
    }
}
