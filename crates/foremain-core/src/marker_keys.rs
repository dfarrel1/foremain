//! The repo-marker keys the hook handlers read.
//!
//! This reads only the flat keys the guards and nudges need, from either
//! marker version: `.foremain.yaml` (version 2, design 8.2) or the version 1
//! `.claude/agent-workflow.yaml`, read until 1.0, through the one marker
//! reader in [`crate::marker`]. A version 2 marker with keys this version
//! does not know (written for a newer foremAIn) keeps the keys it knows and
//! names the rest in `ignored_keys`. When a marker does not parse at all the
//! repo still counts as marked and the guards keep their defaults, because a
//! hook must answer; `foremain config show` reports the parse error.

use crate::marker::{Effective, v1_defaults};

/// The marker keys the handlers use, with design defaults applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkerKeys {
    /// `master_readonly` (default true).
    pub master_readonly: bool,
    /// Worktree directory relative to the main worktree (`worktrees_dir`;
    /// default `.foremain/worktrees`, or `.claude/worktrees` for version 1).
    pub worktrees_dir: String,
    /// Track record directory (`tracker_dir`; default `.foremain/tracks`
    /// for version 2, `docs/project/active-work` for version 1).
    pub tracker_dir: String,
    /// The container-VM guard (`policies.container_vm: refuse`, or version 1
    /// `container_vm_guard: on`), when the marker sets it.
    pub container_vm: Option<bool>,
    /// The agent-reference guard mode word (`policies.agent_refs`, or
    /// version 1 `agent_refs`), when the marker sets it.
    pub agent_refs: Option<String>,
    /// The tab-title context (`policies.tab_title: on`).
    pub tab_title: bool,
    /// The trunk branch (`trunk`; default `main`).
    pub trunk: String,
    /// The repo's check command (`check`), empty for none.
    pub check: String,
    /// The check's time limit (`check_timeout`), as written.
    pub check_timeout: String,
    /// Why the marker did not load, with its fix; the keys above are then
    /// the defaults.
    pub load_error: Option<String>,
    /// Top-level keys of a version 2 marker this version does not know and
    /// ignored; the other keys still apply.
    pub ignored_keys: Vec<String>,
    /// No marker file: the version 1 defaults were inferred from the repo's
    /// version 1 track records. Set by the caller that infers it.
    pub inferred: bool,
}

/// Which marker file a repo carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkerVersion {
    /// `.foremain.yaml`.
    V2,
    /// `.claude/agent-workflow.yaml`.
    V1,
}

impl MarkerVersion {
    /// The marker's path relative to a worktree root.
    pub fn rel_path(self) -> &'static str {
        match self {
            MarkerVersion::V2 => crate::marker::MARKER_V2,
            MarkerVersion::V1 => crate::marker::MARKER_V1,
        }
    }
}

fn truthy(v: &str) -> bool {
    matches!(
        v.to_ascii_lowercase().as_str(),
        "on" | "true" | "yes" | "1" | "refuse"
    )
}

impl MarkerKeys {
    /// Read the keys from a marker's text.
    pub fn parse(text: &str, version: MarkerVersion) -> Self {
        let (strict, ignored_keys) = match version {
            MarkerVersion::V2 => match Effective::from_v2_lenient(text) {
                Ok((e, ignored)) => (Ok(e), ignored),
                Err(e) => (Err(e), Vec::new()),
            },
            MarkerVersion::V1 => (Effective::from_v1(text), Vec::new()),
        };
        // A marker that does not load still marks the repo: the guards keep
        // their defaults (main checkout read-only) and the error is shown.
        let (eff, load_error) = match strict {
            Ok(e) => (e, None),
            Err(err) => {
                let mut e = Effective::defaults();
                if version == MarkerVersion::V1 {
                    e.tracker_dir = v1_defaults::TRACKER_DIR.into();
                    e.worktrees_dir = v1_defaults::WORKTREES_DIR.into();
                }
                (e, Some(err.to_string()))
            }
        };
        let policy = |k: &str| eff.policies.get(k).cloned();
        MarkerKeys {
            master_readonly: eff.master_readonly,
            worktrees_dir: eff.worktrees_dir.trim_end_matches('/').to_owned(),
            tracker_dir: eff.tracker_dir.clone(),
            container_vm: policy("container_vm").map(|v| truthy(&v)),
            agent_refs: policy("agent_refs"),
            tab_title: policy("tab_title").is_some_and(|v| truthy(&v)),
            load_error,
            ignored_keys,
            inferred: false,
            trunk: eff.trunk.clone(),
            check: eff.check.clone(),
            check_timeout: eff.check_timeout.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v1_flat_keys() {
        let m = MarkerKeys::parse(
            "version: 1\nworktrees_dir: wt/ # comment\nmaster_readonly: false\nagent_refs: strict\ncontainer_vm_guard: on\n",
            MarkerVersion::V1,
        );
        assert!(!m.master_readonly);
        assert_eq!(m.worktrees_dir, "wt");
        assert_eq!(m.agent_refs.as_deref(), Some("strict"));
        assert_eq!(m.container_vm, Some(true));
        assert_eq!(m.tracker_dir, "docs/project/active-work");
    }

    #[test]
    fn v2_policies_block() {
        let m = MarkerKeys::parse(
            "schema_version: 2\ntrunk: main\npolicies:\n  container_vm: refuse\n  agent_refs: \"on\"\n  tab_title: on\ncheck: cargo test\n",
            MarkerVersion::V2,
        );
        assert!(m.master_readonly);
        assert_eq!(m.container_vm, Some(true));
        assert_eq!(m.agent_refs.as_deref(), Some("on"));
        assert!(m.tab_title);
        assert_eq!(m.tracker_dir, ".foremain/tracks");
        assert_eq!(m.worktrees_dir, ".foremain/worktrees");
        assert_eq!(m.trunk, "main");
        assert_eq!(m.check, "cargo test");
    }

    #[test]
    fn a_marker_that_does_not_parse_keeps_the_defaults() {
        let m = MarkerKeys::parse("master_readonly: [unclosed\n", MarkerVersion::V1);
        assert!(m.master_readonly);
        assert_eq!(m.worktrees_dir, ".claude/worktrees");
        assert!(m.load_error.is_some());
        let m = MarkerKeys::parse("schema_version: 2\ntrunk: [\n", MarkerVersion::V2);
        assert!(m.master_readonly);
        assert!(m.load_error.is_some());
    }

    #[test]
    fn unknown_v2_keys_are_ignored_and_known_keys_kept() {
        let m = MarkerKeys::parse(
            "schema_version: 2\nmaster_readonly: false\nworktrees_dir: wt\npolicies:\n  agent_refs: strict\nbogus: 1\n",
            MarkerVersion::V2,
        );
        assert!(m.load_error.is_none());
        assert!(!m.master_readonly);
        assert_eq!(m.worktrees_dir, "wt");
        assert_eq!(m.agent_refs.as_deref(), Some("strict"));
        assert_eq!(m.ignored_keys, ["bogus"]);
    }
}
