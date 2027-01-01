//! Section `waits` of the user config (54.6).

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;

/// Section `waits`. Without it nothing is kept by the keeper and nobody is
/// told anything.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// The keeper keeps the record in its pass.
    pub keeper: bool,
    /// Whoever keeps the record also tells, on `sessions.bus`. Needs
    /// `keeper`: telling once by hand would leave the rest untold. On one
    /// machine of a fleet only: every machine sees the same waits.
    pub tell: bool,
    /// The lead's address on the bus: `session:<id>`, `track:<name>` or
    /// `agent:<name>`.
    pub lead: Option<String>,
    /// The address of each machine's keeper; the lead's where none is given.
    pub keepers: BTreeMap<String, String>,
    /// Folders of files laid out for a look.
    pub looks: Vec<Looks>,
    /// Queues of work kept as a list.
    pub queues: Vec<Queue>,
}

/// A folder where each file waits for a look (kind `look`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Looks {
    /// What the source is called in every wait.
    pub name: String,
    /// The folder; a path may begin with `~/`.
    pub folder: String,
    /// The file with the names already looked at, one on a line, each with
    /// the UTC time of the look after a tab when it is known.
    pub looked: String,
    /// Who looks, an address on the bus; the lead when not given.
    #[serde(default)]
    pub by: Option<String>,
}

/// A list where each entry waits to be started (kind `start`) until the
/// folder of results has something of its name.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Queue {
    /// What the source is called in every wait.
    pub name: String,
    /// The list: the first word of each line is an entry's name.
    pub list: String,
    /// The folder of results: `<name>` or `<name>.<anything>`.
    pub results: String,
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
        if self.tell && !self.keeper {
            return Err("waits.tell needs waits.keeper: the keeper's pass tells".into());
        }
        let lead = self.lead.iter().map(|a| ("waits.lead".to_owned(), a));
        let keepers = self
            .keepers
            .iter()
            .map(|(m, a)| (format!("waits.keepers.{m}"), a));
        let looks = self
            .looks
            .iter()
            .filter_map(|l| Some((format!("waits.looks {}", l.name), l.by.as_ref()?)));
        let mut names = BTreeSet::new();
        for n in self
            .looks
            .iter()
            .map(|l| &l.name)
            .chain(self.queues.iter().map(|q| &q.name))
        {
            if !names.insert(n) {
                return Err(format!("waits: two sources are called {n:?}"));
            }
        }
        for (key, a) in lead.chain(keepers).chain(looks) {
            if !is_address(a) {
                return Err(format!(
                    "{key}: {a:?} is not session:<id>, track:<name> or agent:<name>"
                ));
            }
        }
        Ok(())
    }
}
