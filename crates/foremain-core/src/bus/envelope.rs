//! Signed envelopes: how one line travels between computers.
//!
//! The daemon signs `agentbus-sig-v1\n<ns>\n<bus>\n<line>` with the machine's
//! ed25519 key and checks every incoming envelope against `trust.json` and the
//! namespace's policy before it appends the line, byte for byte.

use std::collections::BTreeMap;
use std::fmt;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::INTERNAL;
use super::event::{line_id, line_topic, parse_line};

/// An envelope: one signed line.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
#[schemars(
    title = "bus-envelope.v1",
    description = "One signed bus line, as abusd sends it between computers."
)]
pub struct Envelope {
    /// Envelope version, 1.
    pub ev: u32,
    /// Namespace.
    pub ns: String,
    /// Bus.
    pub bus: String,
    /// The signer's party.
    pub party: String,
    /// The line's ID (see [`line_id`]).
    pub id: String,
    /// The exact line, without its newline.
    pub line: String,
    /// The signer's key ID.
    pub signer: String,
    /// Base64 ed25519 signature.
    pub sig: String,
}

/// Why an envelope or a trust file was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifyError(pub String);

impl fmt::Display for VerifyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for VerifyError {}

macro_rules! refuse {
    ($($t:tt)*) => { return Err(VerifyError(format!($($t)*))) };
}

/// A key ID: `k_` and the first 16 hex characters of the SHA-256 of the
/// public key.
pub fn key_id(public: &VerifyingKey) -> String {
    let mut s = String::from("k_");
    for b in &Sha256::digest(public.as_bytes())[..8] {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

/// Decode a base64 ed25519 public key.
pub fn decode_public(b64: &str) -> Result<VerifyingKey, VerifyError> {
    let bytes = B64
        .decode(b64.trim())
        .map_err(|e| VerifyError(format!("public key is not base64: {e}")))?;
    let arr: [u8; 32] = bytes
        .try_into()
        .map_err(|_| VerifyError("public key must be 32 bytes".into()))?;
    VerifyingKey::from_bytes(&arr).map_err(|e| VerifyError(format!("bad public key: {e}")))
}

/// One trusted machine key in `trust.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TrustEntry {
    /// The machine's party.
    pub party: String,
    /// The machine's name.
    pub machine: String,
    /// Base64 ed25519 public key.
    pub public: String,
}

/// `trust.json`: key ID to trusted machine.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Trust {
    /// Trusted keys by key ID.
    #[serde(default)]
    pub keys: BTreeMap<String, TrustEntry>,
}

impl Trust {
    /// Parse `trust.json` text and check that every key ID matches its key.
    pub fn parse(text: &str) -> Result<Trust, VerifyError> {
        let t: Trust = serde_json::from_str(text).map_err(|e| VerifyError(e.to_string()))?;
        for (kid, e) in &t.keys {
            if key_id(&decode_public(&e.public)?) != *kid {
                refuse!("trust entry {kid} does not match its public key");
            }
        }
        Ok(t)
    }

    /// The `trust.json` entry for a signing key.
    pub fn entry_for(key: &SigningKey, party: &str, machine: &str) -> (String, TrustEntry) {
        let vk = key.verifying_key();
        (
            key_id(&vk),
            TrustEntry {
                party: party.into(),
                machine: machine.into(),
                public: B64.encode(vk.as_bytes()),
            },
        )
    }
}

fn signed_bytes(ns: &str, bus: &str, line: &str) -> Vec<u8> {
    format!("agentbus-sig-v1\n{ns}\n{bus}\n{line}").into_bytes()
}

/// Sign one line. ed25519 is deterministic: the same key and line give the
/// same envelope on any computer.
pub fn sign(key: &SigningKey, party: &str, ns: &str, bus: &str, id: &str, line: &str) -> Envelope {
    let sig: Signature = key.sign(&signed_bytes(ns, bus, line));
    Envelope {
        ev: 1,
        ns: ns.into(),
        bus: bus.into(),
        party: party.into(),
        id: id.into(),
        line: line.into(),
        signer: key_id(&key.verifying_key()),
        sig: B64.encode(sig.to_bytes()),
    }
}

/// What a namespace permits, for verification.
#[derive(Debug)]
pub struct Policy<'a> {
    /// This computer's party.
    pub own_party: &'a str,
    /// The namespace the envelope arrived on.
    pub ns: &'a str,
    /// The bus the envelope arrived on.
    pub bus: &'a str,
    /// Parties allowed to sign events in a shared namespace.
    pub parties: &'a [String],
}

/// Check an incoming envelope against the trust store and the namespace's
/// policy. `topic` is the last key chunk it arrived on, or `None` for a
/// query reply.
pub fn verify(
    env: &Envelope,
    trust: &Trust,
    policy: &Policy,
    topic: Option<&str>,
) -> Result<(), VerifyError> {
    if env.ev != 1 {
        refuse!("unknown envelope version {}", env.ev);
    }
    let Some(entry) = trust.keys.get(&env.signer) else {
        refuse!("unknown signer {}", env.signer);
    };
    let vk = decode_public(&entry.public)?;
    let sig_bytes = B64
        .decode(&env.sig)
        .map_err(|e| VerifyError(format!("signature is not base64: {e}")))?;
    let sig = Signature::from_slice(&sig_bytes)
        .map_err(|e| VerifyError(format!("bad signature encoding: {e}")))?;
    if vk
        .verify_strict(&signed_bytes(&env.ns, &env.bus, &env.line), &sig)
        .is_err()
    {
        refuse!("signature does not verify");
    }
    if env.ns != policy.ns || env.bus != policy.bus {
        refuse!(
            "envelope for {}/{} arrived on {}/{}",
            env.ns,
            env.bus,
            policy.ns,
            policy.bus
        );
    }
    if env.party != entry.party {
        refuse!(
            "envelope party {} but signer belongs to {}",
            env.party,
            entry.party
        );
    }
    if env.line.contains('\n') {
        refuse!("line contains a newline");
    }
    let Some(view) = parse_line(&env.line) else {
        refuse!("line is not a JSON object");
    };
    if line_id(&env.line, &view) != env.id {
        refuse!("envelope id does not match the line");
    }
    match view.ns.as_deref() {
        Some(ns) if ns != env.ns => refuse!("line namespace {ns} differs from envelope {}", env.ns),
        None if env.ns != INTERNAL => refuse!("a line without ns is accepted only in internal"),
        _ => {}
    }
    if let Some(b) = view.bus.as_deref()
        && b != env.bus
    {
        refuse!("line bus {b} differs from envelope {}", env.bus);
    }
    if let Some(t) = topic
        && t != line_topic(&view)
    {
        refuse!("line topic {} arrived on key topic {t}", line_topic(&view));
    }
    if env.ns == INTERNAL {
        if entry.party != policy.own_party {
            refuse!("internal event signed by party {}", entry.party);
        }
    } else {
        if !policy.parties.contains(&entry.party) {
            refuse!("party {} is not a member of {}", entry.party, env.ns);
        }
        if view.party.as_deref() != Some(entry.party.as_str()) {
            refuse!(
                "line party {:?} differs from signer party {}",
                view.party,
                entry.party
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::derived_id;
    use super::*;

    fn trust_for(key: &SigningKey, party: &str) -> Trust {
        let (kid, e) = Trust::entry_for(key, party, "m");
        Trust {
            keys: [(kid, e)].into_iter().collect(),
        }
    }

    #[test]
    fn a_weak_key_signature_is_refused() {
        // The identity point as a public key with an all-identity signature
        // satisfies the plain ed25519 equation for every message; the strict
        // check refuses small-order keys and R values.
        let mut identity = [0u8; 32];
        identity[0] = 1;
        let vk = VerifyingKey::from_bytes(&identity).unwrap();
        let kid = key_id(&vk);
        let trust = Trust {
            keys: [(
                kid.clone(),
                TrustEntry {
                    party: "p1".into(),
                    machine: "m".into(),
                    public: B64.encode(identity),
                },
            )]
            .into_iter()
            .collect(),
        };
        let line = r#"{"ts":"2026-11-11T14:02:07Z","level":"info","msg":"forged","owner":"o"}"#;
        let mut sig = [0u8; 64];
        sig[0] = 1;
        let env = Envelope {
            ev: 1,
            ns: INTERNAL.into(),
            bus: "b".into(),
            party: "p1".into(),
            id: derived_id(line),
            line: line.into(),
            signer: kid,
            sig: B64.encode(sig),
        };
        let internal = Policy {
            own_party: "p1",
            ns: INTERNAL,
            bus: "b",
            parties: &[],
        };
        let err = verify(&env, &trust, &internal, Some("update")).unwrap_err();
        assert!(err.0.contains("does not verify"), "{}", err.0);
    }

    #[test]
    fn verify_rules() {
        let k = SigningKey::from_bytes(&[7u8; 32]);
        let trust = trust_for(&k, "p1");
        let parties = vec!["p1".to_string(), "p2".to_string()];
        let internal = Policy {
            own_party: "p1",
            ns: INTERNAL,
            bus: "b",
            parties: &[],
        };
        let v1 = r#"{"ts":"2026-11-11T14:02:07Z","level":"info","msg":"x","owner":"o"}"#;
        let env = sign(&k, "p1", INTERNAL, "b", &derived_id(v1), v1);
        verify(&env, &trust, &internal, Some("update")).unwrap();

        // Tampered line, wrong id, wrong topic, unknown signer, wrong namespace.
        let mut bad = env.clone();
        bad.line = bad.line.replace("\"x\"", "\"y\"");
        assert!(verify(&bad, &trust, &internal, None).is_err());
        let mut bad = env.clone();
        bad.id = "01JCD4ZQ8N3W5X7Y9A2B4C6D8E".into();
        assert!(verify(&bad, &trust, &internal, None).is_err());
        assert!(verify(&env, &trust, &internal, Some("issue")).is_err());
        assert!(verify(&env, &Trust::default(), &internal, None).is_err());
        let shared = Policy {
            own_party: "p1",
            ns: "shared/j",
            bus: "b",
            parties: &parties,
        };
        assert!(verify(&env, &trust, &shared, None).is_err());

        // Internal events from another party are refused.
        let other = Policy {
            own_party: "p2",
            ns: INTERNAL,
            bus: "b",
            parties: &[],
        };
        assert!(verify(&env, &trust, &other, None).is_err());

        // A shared line must name the signer's party and the namespace.
        let s = r#"{"v":2,"id":"01JCD4ZQ8N3W5X7Y9A2B4C6D8E","ts":"2026-11-11T14:02:07Z","level":"info","topic":"sync","msg":"m","ns":"shared/j","bus":"b","owner":"o","party":"p1"}"#;
        let env = sign(&k, "p1", "shared/j", "b", "01JCD4ZQ8N3W5X7Y9A2B4C6D8E", s);
        verify(&env, &trust, &shared, Some("sync")).unwrap();
        let lying = s.replace("\"party\":\"p1\"", "\"party\":\"p2\"");
        let env = sign(
            &k,
            "p1",
            "shared/j",
            "b",
            "01JCD4ZQ8N3W5X7Y9A2B4C6D8E",
            &lying,
        );
        assert!(verify(&env, &trust, &shared, None).is_err());
        let outsider = Policy {
            own_party: "p2",
            ns: "shared/j",
            bus: "b",
            parties: &["p2".to_string()],
        };
        let env = sign(&k, "p1", "shared/j", "b", "01JCD4ZQ8N3W5X7Y9A2B4C6D8E", s);
        assert!(verify(&env, &trust, &outsider, None).is_err());
    }

    #[test]
    fn trust_parse_checks_key_ids() {
        let k = SigningKey::from_bytes(&[7u8; 32]);
        let t = trust_for(&k, "p1");
        let text = serde_json::to_string(&t).unwrap();
        assert_eq!(Trust::parse(&text).unwrap(), t);
        let wrong = text.replacen("\"k_", "\"k_0", 1);
        assert!(Trust::parse(&wrong).is_err());
    }
}
