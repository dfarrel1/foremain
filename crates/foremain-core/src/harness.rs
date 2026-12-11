//! [`Harness`]: the one list of harnesses with a built adapter, by name.
//! What foremAIn knows about each lives with its adapter
//! (`foremain-adapters`); this crate knows only which harnesses exist, so
//! the pure core, the bus and the commands name them the same way.
//!
//! The `test-harness` feature adds `Harness::Testbed`, a seventh harness
//! that only tests build; `site/tools/src/measure.rs` counts the release
//! list, the first `pub const ALL` in this file.

use std::fmt;

/// A harness with a built adapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Harness {
    /// Claude Code.
    ClaudeCode,
    /// Codex CLI.
    Codex,
    /// Gemini CLI.
    Gemini,
    /// Antigravity (`agy`).
    Antigravity,
    /// pi.
    Pi,
    /// Hermes Agent.
    Hermes,
    /// A harness that exists only to prove the adapter contract in tests:
    /// feature `test-harness`, which only `foremain`'s dev-dependencies turn
    /// on, so it is never in a release build.
    #[cfg(feature = "test-harness")]
    Testbed,
}

impl Harness {
    /// Every built harness, in the order help text lists them.
    #[cfg(not(feature = "test-harness"))]
    pub const ALL: [Harness; 6] = Harness::RELEASED;

    /// Every built harness, then the test-only [`Harness::Testbed`].
    #[cfg(feature = "test-harness")]
    pub const ALL: [Harness; Harness::RELEASED.len() + 1] = {
        let mut all = [Harness::Testbed; Harness::RELEASED.len() + 1];
        let mut i = 0;
        while i < Harness::RELEASED.len() {
            all[i] = Harness::RELEASED[i];
            i += 1;
        }
        all
    };

    /// The harnesses of a release build, in the order help text lists them.
    const RELEASED: [Harness; 6] = [
        Harness::ClaudeCode,
        Harness::Codex,
        Harness::Gemini,
        Harness::Antigravity,
        Harness::Pi,
        Harness::Hermes,
    ];

    /// The name on the command line (`--harness <name>`) and in records.
    pub const fn name(self) -> &'static str {
        match self {
            Harness::ClaudeCode => "claude-code",
            Harness::Codex => "codex",
            Harness::Gemini => "gemini",
            Harness::Antigravity => "antigravity",
            Harness::Pi => "pi",
            Harness::Hermes => "hermes",
            #[cfg(feature = "test-harness")]
            Harness::Testbed => "testbed",
        }
    }

    /// The harness named `s`, when it has a built adapter.
    pub fn parse(s: &str) -> Option<Harness> {
        Harness::ALL.into_iter().find(|h| h.name() == s)
    }
}

impl fmt::Display for Harness {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_parse_back_and_are_unique() {
        for h in Harness::ALL {
            assert_eq!(Harness::parse(h.name()), Some(h));
            assert_eq!(h.to_string(), h.name());
        }
        assert_eq!(Harness::parse("cursor"), None);
        let mut names: Vec<&str> = Harness::ALL.iter().map(|h| h.name()).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), Harness::ALL.len());
    }
}
