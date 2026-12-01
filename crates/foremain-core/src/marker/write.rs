//! Writing markers: converting a version 1 marker to `.foremain.yaml`, the
//! marker `foremain adopt` writes, and the ignore lines it adds. Reading and
//! validating are in the parent module.

use super::{Effective, MARKER_V1, MarkerError, MarkerV1, parse_err, v2_defaults};

/// The result of converting a version 1 marker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Migration {
    /// The `.foremain.yaml` text.
    pub text: String,
    /// Version 1 keys not carried over, each with the reason.
    pub dropped: Vec<String>,
}

/// Convert a version 1 marker to `.foremain.yaml` text. Paths are written
/// out even when they were version 1 defaults, because version 2 defaults
/// differ: the records stay exactly where they are.
pub fn migrate(v1_text: &str) -> Result<Migration, MarkerError> {
    let e = Effective::from_v1(v1_text)?;
    let raw: MarkerV1 = serde_norway::from_str::<Option<MarkerV1>>(v1_text)
        .map_err(|er| parse_err(MARKER_V1, &er))?
        .unwrap_or_default();
    let mut dropped = Vec::new();
    if raw.roles_dir.is_some() {
        dropped.push(
            "roles_dir: role prompts are not part of foremAIn (`work role` was dropped)".to_owned(),
        );
    }
    if let Some(g) = &raw.master_guard {
        dropped.push(format!(
            "master_guard: {g}: foremAIn's post-checkout hook only warns; hooks never change the working tree"
        ));
    }
    let mut text = String::from(
        "# foremAIn repo marker; see `foremain config show` for every key and its default.\n",
    );
    text.push_str("schema_version: 2\n");
    text.push_str(&format!("trunk: {}\n", yaml_scalar(&e.trunk)));
    text.push_str(&format!("tracker_dir: {}\n", yaml_scalar(&e.tracker_dir)));
    text.push_str(&format!(
        "worktrees_dir: {}\n",
        yaml_scalar(&e.worktrees_dir)
    ));
    if !e.bus.is_empty() {
        text.push_str(&format!("bus: {}\n", yaml_scalar(&e.bus)));
    }
    text.push_str(&format!("master_readonly: {}\n", e.master_readonly));
    if !e.records.is_empty() {
        text.push_str("records:\n");
        for (kind, dir) in &e.records {
            text.push_str(&format!("  {kind}: {}\n", yaml_scalar(dir)));
        }
    }
    if !e.policies.is_empty() {
        text.push_str("policies:\n");
        for (name, value) in &e.policies {
            text.push_str(&format!("  {name}: {}\n", yaml_scalar(value)));
        }
    }
    Ok(Migration { text, dropped })
}

/// A string as a YAML scalar, quoted only when it must be.
pub fn yaml_scalar(s: &str) -> String {
    let doc = crate::yaml::to_string(&crate::yaml::Node::Map(vec![(
        crate::yaml::Node::str("k"),
        crate::yaml::Node::str(s),
    )]));
    doc.trim_end_matches('\n')
        .strip_prefix("k: ")
        .unwrap_or(s)
        .to_owned()
}

/// Inputs to the `.foremain.yaml` that `foremain adopt` writes.
#[derive(Debug, Clone, Default)]
pub struct AdoptOptions {
    /// Trunk (detected from `origin/HEAD` by the caller), default `main`.
    pub trunk: Option<String>,
    /// Named bus.
    pub bus: Option<String>,
    /// Main-worktree guards on.
    pub master_readonly: bool,
}

/// The `.foremain.yaml` that `foremain adopt` writes.
pub fn adopt_marker(o: &AdoptOptions) -> String {
    let mut text = String::from(
        "# foremAIn repo marker; see `foremain config show` for every key and its default.\n",
    );
    text.push_str("schema_version: 2\n");
    text.push_str(&format!(
        "trunk: {}\n",
        yaml_scalar(o.trunk.as_deref().unwrap_or(v2_defaults::TRUNK))
    ));
    text.push_str(&format!("tracker_dir: {}\n", v2_defaults::TRACKER_DIR));
    text.push_str(&format!("worktrees_dir: {}\n", v2_defaults::WORKTREES_DIR));
    if let Some(b) = &o.bus {
        text.push_str(&format!("bus: {}\n", yaml_scalar(b)));
    }
    text.push_str(&format!("master_readonly: {}\n", o.master_readonly));
    text
}

/// The lines `foremain adopt` adds to `.gitignore` (or `.git/info/exclude`
/// with `--local`): runtime state foremAIn writes inside a repo.
pub fn ignore_lines(e: &Effective) -> Vec<String> {
    vec![format!("{}/", e.worktrees_dir)]
}

#[cfg(test)]
mod tests {
    use super::super::*;

    #[test]
    fn migration_keeps_records_where_they_are() {
        let m = migrate("version: 1\nroles_dir: ops/roles\nbus: team-x\nmaster_guard: revert\nmaster_readonly: true\n").unwrap();
        assert_eq!(
            m.text,
            "# foremAIn repo marker; see `foremain config show` for every key and its default.\nschema_version: 2\ntrunk: main\ntracker_dir: docs/project/active-work\nworktrees_dir: .claude/worktrees\nbus: team-x\nmaster_readonly: true\n"
        );
        assert_eq!(m.dropped.len(), 2);
        let e = Effective::from_v2(&m.text).unwrap();
        let v1 = Effective::from_v1("version: 1\nbus: team-x\n").unwrap();
        assert_eq!(
            (e.tracker_dir, e.worktrees_dir, e.bus, e.trunk),
            (v1.tracker_dir, v1.worktrees_dir, v1.bus, v1.trunk)
        );
    }

    #[test]
    fn v1_record_dirs_are_read_as_records_and_migrated() {
        let v1 = "version: 1\nadr_dir: decisions\nfindings_dir: ./notes/f/\n";
        let e = Effective::from_v1(v1).unwrap();
        assert_eq!(e.get("records.adr_dir").as_deref(), Some("decisions"));
        assert_eq!(e.get("records.findings_dir").as_deref(), Some("notes/f"));
        assert!(e.set.contains(&"records".to_owned()));
        assert!(Effective::from_v1("adr_dir: ../out\n").is_err());
        assert_eq!(
            Effective::from_v1("version: 1\n")
                .unwrap()
                .get("records.adr_dir"),
            None
        );
        let m = migrate(v1).unwrap();
        assert!(
            m.text
                .ends_with("records:\n  adr_dir: decisions\n  findings_dir: notes/f\n"),
            "{}",
            m.text
        );
        let v2 = Effective::from_v2(&m.text).unwrap();
        assert_eq!(v2.records, e.records);
    }

    #[test]
    fn adopt_marker_parses_back() {
        let text = adopt_marker(&AdoptOptions {
            trunk: Some("trunk".into()),
            bus: Some("b".into()),
            master_readonly: true,
        });
        let e = Effective::from_v2(&text).unwrap();
        assert_eq!((e.trunk.as_str(), e.bus.as_str()), ("trunk", "b"));
        assert_eq!(ignore_lines(&e), vec![".foremain/worktrees/".to_owned()]);
        assert_eq!(yaml_scalar("yes"), "\"yes\"");
    }

    #[test]
    fn v1_guard_keys_map_to_policies_and_migrate() {
        let e =
            Effective::from_v1("version: 1\ncontainer_vm_guard: on\nagent_refs: strict\n").unwrap();
        assert_eq!(e.get("policies.container_vm").as_deref(), Some("refuse"));
        assert_eq!(e.get("policies.agent_refs").as_deref(), Some("strict"));
        assert!(e.set.iter().any(|k| k == "policies"));
        let e = Effective::from_v1("container_vm_guard: true\nagent_refs: refuse\n").unwrap();
        assert_eq!(e.get("policies.container_vm").as_deref(), Some("refuse"));
        assert_eq!(e.get("policies.agent_refs").as_deref(), Some("refuse"));
        let e = Effective::from_v1("container_vm_guard: off\nagent_refs: off\n").unwrap();
        assert_eq!(e.get("policies.container_vm").as_deref(), Some("off"));
        assert_eq!(e.get("policies.agent_refs").as_deref(), Some("off"));
        let m = migrate("version: 1\ncontainer_vm_guard: on\n").unwrap();
        assert!(
            m.text.contains("policies:\n  container_vm: refuse\n"),
            "{}",
            m.text
        );
        // The migrated text loads as version 2 with the same policy.
        let v2 = Effective::from_v2(&m.text).unwrap();
        assert_eq!(v2.get("policies.container_vm").as_deref(), Some("refuse"));
    }
}
