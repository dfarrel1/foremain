//! Section `waits` of the user config (54.6).

use std::collections::BTreeMap;

use serde::Deserialize;

/// Section `waits`. Without it nothing is kept by the keeper and nobody is
/// told anything.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// The keeper keeps the record in its pass.
    pub keeper: bool,
    /// Whoever keeps the record also tells, on `sessions.bus`. On one
    /// machine of a fleet only: every machine sees the same waits.
    pub tell: bool,
    /// The lead's address on the bus: `session:<id>`, `track:<name>` or
    /// `agent:<name>`.
    pub lead: Option<String>,
    /// The address of each machine's keeper; the lead's where none is given.
    pub keepers: BTreeMap<String, String>,
}

/// Whether `a` is an address on the bus.
pub fn is_address(a: &str) -> bool {
    ["session:", "track:", "agent:"]
        .iter()
        .any(|p| a.strip_prefix(p).is_some_and(|n| !n.trim().is_empty()))
}

impl Config {
    /// The first thing wrong with it.
    pub fn check(&self) -> Result<(), String> {
        if self.tell && self.lead.is_none() {
            return Err("waits.tell needs waits.lead, the lead's address on the bus".into());
        }
        let lead = self.lead.iter().map(|a| ("waits.lead".to_owned(), a));
        let keepers = self
            .keepers
            .iter()
            .map(|(m, a)| (format!("waits.keepers.{m}"), a));
        for (key, a) in lead.chain(keepers) {
            if !is_address(a) {
                return Err(format!(
                    "{key}: {a:?} is not session:<id>, track:<name> or agent:<name>"
                ));
            }
        }
        Ok(())
    }
}
