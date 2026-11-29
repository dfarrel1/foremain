//! Cold-start markers (design section 12, 13.6 M6).
//!
//! A marker is this computer's start-up list for one repository: `## Run`
//! lines safe to run unattended, and `## Then` text the next session does
//! first. It lives only under `${XDG_STATE_HOME}/foremain/coldstart/`, named
//! by the first 12 hex digits of the SHA-256 of the main worktree's path, so
//! every linked worktree of one repository shares it and no repository can
//! plant one: a file the repository carries is never executed.

use sha2::{Digest, Sha256};

/// Schema version written as the marker's first line comment.
pub const SCHEMA_VERSION: u32 = 1;

/// The in-repo file version 1 tools used. foremAIn never executes it.
pub const LEGACY_IN_REPO: &str = ".claude/coldstart.md";

/// The marker's file stem for a main worktree path.
pub fn marker_key(main_worktree: &str) -> String {
    use std::fmt::Write;
    Sha256::digest(main_worktree.as_bytes())
        .iter()
        .take(6)
        .fold(String::new(), |mut s, b| {
            let _ = write!(s, "{b:02x}");
            s
        })
}

/// The lines under `## <name>`, up to the next `## ` heading.
pub fn section(text: &str, name: &str) -> String {
    let head = format!("## {name}");
    let mut on = false;
    let mut out = Vec::new();
    for line in text.lines() {
        if line.trim_end() == head {
            on = true;
            continue;
        }
        if line.starts_with("## ") {
            on = false;
        }
        if on {
            out.push(line);
        }
    }
    while out.last().is_some_and(|l| l.trim().is_empty()) {
        out.pop();
    }
    while out.first().is_some_and(|l| l.trim().is_empty()) {
        out.remove(0);
    }
    out.join("\n")
}

/// The shell lines of `## Run`, without code fences.
pub fn run_lines(text: &str) -> String {
    section(text, "Run")
        .lines()
        .filter(|l| !l.trim_start().starts_with("```"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Check a marker before it is written.
pub fn validate(text: &str) -> Result<(), String> {
    if section(text, "Then").trim().is_empty() {
        return Err(
            "the marker needs a '## Then' section saying what the next session does first"
                .to_owned(),
        );
    }
    Ok(())
}

/// The context handed to the new session when a marker fires.
pub fn context(repo: &str, consumed: &str, log: Option<&str>, then: &str) -> String {
    let log = log.map_or_else(String::new, |l| format!("; background run log: {l}"));
    format!(
        "COLD START for {repo} (marker consumed: {consumed}{log}).\n\
         Do this first, before the person's request, and say in one line that you did:\n\
         {then}\n\
         If any of it cannot be finished in this session, leave it again: \
         foremain coldstart leave --repo {repo} < (what is left, in the same ## Run / ## Then form)"
    )
}

/// The one line printed when a repository carries an in-repo marker.
pub fn legacy_notice(repo: &str, tracked: bool) -> String {
    let path = format!("{repo}/{LEGACY_IN_REPO}");
    if tracked {
        format!(
            "cold start: not run: {path} is committed to the repository, and a marker a repository carries could run anyone's commands. Write your own with: foremain coldstart leave --repo {repo} < <file>"
        )
    } else {
        format!(
            "cold start: not run: {path} is inside the repository; foremAIn reads markers only from its state directory. Move it with: foremain coldstart leave --repo {repo} < {path} && rm {path}"
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_is_12_hex_of_sha256() {
        let k = marker_key("/r");
        assert_eq!(k.len(), 12);
        assert!(k.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_eq!(k, marker_key("/r"));
        assert_ne!(k, marker_key("/s"));
    }

    #[test]
    fn known_digest_prefix() {
        // printf %s abc | shasum -a 256 -> ba7816bf8f01cfea...
        assert_eq!(marker_key("abc"), "ba7816bf8f01");
    }

    #[test]
    fn sections_and_fences() {
        let m = "# t\n\n## Run\n```sh\necho a\n```\n\n## Then\n1. resume the queue\n2. x\n\n## Notes\nno\n";
        assert_eq!(run_lines(m), "echo a");
        assert_eq!(section(m, "Then"), "1. resume the queue\n2. x");
        assert_eq!(section(m, "Missing"), "");
    }

    #[test]
    fn then_is_required() {
        assert!(validate("## Run\ntrue\n").is_err());
        assert!(validate("## Then\n\n").is_err());
        assert!(validate("## Then\n1. x\n").is_ok());
    }

    #[test]
    fn context_and_notices_name_the_fix() {
        let c = context("/r", "/s/x.md", Some("/s/x.log"), "1. go");
        assert!(c.contains("1. go"));
        assert!(c.contains("foremain coldstart leave --repo /r"));
        assert!(legacy_notice("/r", true).contains("committed"));
        assert!(
            legacy_notice("/r", false)
                .contains("foremain coldstart leave --repo /r < /r/.claude/coldstart.md")
        );
    }
}
