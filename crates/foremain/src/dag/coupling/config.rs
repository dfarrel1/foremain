//! `coupling` in the user config (design 51.9).

use std::collections::BTreeMap;

use foremain_workgraph::coupling::{Settings, SubKind, Substrate};
use foremain_workgraph::signals::LockRule;
use serde::Deserialize;

/// `coupling` in `${XDG_CONFIG_HOME}/foremain/config.yaml`. With none of it
/// set, pull requests, the bus and `uses` are still read.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Whether the keeper observes and learns [default true].
    pub enabled: Option<bool>,
    /// The prior chance of a block per hour, by kind.
    pub priors: BTreeMap<SubKind, f64>,
    /// The chance of a block below which work is separable [default 0.10].
    pub separable_below: Option<f64>,
    /// The share of an item's remaining hours its expected wait must reach
    /// to hold it (51.8) [default 0.5].
    pub hold_above: Option<f64>,
    /// `on`: a held item gets no `start` card; `shadow`: it is shown and
    /// starts anyway [default shadow].
    pub hold: Option<HoldMode>,
    /// Folders that are each one component, such as `crates/*`.
    pub components: Vec<String>,
    /// A path or glob of a schema, and the name nodes that read it write in
    /// `uses`, as `schema:<name>`.
    pub schemas: BTreeMap<String, String>,
    /// Git branches whose commits record a lock being taken and released.
    pub locks: Vec<LockSource>,
    /// JSON-lines files of blocks seen by other tools.
    pub events: Vec<String>,
}

/// Whether holds take effect (51.8).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HoldMode {
    /// Holds are shown and logged; the item starts.
    Shadow,
    /// A held item gets no `start` card.
    On,
}

/// Where a lock's history is and how its commits are read.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LockSource {
    /// An absolute path on this machine, or `owner/repo` on GitHub.
    pub repo: String,
    /// The branch.
    pub branch: String,
    /// The commit subject of a holder refused or asking, with the groups
    /// `lock` and `holder`.
    pub wait: String,
    /// The commit subject of a holder taking the lock, with the same groups.
    pub take: String,
}

impl LockSource {
    /// What its offset is kept under.
    pub fn key(&self) -> String {
        format!("{}:{}", self.repo, self.branch)
    }

    /// Its folder, when it is on this machine.
    pub fn folder(&self) -> Option<&std::path::Path> {
        Some(std::path::Path::new(&self.repo)).filter(|p| p.is_absolute())
    }

    /// Its patterns, compiled.
    pub fn rule(&self) -> Result<LockRule, String> {
        LockRule::new(&self.wait, &self.take).map_err(|e| format!("{}: {e}", self.key()))
    }
}

impl Config {
    /// Read the section's value; every refusal names the key.
    pub fn parse(v: serde_json::Value) -> Result<Config, String> {
        let c: Config = serde_json::from_value(v).map_err(|e| e.to_string())?;
        let chance = |what: &str, p: f64| {
            if p > 0.0 && p < 1.0 {
                Ok(())
            } else {
                Err(format!("{what}: {p} is not between 0 and 1"))
            }
        };
        for (k, p) in &c.priors {
            chance(&format!("priors: {k}"), *p)?;
        }
        if let Some(p) = c.separable_below {
            chance("separable_below", p)?;
        }
        if let Some(h) = c.hold_above
            && !(h.is_finite() && h > 0.0)
        {
            return Err(format!("hold_above: {h} is not above 0"));
        }
        for l in &c.locks {
            l.rule().map_err(|e| format!("locks: {e}"))?;
            if l.folder().is_none() && l.repo.split('/').count() != 2 {
                return Err(format!(
                    "locks: {:?} is neither an absolute path nor <owner>/<repo>",
                    l.repo
                ));
            }
        }
        Ok(c)
    }

    /// Whether the keeper observes and learns.
    pub fn enabled(&self) -> bool {
        self.enabled.unwrap_or(true)
    }

    /// `hold_above`, or its default.
    pub fn hold_above(&self) -> f64 {
        self.hold_above
            .unwrap_or(foremain_workgraph::hold::HOLD_ABOVE)
    }

    /// Whether holds take effect.
    pub fn holds(&self) -> bool {
        self.hold == Some(HoldMode::On)
    }

    /// The model's settings: the defaults with what is set here over them.
    pub fn settings(&self) -> Settings {
        let mut s = Settings::default();
        s.priors.extend(&self.priors);
        if let Some(p) = self.separable_below {
            s.separable_below = p;
        }
        s
    }

    /// The component and schema substrates a changed file belongs to.
    pub fn found_in(&self, repo: &str, file: &str) -> Vec<Substrate> {
        let parts = self
            .components
            .iter()
            .filter_map(|c| component_of(c, file))
            .map(|c| Substrate {
                kind: SubKind::Component,
                name: format!("{repo}:{c}"),
            });
        let schemas = self
            .schemas
            .iter()
            .filter(|(p, _)| foremain_workgraph::coupling::paths_meet(p, file))
            .map(|(_, name)| Substrate {
                kind: SubKind::Schema,
                name: name.clone(),
            });
        parts.chain(schemas).collect()
    }
}

/// The component a file is in: its leading folders, when they match the
/// rule folder by folder (`*` is any one folder).
fn component_of(rule: &str, file: &str) -> Option<String> {
    let rule: Vec<&str> = rule.trim_matches('/').split('/').collect();
    let file: Vec<&str> = file.split('/').collect();
    let inside =
        file.len() > rule.len() && rule.iter().zip(&file).all(|(r, f)| *r == "*" || r == f);
    inside.then(|| file[..rule.len()].join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn settings_lie_over_the_defaults_and_bad_ones_are_named() {
        let c = Config::parse(json!({
            "priors": {"lock": 0.3},
            "separable_below": 0.2,
        }))
        .unwrap();
        assert!(c.enabled());
        let s = c.settings();
        assert_eq!(s.priors[&SubKind::Lock], 0.3);
        assert_eq!(s.priors[&SubKind::Path], SubKind::Path.prior_rate());
        assert_eq!(s.separable_below, 0.2);
        let refused = |v| Config::parse(v).unwrap_err();
        assert!(refused(json!({"prior": {}})).contains("unknown field `prior`"));
        assert_eq!(
            refused(json!({"priors": {"path": 1.5}})),
            "priors: path: 1.5 is not between 0 and 1"
        );
        let lock = json!({"repo": "acme/locks", "branch": "log", "wait": "(", "take": "x"});
        assert!(refused(json!({"locks": [lock]})).starts_with("locks: acme/locks:log: wait: "));
    }

    #[test]
    fn hold_is_shadow_unless_turned_on_and_its_share_is_above_zero() {
        let read = |t: &str| Config::parse(serde_norway::from_str(t).unwrap());
        assert!(!Config::default().holds());
        assert!(!read("hold: shadow").unwrap().holds());
        // A plain `on` in the config file is the word, not a boolean.
        let c = read("hold: on\nhold_above: 0.8").unwrap();
        assert!(c.holds());
        assert_eq!(c.hold_above(), 0.8);
        assert_eq!(Config::default().hold_above(), 0.5);
        assert_eq!(
            read("hold_above: 0").unwrap_err(),
            "hold_above: 0 is not above 0"
        );
    }

    #[test]
    fn a_file_names_its_component_and_its_schema() {
        let c = Config::parse(json!({
            "components": ["crates/*", "ops/roles/*/"],
            "schemas": {"schemas/api/**": "api"},
        }))
        .unwrap();
        let of = |f: &str| -> Vec<String> {
            c.found_in("acme/app", f)
                .iter()
                .map(ToString::to_string)
                .collect()
        };
        assert_eq!(
            of("crates/web/src/lib.rs"),
            ["component:acme/app:crates/web"]
        );
        assert_eq!(
            of("ops/roles/dns/tasks.yml"),
            ["component:acme/app:ops/roles/dns"]
        );
        assert_eq!(of("schemas/api/v1.json"), ["schema:api"]);
        assert_eq!(of("crates/README.md"), Vec::<String>::new());
    }
}
