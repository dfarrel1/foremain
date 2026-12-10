//! [`Harness`]: the one list of harnesses with a built adapter, by name.
//! What foremAIn knows about each lives with its adapter
//! (`foremain-adapters`); this crate knows only which harnesses exist, so
//! the pure core, the bus and the commands name them the same way.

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
    /// A test-only harness that speaks Claude Code's hook format; it exists
    /// only with the `probe-harness` feature, to prove the adapter contract
    /// holds for a harness added the documented way.
    #[cfg(feature = "probe-harness")]
    Probe,
}

impl Harness {
    /// Every built harness, in the order help text lists them.
    #[cfg(not(feature = "probe-harness"))]
    pub const ALL: [Harness; 6] = [
        Harness::ClaudeCode,
        Harness::Codex,
        Harness::Gemini,
        Harness::Antigravity,
        Harness::Pi,
        Harness::Hermes,
    ];

    /// Every built harness and the test-only probe.
    #[cfg(feature = "probe-harness")]
    pub const ALL: [Harness; 7] = [
        Harness::ClaudeCode,
        Harness::Codex,
        Harness::Gemini,
        Harness::Antigravity,
        Harness::Pi,
        Harness::Hermes,
        Harness::Probe,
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
            #[cfg(feature = "probe-harness")]
            Harness::Probe => "probe",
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
