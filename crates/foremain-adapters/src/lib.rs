//! Per-harness adapters (design 4.2): a harness's hook input in, a core
//! [`Event`](foremain_core::event::Event) out; a core
//! [`Outcome`](foremain_core::event::Outcome) in, that harness's output and
//! exit code out. Adapters translate; they decide no policy.
//!
//! Built: Claude Code. The Codex CLI adapter lands in phase 3 and the others
//! after it (design 17).

pub mod claude_code;

/// What a hook prints and how it exits.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Rendered {
    /// Standard output.
    pub stdout: String,
    /// Standard error.
    pub stderr: String,
    /// Exit code.
    pub exit: u8,
}

/// The harnesses `foremain hook --harness <h>` accepts, and whether each has
/// an adapter yet.
pub const HARNESSES: &[(&str, bool)] = &[
    ("claude-code", true),
    ("codex", false),
    ("gemini", false),
    ("cursor", false),
    ("opencode", false),
    ("pi", false),
    ("hermes", false),
];
