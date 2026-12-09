//! What foremAIn knows about each [`Harness`], through [`HarnessExt`], so
//! callers match exhaustively instead of comparing strings with a default
//! arm. The harness list itself is `foremain_core::harness::Harness`.
//!
//! A `Harness` value is always a built adapter. Harnesses that `foremain
//! run` can start but that have no adapter yet are in [`PLANNED`].

use std::path::{Path, PathBuf};

use foremain_core::event::{EventKind, Outcome};

use crate::{Rendered, antigravity, claude_code, codex, gemini, hermes, pi};

pub use foremain_core::harness::Harness;

/// Harnesses with no adapter yet, and the program `foremain run` starts for
/// each (design 17, phase 12).
pub const PLANNED: &[(&str, &str)] = &[
    ("cursor", "cursor-agent"),
    ("opencode", "opencode"),
    ("aider", "aider"),
];

/// Which reader understands a harness's own session files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TranscriptKind {
    /// Claude Code's `projects/<dir>/<id>.jsonl`.
    Claude,
    /// Codex CLI rollout files.
    Codex,
    /// pi session files.
    Pi,
}

/// What foremAIn knows about a harness's adapter.
pub trait HarnessExt: Copy {
    /// The program `foremain run <harness>` starts by default.
    fn program(self) -> &'static str;
    /// The harness version whose hook format the adapter targets, where the
    /// adapter names one.
    fn target_version(self) -> Option<&'static str>;
    /// The harness's hook input for `kind` as a core event.
    fn parse_input(
        self,
        kind: EventKind,
        input: &str,
    ) -> Result<foremain_core::event::Event, String>;
    /// An outcome in the harness's output format for `kind`.
    fn render(self, kind: EventKind, outcome: &Outcome) -> Rendered;
    /// The pre-tool matcher the harness's wiring carries; `None` for pi,
    /// whose extension forwards every tool call.
    fn pre_tool_matcher(self) -> Option<&'static str>;
    /// The tool names the adapter turns into a shell command or a file
    /// write.
    fn parsed_tools(self) -> Vec<&'static str>;
    /// The reader for the harness's own session files; `None` where
    /// foremAIn has no reader yet (design 4.5).
    fn transcript(self) -> Option<TranscriptKind>;
    /// The user skills directory foremAIn copies its skills into; `None` for
    /// Claude Code (its plugin loads `skills/` in place) and Hermes.
    fn skills_dir(self, home: &Path) -> Option<PathBuf>;
    /// The harness's per-session temp root, where it has one: Claude Code's
    /// `${CLAUDE_CODE_TMPDIR:-/tmp}/claude-<uid>`. `env` looks a variable up.
    fn scratch_root(self, env: &dyn Fn(&str) -> Option<String>, uid: u32) -> Option<PathBuf>;
}

impl HarnessExt for Harness {
    fn program(self) -> &'static str {
        match self {
            Harness::ClaudeCode => "claude",
            Harness::Codex => "codex",
            Harness::Gemini => "gemini",
            Harness::Antigravity => "agy",
            Harness::Pi => "pi",
            Harness::Hermes => "hermes",
        }
    }

    fn target_version(self) -> Option<&'static str> {
        match self {
            Harness::ClaudeCode => None,
            Harness::Codex => Some(codex::TARGET_VERSION),
            Harness::Gemini => Some(gemini::TARGET_VERSION),
            Harness::Antigravity => Some(antigravity::TARGET_VERSION),
            Harness::Pi => Some(pi::TARGET_VERSION),
            Harness::Hermes => Some(hermes::TARGET_VERSION),
        }
    }

    fn parse_input(
        self,
        kind: EventKind,
        input: &str,
    ) -> Result<foremain_core::event::Event, String> {
        match self {
            Harness::ClaudeCode => claude_code::parse_input(kind, input),
            Harness::Codex => codex::parse_input(kind, input),
            Harness::Gemini => gemini::parse_input(kind, input),
            Harness::Antigravity => antigravity::parse_input(kind, input),
            Harness::Pi => pi::parse_input(kind, input),
            Harness::Hermes => hermes::parse_input(kind, input),
        }
    }

    fn render(self, kind: EventKind, outcome: &Outcome) -> Rendered {
        match self {
            Harness::ClaudeCode => claude_code::render(kind, outcome),
            Harness::Codex => codex::render(kind, outcome),
            Harness::Gemini => gemini::render(kind, outcome),
            Harness::Antigravity => antigravity::render(kind, outcome),
            Harness::Pi => pi::render(kind, outcome),
            Harness::Hermes => hermes::render(kind, outcome),
        }
    }

    fn pre_tool_matcher(self) -> Option<&'static str> {
        match self {
            Harness::ClaudeCode => Some(claude_code::PRE_TOOL_MATCHER),
            Harness::Codex => Some(codex::PRE_TOOL_MATCHER),
            Harness::Gemini => Some(gemini::PRE_TOOL_MATCHER),
            Harness::Antigravity => Some(antigravity::PRE_TOOL_MATCHER),
            Harness::Pi => None,
            Harness::Hermes => Some(hermes::TOOL_MATCHER),
        }
    }

    fn parsed_tools(self) -> Vec<&'static str> {
        match self {
            Harness::ClaudeCode => claude_code::parsed_tools(),
            Harness::Codex => codex::parsed_tools(),
            Harness::Gemini => gemini::parsed_tools(),
            Harness::Antigravity => antigravity::parsed_tools(),
            Harness::Pi => pi::parsed_tools(),
            Harness::Hermes => hermes::parsed_tools(),
        }
    }

    fn transcript(self) -> Option<TranscriptKind> {
        match self {
            Harness::ClaudeCode => Some(TranscriptKind::Claude),
            Harness::Codex => Some(TranscriptKind::Codex),
            Harness::Pi => Some(TranscriptKind::Pi),
            Harness::Gemini | Harness::Antigravity | Harness::Hermes => None,
        }
    }

    fn skills_dir(self, home: &Path) -> Option<PathBuf> {
        match self {
            Harness::Antigravity => Some(home.join(".gemini/config/skills")),
            Harness::Codex | Harness::Gemini | Harness::Pi => Some(home.join(".agents/skills")),
            Harness::ClaudeCode | Harness::Hermes => None,
        }
    }

    fn scratch_root(self, env: &dyn Fn(&str) -> Option<String>, uid: u32) -> Option<PathBuf> {
        match self {
            Harness::ClaudeCode => {
                let base = env("CLAUDE_CODE_TMPDIR")
                    .filter(|v| !v.is_empty())
                    .unwrap_or_else(|| "/tmp".into());
                Some(Path::new(&base).join(format!("claude-{uid}")))
            }
            Harness::Codex
            | Harness::Gemini
            | Harness::Antigravity
            | Harness::Pi
            | Harness::Hermes => None,
        }
    }
}

/// The harness named `s`, or why there is none: a planned adapter is
/// designed, not built; any other name is unknown.
pub fn parse_named(s: &str) -> Result<Harness, String> {
    Harness::parse(s).ok_or_else(|| {
        let planned = PLANNED.iter().any(|(n, _)| *n == s);
        if planned {
            format!("the {s} adapter is designed, not built")
        } else {
            format!(
                "unknown harness '{s}'; built: {}",
                Harness::ALL.map(Harness::name).join(", ")
            )
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_round_trip_and_planned_ones_are_not_harnesses() {
        for h in Harness::ALL {
            assert_eq!(Harness::parse(h.name()), Some(h));
            assert_eq!(parse_named(h.name()), Ok(h));
            assert_eq!(h.to_string(), h.name());
        }
        for (n, _) in PLANNED {
            assert_eq!(Harness::parse(n), None);
            assert!(parse_named(n).unwrap_err().contains("designed, not built"));
        }
        assert!(parse_named("nope").unwrap_err().contains("unknown harness"));
    }

    #[test]
    fn every_harness_renders_a_refusal_and_no_allow() {
        use foremain_core::guard::{GuardId, Refusal};
        let refused = Outcome {
            refusal: Some(Refusal {
                guard: GuardId::DestructiveGit,
                what: "x".into(),
                text: "Refused: x".into(),
            }),
            ..Outcome::default()
        };
        for h in Harness::ALL {
            let r = h.render(EventKind::ToolBefore, &refused);
            let blocks = r.exit == 2 || r.stdout.contains("\"deny\"");
            assert!(blocks, "{h}: a refusal must block: {r:?}");
            for kind in EventKind::ALL {
                let quiet = h.render(kind, &Outcome::default());
                for bad in ["\"allow\"", "\"approve\"", "permissionDecision"] {
                    assert!(
                        !quiet.stdout.contains(bad),
                        "{h} {kind:?}: {}",
                        quiet.stdout
                    );
                }
                assert_ne!(
                    quiet.stdout.trim(),
                    "{}",
                    "{h} {kind:?}: `{{}}` is a refusal in agy"
                );
            }
        }
    }

    #[test]
    fn scratch_root_only_for_claude_code() {
        let env = |k: &str| (k == "CLAUDE_CODE_TMPDIR").then(|| "/t".to_owned());
        assert_eq!(
            Harness::ClaudeCode.scratch_root(&env, 501),
            Some(PathBuf::from("/t/claude-501"))
        );
        let none = |_: &str| None;
        assert_eq!(
            Harness::ClaudeCode.scratch_root(&none, 0),
            Some(PathBuf::from("/tmp/claude-0"))
        );
        for h in Harness::ALL
            .into_iter()
            .filter(|h| *h != Harness::ClaudeCode)
        {
            assert_eq!(h.scratch_root(&env, 1), None);
        }
    }

    #[test]
    fn matchers_and_parsed_tools_agree() {
        for h in Harness::ALL {
            let tools = h.parsed_tools();
            assert!(!tools.is_empty(), "{h}");
            if let Some(m) = h.pre_tool_matcher() {
                let alts: Vec<&str> = m
                    .trim_start_matches("^(")
                    .trim_end_matches(")$")
                    .split('|')
                    .collect();
                for t in tools {
                    assert!(alts.contains(&t), "{h}: {t} not in {m}");
                }
            }
        }
    }
}
