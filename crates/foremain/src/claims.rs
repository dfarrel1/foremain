//! Claims on the bus from the CLI (design 20.2): `track pickup` posts a
//! `claim` take for the track and its paths, `track release` posts the
//! release, and pickup and the session-start track context warn about other
//! people's claims on the same paths. The format and the fold are
//! `foremain_core::claim`; this module reads and posts bus files.
//!
//! A claim goes on the team space when the machine has a team and the
//! person approved posting there (`FOREMAIN_BUS_SHARED=1`), else on
//! `internal`, where only the person's own machines see it.

use std::collections::BTreeMap;
use std::path::Path;

use foremain_bus::Env;
use foremain_bus::ops::{self, Opened};
use foremain_core::bus::INTERNAL;
use foremain_core::claim::{self, Claim, Held, Overlap};

use crate::sessions::ask_sync;

/// The bus claims travel on for one repository.
#[derive(Debug)]
pub struct ClaimBus {
    opened: Opened,
    team_ns: Option<String>,
    shared_ok: bool,
}

impl ClaimBus {
    /// The repository's declared bus, `None` when it declares none, or an
    /// error when the bus or the team directory is present and does not read.
    pub fn open(env: &Env, dir: &Path) -> Result<Option<ClaimBus>, String> {
        let Some(opened) = ask_sync::open(env, dir)? else {
            return Ok(None);
        };
        Ok(Some(ClaimBus {
            opened,
            team_ns: ask_sync::team(env)?.map(|t| t.ns),
            shared_ok: ops::shared_approved(env),
        }))
    }

    /// From the `track` commands' variables.
    pub fn from_vars(
        vars: &BTreeMap<String, String>,
        dir: &Path,
    ) -> Result<Option<ClaimBus>, String> {
        ClaimBus::open(
            &Env::from_pairs(vars.iter().map(|(k, v)| (k.as_str(), v.as_str()))),
            dir,
        )
    }

    /// Who holds each subject, from `internal` and the team space.
    pub fn held(&self) -> BTreeMap<String, Held> {
        let mut namespaces = vec![INTERNAL.to_owned()];
        namespaces.extend(self.team_ns.clone());
        let events = ask_sync::events(&self.opened, &namespaces);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX));
        claim::fold_at(&events, now)
    }

    /// This reader's handle and party.
    pub fn me(&self) -> (String, String) {
        (
            self.opened.identity.owner.clone(),
            self.opened.config.party.clone(),
        )
    }

    /// Post a claim. Returns the namespace it went on and, when it stayed
    /// on `internal` although there is a team, why.
    pub fn post(&self, c: &Claim) -> Result<(String, Option<String>), String> {
        let (ns, note) = match (&self.team_ns, self.shared_ok) {
            (Some(t), true) => (t.clone(), None),
            (Some(t), false) => (
                INTERNAL.to_owned(),
                Some(format!(
                    "posted on internal only: teammates read {t}, and posting there needs the person's approval\n  fix: run it with {}=1 in the person's own terminal",
                    ops::SHARED_VARS[0]
                )),
            ),
            (None, _) => (INTERNAL.to_owned(), None),
        };
        let o = ops::PostOpts {
            topic: claim::TOPIC.into(),
            ns: ns.clone(),
            msg: claim::claim_event(c),
            force: true,
            shared_ok: self.shared_ok,
            ..ops::PostOpts::default()
        };
        ops::post(&self.opened.bus, &self.opened.identity, &o).map_err(|e| format!("{e:#}"))?;
        Ok((ns, note))
    }

    /// Other people's claims overlapping `paths`.
    pub fn overlaps(&self, paths: &[String]) -> Vec<Overlap> {
        let (owner, party) = self.me();
        claim::overlaps(&self.held(), paths, &owner, &party)
    }
}

/// The track a branch works on, for the session-start warning.
pub fn context_warnings(env: &Env, dir: &Path, paths: &[String]) -> Vec<String> {
    if paths.is_empty() {
        return vec![];
    }
    match ClaimBus::open(env, dir) {
        Ok(b) => b.map_or_default(|b| b.overlaps(paths).iter().map(Overlap::warning).collect()),
        Err(e) => vec![format!("claims were not read: {e}")],
    }
}
