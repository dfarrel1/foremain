//! The test-only seventh harness (refactor plan step A5): a harness that
//! speaks Claude Code's hook format, added the documented way (one
//! `Harness` arm in foremain-core, this module with its `SPEC`, one arm in
//! `harness::spec`). Built only with the `probe-harness` feature; the
//! adapter contract tests run over it with that feature on.

use foremain_core::event::{Event, EventKind, Outcome};

use crate::Rendered;

/// The harness name on the command line.
pub const HARNESS: &str = foremain_core::harness::Harness::Probe.name();

/// What foremAIn knows about the probe.
pub const SPEC: crate::HarnessSpec = crate::HarnessSpec {
    harness: foremain_core::harness::Harness::Probe,
    program: "probe",
    target_version: None,
    pre_tool_matcher: Some(crate::claude_code::PRE_TOOL_MATCHER),
    parse_input,
    render,
    parsed_tools,
    transcript: None,
    skills_dir: None,
    scratch_root: None,
    config_dir: None,
    launch: None,
    project_instructions: &["AGENTS.md"],
};

/// The probe's hook input: Claude Code's format.
pub fn parse_input(kind: EventKind, input: &str) -> Result<Event, String> {
    crate::claude_code::parse_input(kind, input)
}

/// The probe's output: Claude Code's format.
pub fn render(kind: EventKind, outcome: &Outcome) -> Rendered {
    crate::claude_code::render(kind, outcome)
}

/// The tools the probe turns into a command or a file write.
pub fn parsed_tools() -> Vec<&'static str> {
    crate::claude_code::parsed_tools()
}

#[cfg(test)]
mod tests {
    use crate::{Harness, HarnessExt as _, spec};

    #[test]
    fn the_contract_runs_over_the_probe() {
        assert_eq!(Harness::ALL.len(), 7);
        assert!(Harness::ALL.contains(&Harness::Probe));
        assert_eq!(spec(Harness::Probe).harness, Harness::Probe);
        assert_eq!(Harness::parse("probe"), Some(Harness::Probe));
        assert_eq!(Harness::Probe.program(), "probe");
    }
}
