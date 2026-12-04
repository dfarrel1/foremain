//! Asks raised on other computers, as the bus carries them (design 11.1,
//! `foremain_core::ask_bus`): every computer posts its asks (`ask`) and
//! every answer or dismissal (`ask-resolved`), so one place can show and
//! resolve all of them.
//!
//! Each bus on this computer is read whole (every namespace, the newest
//! [`WINDOW`] bytes of each) and folded with the applied team directory, so
//! a resolution counts only from someone who may give it. A resolution is
//! posted on the bus and namespace its ask came on; the asking computer
//! applies it to its own ask file and delivers it on the session's next
//! turn.

use std::collections::BTreeMap;
use std::path::Path;

use foremain_core::ask_bus::{self, Folded, Kind};
use foremain_core::team::TeamDirectory;

/// Bytes read from the end of each namespace file.
pub const WINDOW: u64 = 512 * 1024;

/// One folded ask and the bus it came on.
#[derive(Debug, Clone)]
pub struct Remote {
    /// The bus name.
    pub bus: String,
    /// The ask as the bus says it stands.
    pub folded: Folded,
}

/// The team directory this computer applied (`converged/team/directory.json`
/// under the foremAIn config directory), when there is one.
pub fn directory(config_dir: &Path) -> Option<TeamDirectory> {
    let p = config_dir
        .join("converged")
        .join(foremain_core::converge::TEAM_DIRECTORY);
    let text = std::fs::read_to_string(p).ok()?;
    serde_json::from_str(&text).ok()
}

/// Every ask on every bus of this computer, by ask id. An ask seen on two
/// buses keeps the first bus in name order.
pub fn fold_all(
    env: &foremain_bus::env::Env,
    directory: Option<&TeamDirectory>,
) -> BTreeMap<String, Remote> {
    let mut out = BTreeMap::new();
    let Ok(buses) = crate::bus_watch::buses(env, &[], true) else {
        return out;
    };
    for name in buses {
        let Ok(layout) = foremain_bus::file::Layout::new(env, &name, false) else {
            continue;
        };
        let bus = foremain_bus::file::Bus::new(layout);
        let mut events = Vec::new();
        for ns in bus.namespaces().unwrap_or_default() {
            let size = bus.size(&ns).unwrap_or(0);
            let Ok((recs, _)) = bus.read(&ns, size.saturating_sub(WINDOW)) else {
                continue;
            };
            events.extend(
                recs.into_iter()
                    .map(|r| r.event)
                    .filter(|e| e.topic == ask_bus::TOPIC_ASK || e.topic == ask_bus::TOPIC_RESOLVED),
            );
        }
        for (id, folded) in ask_bus::fold_in(&events, directory) {
            out.entry(id).or_insert_with(|| Remote {
                bus: name.clone(),
                folded,
            });
        }
    }
    out
}

/// Answer or dismiss a remote ask: check that this computer's person may
/// ([`ask_bus::may_resolve`]), then post the resolution on the ask's bus
/// and namespace as `by` (`phone:<device-id>`, or a session). An option's
/// number is turned into its name first. Returns the event id.
pub fn resolve(
    env: &foremain_bus::env::Env,
    cwd: &Path,
    r: &Remote,
    kind: Kind,
    text: &str,
    by: &str,
    directory: Option<&TeamDirectory>,
) -> Result<String, String> {
    if !r.folded.open() {
        return Err(format!("ask {} is already resolved", r.folded.ask.id));
    }
    let o = foremain_bus::ops::open(env, cwd, Some(&r.bus)).map_err(|e| format!("{e:#}"))?;
    ask_bus::may_resolve(
        &r.folded.ask,
        kind,
        &r.folded.ns,
        &o.identity.owner,
        &o.identity.party,
        directory,
    )
    .map_err(|e| format!("ask {}: {e}", r.folded.ask.id))?;
    let text = match kind {
        Kind::Answer => foremain_core::ask::resolve_answer(&r.folded.ask.to_ask(), text)?,
        Kind::Dismiss => text.to_owned(),
    };
    let now = foremain_core::time::Timestamp::from_unix(foremain_serve::unix_now()).to_string();
    let mut id = o.identity.clone();
    by.clone_into(&mut id.agent);
    if let Some(p) = by.split(':').next().filter(|_| by.contains(':')) {
        p.clone_into(&mut id.provider);
    }
    let ns = if r.folded.ns == foremain_core::bus::INTERNAL {
        String::new()
    } else {
        r.folded.ns.clone()
    };
    let ev = foremain_bus::ops::post(
        &o.bus,
        &id,
        &foremain_bus::ops::PostOpts {
            level: "info".into(),
            topic: ask_bus::TOPIC_RESOLVED.into(),
            ns,
            reference: r.folded.event_id.clone(),
            msg: ask_bus::resolution_event(&r.folded.ask.id, kind, &text, by, &now),
            force: true,
            // The person resolves it themselves, from their phone or
            // terminal: their decision, as a shared post requires.
            shared_ok: true,
            ..foremain_bus::ops::PostOpts::default()
        },
    )
    .map_err(|e| format!("{e:#}"))?;
    Ok(ev.id)
}
