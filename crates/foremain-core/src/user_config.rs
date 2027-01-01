//! The user config, `${XDG_CONFIG_HOME:-~/.config}/foremain/config.yaml`
//! (design 12, `user-config.v1`): one document, read once per command.
//!
//! Each feature area owns one top-level section. A reader asks for its
//! section by name and parses only that, so a malformed `fun:` cannot hide
//! a well-formed `serve:`. [`SECTIONS`] lists every section foremAIn reads;
//! [`UserConfig::unknown`] names the keys outside it, which `foremain doctor`
//! reports. The rule for a file that does not parse is one rule:
//! [`UserConfig::parse`] returns the error, and the caller either refuses
//! and exits 1 (a command the user ran) or logs the file and the error and
//! carries on with defaults (a hook, which must not fail a harness, and a
//! service, which must not stop); doctor reports it as its own check.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_norway::Value;

/// Every top-level key foremAIn reads from the user config, with the area
/// that reads it. Kept in name order.
pub const SECTIONS: &[(&str, &str)] = &[
    ("capacity", "sessions: which model a new session starts on"),
    ("context", "sessions: context-window ceilings per role"),
    (
        "coupling",
        "dag: what work shares, and how waits are observed",
    ),
    ("dag", "dag: the work graph's sources and approvals"),
    (
        "disk",
        "disk care: what is garbage, and whether the keeper cleans it",
    ),
    ("fleet", "fleet: the store, heartbeats and failover"),
    ("fun", "fun: the highest tier shown"),
    (
        "hunger",
        "hunger: the most machines, lanes and spend any level may use",
    ),
    (
        "hunt",
        "hunt: when the zombie hunter considers a session, window, process, claim or lease",
    ),
    (
        "inchworm",
        "hook: where the inchworm gate keeps its records",
    ),
    ("machine", "this computer's name on the bus and in sessions"),
    ("notify", "notifications: whether message text is included"),
    ("peripheral", "peripheral: how to run a command on each box"),
    ("placement", "hook: which work runs on which computer"),
    ("retention", "retention: how many days of state are kept"),
    ("review", "review: the scheduled inchworm review"),
    (
        "room",
        "room: whether the keeper removes folders whose lease has ended",
    ),
    ("security", "doctor: whether home isolation is required"),
    (
        "serve",
        "serve: the phone server's address, origin and push",
    ),
    ("sessions", "sessions: machines, accounts, terminal and bus"),
    ("status", "status: the efforts file, focus and repositories"),
    ("team", "team: the membership check"),
    ("wait_in_turn", "hook: the wait-in-turn guard"),
    (
        "waits",
        "waits: whether the record is kept and who is told of a wait",
    ),
];

/// The user config document. Sections are kept as written and parsed by
/// the area that owns them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UserConfig {
    doc: Option<Value>,
}

/// The published shape of `config.yaml`: every section is optional, and a
/// section's keys are the owning area's to define.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct UserConfigFile {
    /// Sessions: which model a new session starts on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub capacity: Option<serde_json::Value>,
    /// Sessions: context-window ceilings per role.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<serde_json::Value>,
    /// Dag: what work shares, and how waits are observed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coupling: Option<serde_json::Value>,
    /// Dag: the work graph's sources and approvals.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dag: Option<serde_json::Value>,
    /// Disk care: what is garbage, and whether the keeper cleans it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disk: Option<serde_json::Value>,
    /// Fleet: the store, heartbeats and failover.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fleet: Option<serde_json::Value>,
    /// Fun: the highest tier shown.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fun: Option<serde_json::Value>,
    /// Hunger: the most machines, lanes and spend any level may use.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hunger: Option<serde_json::Value>,
    /// Hunt: when the zombie hunter considers a session, window, process,
    /// claim or lease.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hunt: Option<serde_json::Value>,
    /// Hook: where the inchworm gate keeps its records.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inchworm: Option<serde_json::Value>,
    /// This computer's name on the bus and in sessions.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
    /// Notifications: whether message text is included.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notify: Option<serde_json::Value>,
    /// Peripheral: how to run a command on each box.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub peripheral: Option<serde_json::Value>,
    /// Hook: which work runs on which computer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub placement: Option<serde_json::Value>,
    /// Retention: how many days of state are kept.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retention: Option<serde_json::Value>,
    /// Review: the scheduled inchworm review.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review: Option<serde_json::Value>,
    /// Room: whether the keeper removes folders whose lease has ended.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub room: Option<serde_json::Value>,
    /// Doctor: whether home isolation is required.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub security: Option<serde_json::Value>,
    /// Serve: the phone server's address, origin and push.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub serve: Option<serde_json::Value>,
    /// Sessions: machines, accounts, terminal and bus.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sessions: Option<serde_json::Value>,
    /// Status: the efforts file, focus and repositories.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<serde_json::Value>,
    /// Team: the membership check.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub team: Option<serde_json::Value>,
    /// Hook: the wait-in-turn guard.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wait_in_turn: Option<serde_json::Value>,
    /// Waits: whether the record is kept and who is told of a wait.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waits: Option<serde_json::Value>,
}

impl UserConfig {
    /// The config in `text`. Empty text (or a missing file, read as empty)
    /// is the empty config. `Err` names why the text is not a YAML mapping.
    pub fn parse(text: &str) -> Result<UserConfig, String> {
        if text.trim().is_empty() {
            return Ok(UserConfig::default());
        }
        let v: Value = serde_norway::from_str(text).map_err(|e| e.to_string())?;
        match v {
            Value::Null => Ok(UserConfig::default()),
            Value::Mapping(_) => Ok(UserConfig { doc: Some(v) }),
            _ => Err("the top level is not a mapping of section names".to_owned()),
        }
    }

    /// The whole document; `Null` when empty.
    pub fn doc(&self) -> &Value {
        self.doc.as_ref().unwrap_or(&Value::Null)
    }

    /// One section as written; `None` when absent.
    pub fn section(&self, name: &str) -> Option<&Value> {
        self.doc.as_ref()?.get(name)
    }

    /// One section parsed as `T`; `Ok(None)` when absent, `Err` naming the
    /// section when it does not have `T`'s shape.
    pub fn parse_section<T: for<'de> Deserialize<'de>>(
        &self,
        name: &str,
    ) -> Result<Option<T>, String> {
        self.section(name)
            .map(|v| serde_norway::from_value(v.clone()).map_err(|e| format!("{name}: {e}")))
            .transpose()
    }

    /// Top-level keys foremAIn does not read, in file order.
    pub fn unknown(&self) -> Vec<String> {
        let Some(Value::Mapping(m)) = &self.doc else {
            return Vec::new();
        };
        m.keys()
            .map(|k| match k {
                Value::String(s) => s.clone(),
                other => serde_norway::to_string(other)
                    .unwrap_or_default()
                    .trim()
                    .to_owned(),
            })
            .filter(|k| !SECTIONS.iter().any(|(s, _)| s == k))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_and_null_are_the_empty_config() {
        assert_eq!(UserConfig::parse("").unwrap(), UserConfig::default());
        assert_eq!(UserConfig::parse("  \n").unwrap(), UserConfig::default());
        assert_eq!(UserConfig::parse("~\n").unwrap(), UserConfig::default());
        assert!(UserConfig::default().section("serve").is_none());
    }

    #[test]
    fn a_file_that_is_not_a_mapping_is_an_error() {
        assert!(UserConfig::parse("serve: [unclosed").is_err());
        assert!(UserConfig::parse("- a\n- b\n").is_err());
        assert!(UserConfig::parse("just text").is_err());
    }

    #[test]
    fn a_bad_section_does_not_hide_a_good_one() {
        #[derive(Deserialize, Debug, PartialEq)]
        struct Fun {
            max_tier: String,
        }
        #[derive(Deserialize, Debug, PartialEq)]
        struct Retention {
            days: u32,
        }
        let c = UserConfig::parse("fun: [1, 2]\nretention:\n  days: 30\n").unwrap();
        assert!(
            c.parse_section::<Fun>("fun")
                .unwrap_err()
                .starts_with("fun: ")
        );
        assert_eq!(
            c.parse_section::<Retention>("retention").unwrap(),
            Some(Retention { days: 30 })
        );
        assert_eq!(c.parse_section::<Retention>("team").unwrap(), None);
    }

    #[test]
    fn unknown_names_the_keys_no_area_reads() {
        let c = UserConfig::parse("serve: {}\nsevre: {}\nmachine: a\n1: x\n").unwrap();
        assert_eq!(c.unknown(), vec!["sevre".to_owned(), "1".to_owned()]);
    }

    #[test]
    fn sections_are_in_name_order_and_match_the_published_shape() {
        let names: Vec<&str> = SECTIONS.iter().map(|(n, _)| *n).collect();
        let mut sorted = names.clone();
        sorted.sort_unstable();
        assert_eq!(names, sorted, "keep SECTIONS in name order");
        let schema = serde_json::to_value(schemars::schema_for!(UserConfigFile)).unwrap();
        let props: Vec<&str> = schema["properties"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            props, names,
            "SECTIONS and UserConfigFile name the same sections"
        );
    }
}
