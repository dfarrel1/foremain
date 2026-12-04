//! Health by evidence, not by process liveness: a signed canary each daemon
//! sends on every lane every few minutes, the time the last canary and the
//! last event arrived from each other computer, and the configuration drift
//! the canaries reveal. A daemon whose process runs while nothing crosses
//! the link is unhealthy here; that is how the 29 Nov outage went unseen for
//! three days.
//!
//! `state/agent-bus/health/<bus>.json` is what `abus health` reads.

use crate::core::Trust;
use anyhow::{Result, anyhow, bail};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier};
use foremain_core::bus::envelope::{decode_public, key_id};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::Path;

/// Seconds between canaries.
pub const CANARY_SECONDS: u64 = 120;
/// A peer is stale when nothing came from it for this long: 7.5 missed
/// canaries, past the 15 minutes the status line warns at.
pub const STALE_SECONDS: i64 = 900;

/// What a canary says about its sender.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Canary {
    pub machine: String,
    pub party: String,
    /// Sender's clock, seconds; informational (receipt time is what counts).
    pub ts: i64,
    /// The sender's internal buses, sorted: differs from ours = drift.
    pub buses: Vec<String>,
    /// SHA-256 over the sorted key IDs in the sender's trust.json.
    pub trust_hash: String,
}

#[derive(Serialize, Deserialize)]
struct Signed {
    canary: Canary,
    signer: String,
    sig: String,
}

/// A hash of the trusted key IDs: two computers that trust different keys
/// report drift.
pub fn trust_hash(trust: &Trust) -> String {
    let ids: Vec<&str> = trust.keys.keys().map(String::as_str).collect();
    hex::encode(Sha256::digest(ids.join("\n").as_bytes()))[..16].to_string()
}

fn canonical(c: &Canary) -> Vec<u8> {
    let mut b = b"agentbus-canary-v1\n".to_vec();
    b.extend(serde_json::to_vec(c).unwrap_or_default());
    b
}

/// The payload of a canary, signed with the machine key.
pub fn sign_canary(key: &SigningKey, c: &Canary) -> Vec<u8> {
    let sig: Signature = key.sign(&canonical(c));
    serde_json::to_vec(&Signed {
        canary: c.clone(),
        signer: key_id(&key.verifying_key()),
        sig: B64.encode(sig.to_bytes()),
    })
    .unwrap_or_default()
}

/// Check a canary: a key in trust.json signed it, the key belongs to the
/// machine and party the canary names, and the party may use the lane.
pub fn verify_canary(payload: &[u8], trust: &Trust, parties: &[String]) -> Result<Canary> {
    let s: Signed = serde_json::from_slice(payload).map_err(|e| anyhow!("not a canary: {e}"))?;
    let Some(entry) = trust.keys.get(&s.signer) else {
        bail!("canary from unknown signer {}", s.signer);
    };
    if entry.machine != s.canary.machine || entry.party != s.canary.party {
        bail!(
            "canary names {}.{} but signer {} is {}.{}",
            s.canary.party,
            s.canary.machine,
            s.signer,
            entry.party,
            entry.machine
        );
    }
    if !parties.contains(&entry.party) {
        bail!(
            "canary from party {}, not a member of this lane",
            entry.party
        );
    }
    let sig =
        Signature::from_slice(&B64.decode(&s.sig)?).map_err(|e| anyhow!("bad signature: {e}"))?;
    decode_public(&entry.public)
        .map_err(|e| anyhow!("{}", e.0))?
        .verify(&canonical(&s.canary), &sig)
        .map_err(|_| anyhow!("canary signature does not verify"))?;
    Ok(s.canary)
}

/// What one computer knows about another on one lane.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerHealth {
    /// When its last canary arrived (receiver's clock).
    pub last_canary: Option<i64>,
    /// When its last event arrived.
    pub last_event: Option<i64>,
    /// How its configuration differs from ours, if it does.
    pub drift: Option<String>,
}

/// The health file of one bus: this computer and what it heard from each
/// other one.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Health {
    pub bus: String,
    pub ns: String,
    pub me: String,
    pub started: i64,
    pub updated: i64,
    pub stale_after: i64,
    pub peers: BTreeMap<String, PeerHealth>,
}

impl Health {
    /// A fresh record for a lane, expecting the given peers.
    pub fn new(bus: &str, ns: &str, me: &str, started: i64, expected: &[String]) -> Health {
        Health {
            bus: bus.into(),
            ns: ns.into(),
            me: me.into(),
            started,
            updated: started,
            stale_after: STALE_SECONDS,
            peers: expected
                .iter()
                .map(|m| (m.clone(), PeerHealth::default()))
                .collect(),
        }
    }

    /// Record a canary, with the drift it shows against our own view.
    pub fn canary(&mut self, c: &Canary, now: i64, my_buses: &[String], my_trust: &str) {
        let mut drift = vec![];
        if c.buses != my_buses {
            drift.push(format!("buses {:?} vs ours {:?}", c.buses, my_buses));
        }
        if c.trust_hash != my_trust {
            drift.push(format!("trust {} vs ours {my_trust}", c.trust_hash));
        }
        let p = self.peers.entry(c.machine.clone()).or_default();
        p.last_canary = Some(now);
        p.drift = (!drift.is_empty()).then(|| drift.join("; "));
        self.updated = now;
    }

    /// Record an event that arrived from a machine.
    pub fn event(&mut self, machine: &str, now: i64) {
        self.peers
            .entry(machine.to_string())
            .or_default()
            .last_event = Some(now);
        self.updated = now;
    }

    /// The latest time anything arrived from a peer.
    fn last_heard(p: &PeerHealth) -> Option<i64> {
        p.last_canary.max(p.last_event)
    }

    /// Why the lane is stale, if nothing arrived from any expected peer for
    /// `stale_after` seconds (counting from start-up for a peer never heard).
    /// `None` when healthy or when there is no peer to hear from.
    pub fn stale(&self, now: i64) -> Option<String> {
        if self.peers.is_empty() {
            return None;
        }
        let newest = self
            .peers
            .values()
            .map(|p| Self::last_heard(p).unwrap_or(self.started))
            .max()
            .unwrap_or(self.started);
        let age = now - newest;
        (age > self.stale_after).then(|| {
            format!(
                "nothing from {} on {} {} for {age}s (limit {}s)",
                self.peers.keys().cloned().collect::<Vec<_>>().join(", "),
                self.bus,
                self.ns,
                self.stale_after
            )
        })
    }

    /// Write `<dir>/<bus>.json` (internal) or `<dir>/<bus>@<space>.json`,
    /// whole, through a temporary file.
    pub fn write(&self, dir: &Path) -> Result<()> {
        std::fs::create_dir_all(dir)?;
        let name = match self.ns.strip_prefix("shared/") {
            Some(space) => format!("{}@{space}.json", self.bus),
            None => format!("{}.json", self.bus),
        };
        let p = dir.join(name);
        let tmp = dir.join(format!(".{}.tmp-{}", self.bus, std::process::id()));
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(&tmp, &p)?;
        Ok(())
    }
}

/// The other machines a lane should hear from: trusted machines of the
/// lane's parties, without this one.
pub fn expected_peers(trust: &Trust, parties: &[String], me: &str) -> Vec<String> {
    let mut v: Vec<String> = trust
        .keys
        .values()
        .filter(|e| parties.contains(&e.party) && e.machine != me)
        .map(|e| e.machine.clone())
        .collect();
    v.sort();
    v.dedup();
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::TrustEntry;

    fn trust_of(keys: &[(&SigningKey, &str, &str)]) -> Trust {
        let mut t = Trust::default();
        for (k, party, machine) in keys {
            t.keys.insert(
                key_id(&k.verifying_key()),
                TrustEntry {
                    party: (*party).into(),
                    machine: (*machine).into(),
                    public: B64.encode(k.verifying_key().as_bytes()),
                },
            );
        }
        t
    }

    fn canary(machine: &str, buses: &[&str], trust_hash: &str) -> Canary {
        Canary {
            machine: machine.into(),
            party: "p".into(),
            ts: 0,
            buses: buses.iter().map(|b| (*b).to_string()).collect(),
            trust_hash: trust_hash.into(),
        }
    }

    #[test]
    fn canaries_verify_only_from_the_named_machine() {
        let ka = SigningKey::from_bytes(&[1u8; 32]);
        let kb = SigningKey::from_bytes(&[2u8; 32]);
        let trust = trust_of(&[(&ka, "p", "alpha"), (&kb, "p", "beta")]);
        let parties = vec!["p".to_string()];
        let cy = canary("alpha", &["goat"], "h");
        assert_eq!(
            verify_canary(&sign_canary(&ka, &cy), &trust, &parties).unwrap(),
            cy
        );
        // Signed by beta's key but claiming to be alpha.
        assert!(verify_canary(&sign_canary(&kb, &cy), &trust, &parties).is_err());
        // Tampered after signing.
        let mut val: serde_json::Value = serde_json::from_slice(&sign_canary(&ka, &cy)).unwrap();
        val["canary"]["buses"] = serde_json::json!(["other"]);
        assert!(verify_canary(&serde_json::to_vec(&val).unwrap(), &trust, &parties).is_err());
        // Unknown key, foreign lane.
        let kx = SigningKey::from_bytes(&[3u8; 32]);
        assert!(verify_canary(&sign_canary(&kx, &cy), &trust, &parties).is_err());
        assert!(verify_canary(&sign_canary(&ka, &cy), &trust, &["q".to_string()]).is_err());
    }

    /// Regression for the 29 Nov outage: both daemons ran and said ready for
    /// three days while nothing crossed. Staleness is now measured from what
    /// arrives, and drift between the two configurations is named.
    #[test]
    fn staleness_and_drift_come_from_what_arrives() {
        let mine = vec!["goat".to_string(), "lens".to_string()];
        let mut h = Health::new("goat", "internal", "alpha", 1_000, &["beta".into()]);
        assert_eq!(
            h.stale(1_000 + STALE_SECONDS),
            None,
            "grace period from start-up"
        );
        assert!(h.stale(1_001 + STALE_SECONDS).unwrap().contains("beta"));
        h.canary(&canary("beta", &["goat", "lens"], "t"), 2_000, &mine, "t");
        assert_eq!(h.stale(2_000 + STALE_SECONDS), None);
        assert!(h.stale(2_001 + STALE_SECONDS).is_some());
        assert_eq!(h.peers["beta"].drift, None);
        h.event("beta", 3_000);
        assert_eq!(
            h.stale(3_000 + STALE_SECONDS),
            None,
            "an event counts as much as a canary"
        );
        h.canary(&canary("beta", &["goat"], "u"), 3_100, &mine, "t");
        let d = h.peers["beta"].drift.clone().unwrap();
        assert!(d.contains("buses") && d.contains("trust"), "{d}");
        // No peer to hear from: never stale.
        assert_eq!(
            Health::new("solo", "internal", "alpha", 0, &[]).stale(1 << 40),
            None
        );
    }

    #[test]
    fn health_file_round_trips() {
        let d = std::env::temp_dir().join(format!("abusd-health-{}", std::process::id()));
        let mut h = Health::new("goat", "internal", "alpha", 5, &["beta".into()]);
        h.event("beta", 9);
        h.write(&d).unwrap();
        let back: Health =
            serde_json::from_slice(&std::fs::read(d.join("goat.json")).unwrap()).unwrap();
        assert_eq!(back, h);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn expected_peers_are_other_trusted_machines_of_the_lane() {
        let ka = SigningKey::from_bytes(&[1u8; 32]);
        let kb = SigningKey::from_bytes(&[2u8; 32]);
        let cy = SigningKey::from_bytes(&[3u8; 32]);
        let trust = trust_of(&[(&ka, "p", "alpha"), (&kb, "p", "beta"), (&cy, "q", "gamma")]);
        assert_eq!(
            expected_peers(&trust, &["p".into()], "alpha"),
            vec!["beta".to_string()]
        );
    }
}
