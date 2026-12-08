//! The team directory as applied, the team link, and the reload of
//! trust.json and the directory while the daemon runs.

use crate::core::{
    DaemonConfig, Machine, Trust, check_not_writable_by_others, config_dir, load_team_directory,
    load_trust, lock, merged_trust,
};
use crate::lane::{LaneCtx, Shared, start_carrier};
use crate::net::ZenohTransport;
use crate::tls;
use anyhow::Result;
use foremain_core::team::TeamView;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;

/// The team as this computer last applied it: the directory's view for
/// this party, the authority bundle, and the bytes they came from.
pub(crate) struct TeamState {
    name: String,
    directory: std::path::PathBuf,
    pub(crate) view: Option<TeamView>,
    pub(crate) bundle: tls::TeamBundle,
    pub(crate) bundle_path: std::path::PathBuf,
    /// The directory file's bytes, to notice a change.
    seen: Option<Vec<u8>>,
}

impl TeamState {
    pub(crate) fn plan(&self, cfg: &DaemonConfig) -> Result<Option<tls::SessionPlan>> {
        match &self.view {
            None => Ok(None),
            Some(v) => tls::team_plan(cfg, v, &self.bundle, &self.bundle_path),
        }
    }

    /// The parties of the team lanes: the directory's members, or only this
    /// party while it is not a member.
    pub(crate) fn parties(&self, own: &str) -> Vec<String> {
        match &self.view {
            Some(v) if v.member => v.parties.clone(),
            _ => vec![own.to_owned()],
        }
    }

    /// `abusd check`'s team section. Returns the number of problems.
    pub(crate) fn check(&self, cfg: &DaemonConfig) -> Result<usize> {
        let mut problems = 0;
        println!("team {}:", self.name);
        println!("  directory {}", self.directory.display());
        match &self.view {
            None => {
                println!("  not applied yet (no directory file); the team space carries nothing");
            }
            Some(v) if !v.member => {
                println!("  this party is not a member; the team space carries nothing");
            }
            Some(v) => {
                println!("  space   shared/{}", v.space);
                println!("  members {}", v.parties.join(" "));
                for p in &self.bundle.problems {
                    println!("  PROBLEM {p}");
                    problems += 1;
                }
            }
        }
        if let Some(plan) = self.plan(cfg)? {
            println!("session {}:", plan.label());
            println!("  listen  {}", dash(&plan.listen));
            println!("  connect {}", dash(&plan.connect));
            println!("  allow   common names: {}", dash(&plan.subjects));
        }
        Ok(problems)
    }
}

fn dash(v: &[String]) -> String {
    if v.is_empty() {
        "-".into()
    } else {
        v.join(" ")
    }
}

/// Reads the team directory named in abusd.json and works out this party's
/// view. A directory that cannot be applied is an error here; the running
/// daemon logs it and keeps what it applied before.
pub(crate) fn team_state(cfg: &DaemonConfig, m: &Machine) -> Result<Option<TeamState>> {
    let Some(t) = &cfg.team else { return Ok(None) };
    let directory = t.directory_path(&config_dir()?);
    let seen = std::fs::read(&directory).ok();
    let d = load_team_directory(&directory, &t.name)?;
    let view = d.map(|d| d.view(&m.party));
    // Without TLS the link trusts no authority, so there is no bundle.
    let bundle = match (&view, cfg.tls.config()) {
        (Some(v), Some(_)) => tls::team_bundle(v),
        _ => tls::TeamBundle {
            pem: String::new(),
            accepted: vec![],
            problems: vec![],
        },
    };
    Ok(Some(TeamState {
        name: t.name.clone(),
        directory,
        view,
        bundle,
        bundle_path: tls::team_bundle_path(&t.name)?,
        seen,
    }))
}

/// What decides whether the team link must be rebuilt: where it listens and
/// connects, whom it admits, and which authorities it trusts.
type LinkKey = Option<(Vec<String>, Vec<String>, Vec<String>, String)>;

pub(crate) fn link_key(plan: Option<&tls::SessionPlan>, bundle: &tls::TeamBundle) -> LinkKey {
    plan.map(|p| {
        (
            p.listen.clone(),
            p.connect.clone(),
            p.subjects.clone(),
            bundle.pem.clone(),
        )
    })
}

/// Replaces the team lanes' link session: stops the old one's tasks, closes
/// it (which drops every connection it held, a removed party's included),
/// then opens the new one, when there is one, and starts its carriers.
pub(crate) async fn relink(
    team_lanes: &[Arc<LaneCtx<ZenohTransport>>],
    shared: &Arc<Shared>,
    plan: Option<tls::SessionPlan>,
    bundle: &tls::TeamBundle,
    bundle_path: &std::path::Path,
) -> Result<()> {
    let mut old = None;
    for lc in team_lanes {
        let Some(slot) = &lc.team else { continue };
        for h in lock(&slot.tasks).drain(..) {
            h.abort();
        }
        let taken = slot
            .transport
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if taken.is_some() {
            old = taken;
        }
    }
    if let Some(t) = old {
        t.close().await;
    }
    let Some(p) = plan else { return Ok(()) };
    if p.root_ca.is_some() {
        tls::write_team_bundle(bundle_path, &bundle.pem)?;
    }
    // The old session's listener may take a moment to release its port.
    let start = std::time::Instant::now();
    let t = loop {
        match ZenohTransport::open(&p.listen, &p.connect, &p.zenoh).await {
            Ok(t) => break t,
            Err(e) if start.elapsed() < Duration::from_secs(15) => {
                eprintln!("abusd: team link: {e:#}; retrying");
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            Err(e) => return Err(e),
        }
    };
    for lc in team_lanes {
        let Some(slot) = &lc.team else { continue };
        *slot
            .transport
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(t.clone());
        let idx = lc.carriers.len();
        let handles = start_carrier(lc.clone(), shared.clone(), idx, t.clone(), None).await?;
        *lock(&slot.tasks) = handles;
    }
    Ok(())
}

/// One line saying what a team directory gave this computer, and which
/// parties left or joined since the last one applied.
pub(crate) fn team_summary(t: &TeamState, before: &[String]) -> String {
    let Some(v) = &t.view else {
        return format!(
            "team {}: no directory at {} yet; the team space carries nothing",
            t.name,
            t.directory.display()
        );
    };
    if !v.member {
        return format!(
            "team {}: applied directory; this party is not a member, so the team space carries nothing",
            t.name
        );
    }
    let mut line = format!(
        "team {}: applied directory; members {}; trusted keys {}",
        t.name,
        v.parties.join(","),
        v.trust.len()
    );
    let removed: Vec<&String> = before.iter().filter(|p| !v.parties.contains(p)).collect();
    let added: Vec<&String> = v
        .parties
        .iter()
        .filter(|p| !before.is_empty() && !before.contains(p))
        .collect();
    for (what, list) in [("removed", removed), ("added", added)] {
        if !list.is_empty() {
            line.push_str(&format!(
                "; {what} {}",
                list.iter()
                    .map(|s| s.as_str())
                    .collect::<Vec<_>>()
                    .join(",")
            ));
        }
    }
    for p in &t.bundle.problems {
        line.push_str(&format!("\n  team link leaves out {p}"));
    }
    line
}

/// Watches trust.json and the team directory and applies a change to both
/// without a restart: the trust every incoming event is verified against,
/// the team lanes' member parties, and the team link.
pub(crate) struct Reloader {
    pub(crate) trust_path: std::path::PathBuf,
    pub(crate) trust_bytes: Option<Vec<u8>>,
    pub(crate) file_trust: Trust,
    pub(crate) team: Option<TeamState>,
    pub(crate) applied_link: Option<LinkKey>,
    /// Ends the daemon when a machine leaves trust.json (design 39.5 C9).
    pub(crate) revoked: mpsc::UnboundedSender<String>,
}

/// The certificate names (`<party>.<machine>`) a trust file admits.
fn trusted_names(t: &Trust) -> std::collections::BTreeSet<String> {
    t.keys
        .values()
        .map(|e| format!("{}.{}", e.party, e.machine))
        .collect()
}

impl Reloader {
    pub(crate) async fn reload(
        &mut self,
        cfg: &DaemonConfig,
        team_lanes: &[Arc<LaneCtx<ZenohTransport>>],
        shared: &Arc<Shared>,
    ) {
        let mut changed = false;
        // Said once the new trust and members are in force, not when the
        // file is read: a reader of the log may act on it at once.
        let mut applied = None;
        let bytes = std::fs::read(&self.trust_path).ok();
        if bytes != self.trust_bytes {
            self.trust_bytes = bytes;
            match check_not_writable_by_others(&self.trust_path)
                .and_then(|()| load_trust(&self.trust_path))
            {
                Ok(t) => {
                    eprintln!(
                        "abusd: reloaded {}: {} key(s)",
                        self.trust_path.display(),
                        t.keys.len()
                    );
                    let now = trusted_names(&t);
                    let gone: Vec<String> = trusted_names(&self.file_trust)
                        .into_iter()
                        .filter(|n| !now.contains(n))
                        .collect();
                    self.file_trust = t;
                    changed = true;
                    if !gone.is_empty() {
                        // Signatures from the removed keys are refused from
                        // the trust swap below. The access control of the
                        // sessions this daemon opened still admits their
                        // certificate names, so a removed machine would go
                        // on receiving over its open session; the daemon
                        // exits and its unit restarts it with access control
                        // generated from the new trust.
                        eprintln!(
                            "abusd: trust.json no longer trusts {}; exiting so the restarted daemon's access control refuses them",
                            gone.join(" ")
                        );
                        let _ = self
                            .revoked
                            .send("reload (a machine left trust.json)".into());
                    }
                }
                Err(e) => eprintln!(
                    "abusd: {} changed but is not applied: {e:#}; keeping the trust applied before",
                    self.trust_path.display()
                ),
            }
        }
        if let Some(old) = &self.team {
            let bytes = std::fs::read(&old.directory).ok();
            if bytes != old.seen {
                let before = old.parties(&shared.machine.party);
                match team_state(cfg, &shared.machine) {
                    Ok(Some(new)) => {
                        applied = Some(team_summary(&new, &before));
                        self.team = Some(new);
                        changed = true;
                    }
                    Ok(None) => {}
                    Err(e) => {
                        eprintln!(
                            "abusd: team directory changed but is not applied: {e:#}; keeping the directory applied before"
                        );
                        if let Some(t) = self.team.as_mut() {
                            t.seen = bytes;
                        }
                    }
                }
            }
        }
        if !changed {
            return;
        }
        let view = self.team.as_ref().and_then(|t| t.view.as_ref());
        *shared
            .trust
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            merged_trust(&self.file_trust, view);
        let Some(ts) = &self.team else { return };
        let parties = ts.parties(&shared.machine.party);
        for lc in team_lanes {
            lc.parties
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone_from(&parties);
        }
        if let Some(line) = applied {
            eprintln!("abusd: {line}");
        }
        let plan = match ts.plan(cfg) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("abusd: team link not rebuilt: {e:#}");
                return;
            }
        };
        let key = link_key(plan.as_ref(), &ts.bundle);
        if self.applied_link.as_ref() == Some(&key) {
            return;
        }
        match relink(team_lanes, shared, plan, &ts.bundle, &ts.bundle_path).await {
            Ok(()) => {
                eprintln!("abusd: team {}: link rebuilt", ts.name);
                self.applied_link = Some(key);
            }
            Err(e) => eprintln!("abusd: team {}: link not rebuilt: {e:#}", ts.name),
        }
    }
}
