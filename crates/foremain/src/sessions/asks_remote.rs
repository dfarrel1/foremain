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
/// under the foremAIn config directory): `None` only when there is no such
/// file. A file that does not read, does not parse or has problems is an
/// error naming it, so the bus's asks are never folded without the
/// directory's check of who may resolve them.
pub fn directory(config_dir: &Path) -> Result<Option<TeamDirectory>, String> {
    let p = config_dir
        .join("converged")
        .join(foremain_core::converge::TEAM_DIRECTORY);
    let text = match std::fs::read_to_string(&p) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("team directory {}: {e}", p.display())),
    };
    let d: TeamDirectory =
        serde_json::from_str(&text).map_err(|e| format!("team directory {}: {e}", p.display()))?;
    let problems = d.problems();
    if !problems.is_empty() {
        return Err(format!(
            "team directory {}: {}",
            p.display(),
            problems.join("; ")
        ));
    }
    Ok(Some(d))
}

/// Every ask on every bus of this computer, by ask id. An ask seen on two
/// buses keeps the first bus in name order. A bus or namespace that cannot
/// be read is left out and said in `skipped`.
pub fn fold_all(
    env: &foremain_bus::env::Env,
    directory: Option<&TeamDirectory>,
    skipped: &mut Vec<String>,
) -> BTreeMap<String, Remote> {
    let mut out = BTreeMap::new();
    let buses = match crate::bus_watch::buses(env, &[], true) {
        Ok(b) => b,
        Err(e) => {
            skipped.push(format!("buses: {e:#}"));
            return out;
        }
    };
    for name in buses {
        let layout = match foremain_bus::file::Layout::new(env, &name, false) {
            Ok(l) => l,
            Err(e) => {
                skipped.push(format!("bus {name}: {e:#}"));
                continue;
            }
        };
        let bus = foremain_bus::file::Bus::new(layout);
        let namespaces = match bus.namespaces() {
            Ok(n) => n,
            Err(e) => {
                skipped.push(format!("bus {name}: {e:#}"));
                continue;
            }
        };
        let mut events = Vec::new();
        for ns in namespaces {
            let read = bus
                .size(&ns)
                .and_then(|size| bus.read(&ns, size.saturating_sub(WINDOW)));
            let recs = match read {
                Ok((recs, _)) => recs,
                Err(e) => {
                    skipped.push(format!("bus {name} namespace {ns}: {e:#}"));
                    continue;
                }
            };
            events.extend(
                recs.into_iter().map(|r| r.event).filter(|e| {
                    e.topic == ask_bus::TOPIC_ASK || e.topic == ask_bus::TOPIC_RESOLVED
                }),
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

/// The queue one page shows: this computer's open asks, less those the bus
/// says were resolved elsewhere, plus the open asks of other computers
/// that this computer holds no file for; in queue order. A remote entry
/// carries `remote: {bus, ns}` so the page can say where it came from.
pub fn queue(
    local: &[foremain_core::ask::Ask],
    remote: &BTreeMap<String, Remote>,
) -> Vec<serde_json::Value> {
    use foremain_core::ask::{Ask, AskStatus};
    let mut all: Vec<(Ask, Option<&Remote>)> = local
        .iter()
        .filter(|a| a.status == AskStatus::Open)
        .filter(|a| remote.get(&a.id).is_none_or(|r| r.folded.open()))
        .map(|a| (a.clone(), None))
        .collect();
    all.extend(
        remote
            .values()
            .filter(|r| r.folded.open() && !local.iter().any(|a| a.id == r.folded.ask.id))
            .map(|r| (r.folded.ask.to_ask(), Some(r))),
    );
    all.sort_by(|a, b| foremain_core::ask::queue_order(&a.0, &b.0));
    all.into_iter()
        .map(|(a, r)| {
            let mut v = serde_json::to_value(&a).unwrap_or_default();
            if let (Some(r), Some(o)) = (r, v.as_object_mut()) {
                o.insert(
                    "remote".into(),
                    serde_json::json!({ "bus": r.bus, "ns": r.folded.ns }),
                );
            }
            v
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use foremain_core::ask::{self, Ask, AskStatus};
    use foremain_core::bus::Event;

    fn ask(id: &str, session: &str) -> Ask {
        let mut a = ask_bus::AskSummary {
            schema: ask_bus::ASK_SCHEMA.into(),
            id: id.into(),
            harness: "codex".into(),
            session_id: session.into(),
            session: session.into(),
            machine: "host-b".into(),
            repo: None,
            raised_at: "2026-12-04T10:00:00Z".into(),
            title: "Ship it?".into(),
            why: String::new(),
            options: vec![ask::AskOption {
                name: "yes".into(),
                consequence: String::new(),
                recommended: true,
            }],
            if_silent: String::new(),
            route: foremain_core::team::Route::default(),
            owner: Some("person-a".into()),
            party: Some("party-a".into()),
            truncated: false,
        }
        .to_ask();
        a.status = AskStatus::Open;
        a
    }

    fn event(id: &str, topic: &str, msg: String) -> Event {
        Event {
            v: 2,
            id: id.into(),
            ts: format!("2026-12-04T10:00:0{}Z", id.len()),
            level: "info".into(),
            topic: topic.into(),
            msg,
            owner: "person-a".into(),
            party: "party-a".into(),
            provider: "codex".into(),
            session_id: "s".into(),
            host: "host-b".into(),
            ..Event::default()
        }
    }

    fn remote(events: &[Event]) -> BTreeMap<String, Remote> {
        ask_bus::fold_in(events, None)
            .into_iter()
            .map(|(id, folded)| {
                (
                    id,
                    Remote {
                        bus: "team".into(),
                        folded,
                    },
                )
            })
            .collect()
    }

    #[test]
    fn directory_is_none_only_when_absent() {
        let t = tempfile::tempdir().unwrap();
        assert_eq!(directory(t.path()), Ok(None));
        let dir = t.path().join("converged");
        let file = dir.join(foremain_core::converge::TEAM_DIRECTORY);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "{ not json").unwrap();
        let e = directory(t.path()).unwrap_err();
        assert!(e.contains("directory.json"), "{e}");
    }

    #[test]
    fn queue_shows_other_computers_asks_until_resolved_anywhere() {
        let b = ask("m1-bsess000", "bsess000");
        let local = ask("m0-asess000", "asess000");
        let mut evs = vec![
            event("e1", ask_bus::TOPIC_ASK, ask_bus::ask_event(&b)),
            event("e2", ask_bus::TOPIC_ASK, ask_bus::ask_event(&local)),
        ];
        let q = queue(std::slice::from_ref(&local), &remote(&evs));
        let ids: Vec<&str> = q.iter().map(|v| v["id"].as_str().unwrap()).collect();
        assert_eq!(ids.len(), 2, "{q:?}");
        let rb = q.iter().find(|v| v["id"] == "m1-bsess000").unwrap();
        assert_eq!(rb["remote"]["ns"], "internal");
        let ra = q.iter().find(|v| v["id"] == "m0-asess000").unwrap();
        assert!(
            ra.get("remote").is_none(),
            "a local ask is shown from its file"
        );

        // Answered from another phone: both leave the queue.
        evs.push(event(
            "e33",
            ask_bus::TOPIC_RESOLVED,
            ask_bus::resolution_event(
                "m1-bsess000",
                Kind::Answer,
                "yes",
                "phone:x",
                "2026-12-04T10:01:00Z",
            ),
        ));
        evs.push(event(
            "e444",
            ask_bus::TOPIC_RESOLVED,
            ask_bus::resolution_event(
                "m0-asess000",
                Kind::Dismiss,
                "no",
                "phone:x",
                "2026-12-04T10:01:00Z",
            ),
        ));
        assert_eq!(queue(&[local], &remote(&evs)).len(), 0);
    }
}
