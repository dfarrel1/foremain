//! The agent bus event model (`bus-event.v2`) and its signatures.
//!
//! This is the wire contract shared by `foremain bus`, `abusd`, and today's
//! `abus` and `abusd`: an event is one JSON object on one line of a namespace
//! file, and between computers each line travels inside a signed
//! [`Envelope`]. Lines written here are byte-identical to the ones today's Go
//! `abus` writes (field order, omitted empty fields and Go's string
//! escaping), so either tool can read, sign and verify the other's lines.
//!
//! No I/O: time and randomness come in as arguments.

pub mod envelope;
pub mod event;
pub mod time;
pub mod ulid;

pub use envelope::{Envelope, Policy, Trust, TrustEntry, VerifyError, key_id, sign, verify};
pub use event::{
    Event, LineView, MAX_FUTURE_SECS, MAX_WIRE_LINE_BYTES, Me, check_wire_line, derived_id,
    legacy_prefix, line_id, line_topic, parse_line,
};

/// The namespace every bus has; the default.
pub const INTERNAL: &str = "internal";
/// Prefix of every shared namespace: `shared/<space>`.
pub const SHARED_PREFIX: &str = "shared/";
/// Root of every Zenoh key the daemons use.
pub const KEY_ROOT: &str = "agentbus/v1";
/// The `v` value this crate writes.
pub const FORMAT_VERSION: i64 = 2;
/// Largest `msg` accepted, in bytes.
pub const MAX_MSG_BYTES: usize = 2048;
/// Largest number of `to` entries accepted.
pub const MAX_RECIPIENTS: usize = 8;

/// Event levels.
pub const LEVELS: [&str; 3] = ["info", "warn", "urgent"];

/// Core topics. Any other name that passes [`valid_name`] is allowed.
pub const CORE_TOPICS: [&str; 7] = ["sync", "update", "issue", "claim", "ask", "answer", "ack"];

/// Rule for topics, spaces and parties, `^[a-z0-9][a-z0-9._-]{0,62}$`: safe
/// as one Zenoh key chunk.
pub fn valid_name(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 63
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter().all(|c| {
            c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'.' | b'_' | b'-')
        })
}

/// Rule for bus names, `^[A-Za-z0-9._-]+$`.
pub fn valid_bus(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'))
}

/// The space of a shared namespace, `None` for any other namespace.
pub fn space_of(ns: &str) -> Option<&str> {
    ns.strip_prefix(SHARED_PREFIX)
}

/// Check a namespace value: `internal` or `shared/<space>`.
pub fn validate_ns(ns: &str) -> Result<(), String> {
    if ns == INTERNAL {
        return Ok(());
    }
    match space_of(ns) {
        Some(space) if valid_name(space) => Ok(()),
        Some(space) => Err(format!(
            "space name {space:?} must match ^[a-z0-9][a-z0-9._-]{{0,62}}$"
        )),
        None => Err(format!(
            "namespace must be \"{INTERNAL}\" or \"{SHARED_PREFIX}<space>\", got {ns:?}"
        )),
    }
}

/// Check one `to` entry: `<kind>:<value>`, kind one of session, track,
/// agent, party.
pub fn validate_recipient(to: &str) -> Result<(), String> {
    let Some((kind, val)) = to.split_once(':').filter(|(_, v)| !v.is_empty()) else {
        return Err(format!("recipient must be <kind>:<value>, got {to:?}"));
    };
    if !matches!(kind, "session" | "track" | "agent" | "party") {
        return Err(format!(
            "recipient kind must be session, track, agent or party, got {kind:?}"
        ));
    }
    if val.contains([' ', '\t', '\r', '\n', ':']) {
        return Err(format!(
            "recipient value {val:?} must not contain spaces or ':'"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert!(valid_name("a") && valid_name("joint.v2_x-1") && valid_name(&"a".repeat(63)));
        for bad in ["", "A", "-a", "@log", "a/b", &"a".repeat(64)] {
            assert!(!valid_name(bad), "{bad:?}");
        }
        assert!(valid_bus("Team.B_1-x") && !valid_bus("") && !valid_bus("a/b"));
    }

    #[test]
    fn namespaces_and_recipients() {
        assert!(validate_ns("internal").is_ok() && validate_ns("shared/joint").is_ok());
        for bad in ["public", "shared/A*", "shared/", ""] {
            assert!(validate_ns(bad).is_err(), "{bad:?}");
        }
        for ok in [
            "session:a1",
            "track:release",
            "agent:reviewer",
            "party:acme",
        ] {
            assert!(validate_recipient(ok).is_ok(), "{ok}");
        }
        for bad in ["host:x", "session:", "session", "track:a b", "track:a:b"] {
            assert!(validate_recipient(bad).is_err(), "{bad}");
        }
    }
}
