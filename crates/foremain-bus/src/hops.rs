//! Hops of a bus event (design 26.1, coordination): one line per thing that
//! happens to an event on this computer, so `foremain otel flush` can show
//! one trace per event across every machine and person it reached.
//!
//! | Hop | Written by | When |
//! |---|---|---|
//! | `post` | `foremain bus post`, the MCP server, asks and claims | the event is appended to this computer's file |
//! | `relay` | `abusd` | an event from another computer is verified and appended, or refused |
//! | `deliver` | the delivery hook | the event is put into a session's context |
//! | `ack` | `foremain bus ack` | an acknowledgement is appended; its trace is the acknowledged event's |
//!
//! A line carries identifiers, classes and times, never the message text
//! (design 26.2). Writing fails open: a full disk, a missing directory or a
//! read-only home never changes what happens to the event. The file is kept
//! near [`CAP`] bytes; past it the older half is dropped.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::env::Env;

/// The spool is kept near this size.
pub const CAP: u64 = 4 * 1024 * 1024;

/// What happened to the event at this hop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Hop {
    /// Appended here by its writer.
    Post,
    /// Arrived from another computer.
    Relay,
    /// Put into a session's context.
    Deliver,
    /// Acknowledged.
    Ack,
}

impl Hop {
    /// The span name's word.
    pub fn word(self) -> &'static str {
        match self {
            Hop::Post => "post",
            Hop::Relay => "relay",
            Hop::Deliver => "deliver",
            Hop::Ack => "ack",
        }
    }
}

/// One hop, metadata only.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HopLine {
    /// When, Unix nanoseconds.
    pub ts_ns: u64,
    /// The hop.
    pub hop: Option<Hop>,
    /// `accepted` or `refused`.
    pub outcome: String,
    /// Why it was refused, as a class (`unknown-signer`, `not-a-member`,
    /// `bad-signature`, `bad-line`, `other`); never free text.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
    /// The event's id.
    pub event_id: String,
    /// The event it answers or acknowledges.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ref_id: String,
    /// Namespace.
    pub ns: String,
    /// Bus.
    pub bus: String,
    /// Topic.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub topic: String,
    /// The party of who acted at this hop (the poster, the relaying
    /// computer, the receiving session's person, the acknowledger).
    pub party: String,
    /// Their handle.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub owner: String,
    /// The session acting, when a session acts.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub session: String,
    /// Its harness.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub harness: String,
    /// This computer.
    pub machine: String,
    /// The party that wrote the event.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub origin_party: String,
    /// The person who wrote the event.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub origin_owner: String,
}

/// The refusal class of a verification error's text: what a hop line may
/// carry instead of the text.
pub fn reason_class(error: &str) -> &'static str {
    if error.contains("unknown signer") {
        "unknown-signer"
    } else if error.contains("is not a member") || error.contains("signed by party") {
        "not-a-member"
    } else if error.contains("signature") {
        "bad-signature"
    } else if error.contains("line") || error.contains("ts") || error.contains("level") {
        "bad-line"
    } else {
        "other"
    }
}

/// `${XDG_STATE_HOME}/foremain/otel/bus-hops.jsonl`, the file
/// `foremain otel flush` reads.
pub fn path(env: &Env) -> Option<PathBuf> {
    env.paths()
        .app(foremain_sys::paths::Base::State, "foremain")
        .ok()
        .map(|d| d.join("otel").join("bus-hops.jsonl"))
}

/// The same file, from a bus's state directory
/// (`${XDG_STATE_HOME}/agent-bus`), for code that holds a bus and not an
/// environment.
pub fn path_for_bus_state(bus_state: &std::path::Path) -> Option<PathBuf> {
    bus_state
        .parent()
        .map(|s| s.join("foremain").join("otel").join("bus-hops.jsonl"))
}

/// Append one hop to `path`; errors are dropped, as in [`record`].
pub fn record_to(path: &std::path::Path, line: &HopLine) {
    let Ok(text) = serde_json::to_string(line) else {
        return;
    };
    let _ = foremain_sys::fsx::append_line(path, &text, CAP);
}

/// Append one hop next to a bus; errors are dropped, as in [`record`].
pub fn record_for_bus(bus: &crate::file::Bus, line: &HopLine) {
    if let Some(p) = path_for_bus_state(&bus.layout.state) {
        record_to(&p, line);
    }
}

/// Unix nanoseconds now.
pub fn now_ns() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX))
}

/// Append one hop. Never fails: an error is dropped, because a hop record
/// must not change what happens to the event.
pub fn record(env: &Env, line: &HopLine) {
    let Some(p) = path(env) else { return };
    let Ok(text) = serde_json::to_string(line) else {
        return;
    };
    let _ = foremain_sys::fsx::append_line(&p, &text, CAP);
}

/// The hop line of an event this computer holds: ids, namespace, bus,
/// topic and who wrote it.
pub fn of_event(ev: &foremain_core::bus::Event, hop: Hop, machine: &str) -> HopLine {
    HopLine {
        ts_ns: now_ns(),
        hop: Some(hop),
        outcome: "accepted".into(),
        reason: String::new(),
        event_id: ev.id.clone(),
        ref_id: ev.ref_id.clone(),
        ns: if ev.ns.is_empty() {
            foremain_core::bus::INTERNAL.into()
        } else {
            ev.ns.clone()
        },
        bus: ev.bus.clone(),
        topic: if ev.topic.is_empty() {
            "update".into()
        } else {
            ev.topic.clone()
        },
        party: ev.party.clone(),
        owner: ev.owner.clone(),
        session: ev.session_id.clone(),
        harness: ev.provider.clone(),
        machine: machine.to_owned(),
        origin_party: ev.party.clone(),
        origin_owner: ev.owner.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hop_line_never_carries_the_message() {
        let ev = foremain_core::bus::Event {
            v: 2,
            id: "01J".into(),
            msg: "MARKER-secret-text".into(),
            cwd: "~/MARKER-path".into(),
            host: "MARKER-host".into(),
            ..foremain_core::bus::Event::default()
        };
        let text = serde_json::to_string(&of_event(&ev, Hop::Post, "m")).unwrap();
        assert!(!text.contains("MARKER"), "{text}");
    }

    #[test]
    fn refusals_become_classes() {
        assert_eq!(reason_class("unknown signer k_1"), "unknown-signer");
        assert_eq!(
            reason_class("party c is not a member of shared/x"),
            "not-a-member"
        );
        assert_eq!(reason_class("signature does not verify"), "bad-signature");
    }

    #[test]
    fn recording_fails_open() {
        let d = tempfile::tempdir().unwrap();
        // A file where the directory should be: the write fails, quietly.
        std::fs::write(d.path().join("foremain"), "x").unwrap();
        let env = Env::from_pairs([
            ("HOME", d.path().to_string_lossy().into_owned()),
            ("XDG_STATE_HOME", d.path().to_string_lossy().into_owned()),
        ]);
        record(&env, &HopLine::default());
        let ok = tempfile::tempdir().unwrap();
        let env = Env::from_pairs([
            ("HOME", ok.path().to_string_lossy().into_owned()),
            ("XDG_STATE_HOME", ok.path().to_string_lossy().into_owned()),
        ]);
        record(&env, &HopLine::default());
        assert!(path(&env).unwrap().exists());
    }
}
