//! Per-harness adapters (design 4.2): a harness's hook input in, a core
//! [`Event`](foremain_core::event::Event) out; a core
//! [`Outcome`](foremain_core::event::Outcome) in, that harness's output and
//! exit code out. Adapters translate; they decide no policy.
//!
//! Built: Claude Code, Codex CLI, pi, Hermes, Gemini CLI and Antigravity
//! (`agy`). The others follow (design 17).

pub mod antigravity;
pub mod claude_code;
pub mod codex;
mod common;
pub mod files;
pub mod gemini;
pub mod harness;
pub mod hermes;
pub mod pi;
pub mod t3code;
#[cfg(feature = "test-harness")]
pub mod testbed;
pub mod transcripts;

pub use files::{
    FileChange, FileState, FileWiring, NoteFn, Place, Refused, Scope, Status, Step, WiredFile,
    WithoutRepository,
};
pub use harness::{
    DeliveryFormat, DeliveryHook, DrivenTurn, Harness, HarnessExt, HarnessSpec, LoopTurn, PLANNED,
    ReviewTurn, TranscriptDir, TranscriptKind, TranscriptRoots, Wiring, parse_named, program_for,
    spec, startable,
};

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
