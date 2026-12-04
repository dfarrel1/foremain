//! Health by evidence, not by process liveness: a signed canary each daemon
//! sends on every lane, carrying what it last received from each other
//! computer, and the health file (`foremain_core::bus::health`) that records
//! both directions per peer.
//!
//! Wire compatibility with the agent-bus daemon: the canary itself and its
//! `sig` are unchanged (agent-bus verifies a signature over the canary as
//! serialized). What this computer received from each other one travels
//! beside it as `heard`, with its own signature `heard_sig` over the canary
//! and the report together; agent-bus ignores both keys.

use crate::core::Trust;
use anyhow::{Result, anyhow, bail};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
pub use foremain_core::bus::health::{CANARY_SECONDS, Canary, Health, Heard, STALE_SECONDS};
use foremain_core::bus::envelope::{decode_public, key_id};
pub use foremain_core::bus::health::{
    CANARY_SECONDS, Canary, Health, Heard, PeerHealth, STALE_SECONDS,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Serialize, Deserialize)]
struct Signed {
    canary: Canary,
    signer: String,
    sig: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    heard: Option<BTreeMap<String, Heard>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    heard_sig: Option<String>,
}

/// A verified canary and, when it carried a verified one, its sender's
/// report of what it last received.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verified {
    pub canary: Canary,
    pub heard: Option<BTreeMap<String, Heard>>,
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

fn canonical_heard(c: &Canary, heard: &BTreeMap<String, Heard>) -> Vec<u8> {
    let mut b = b"agentbus-canary-heard-v1\n".to_vec();
    b.extend(serde_json::to_vec(c).unwrap_or_default());
    b.push(b'\n');
    b.extend(serde_json::to_vec(heard).unwrap_or_default());
    b
}

/// The payload of a canary, signed with the machine key, with this
/// computer's report of what it last received from each other one.
pub fn sign_canary(key: &SigningKey, c: &Canary, heard: &BTreeMap<String, Heard>) -> Vec<u8> {
    let sig: Signature = key.sign(&canonical(c));
    let hsig: Signature = key.sign(&canonical_heard(c, heard));
    serde_json::to_vec(&Signed {
        canary: c.clone(),
        signer: key_id(&key.verifying_key()),
        sig: B64.encode(sig.to_bytes()),
        heard: Some(heard.clone()),
        heard_sig: Some(B64.encode(hsig.to_bytes())),
    })
    .unwrap_or_default()
}

fn check(key: &VerifyingKey, msg: &[u8], sig_b64: &str) -> Result<()> {
    let sig = Signature::from_slice(&B64.decode(sig_b64)?).map_err(|e| anyhow!("bad signature: {e}"))?;
    key.verify(msg, &sig)
        .map_err(|_| anyhow!("signature does not verify"))
}

/// Checks a canary: a key in trust.json signed it, the key belongs to the
/// machine and party the canary names, and the party may use the lane. A
/// report beside it counts only when its own signature verifies.
pub fn verify_canary(payload: &[u8], trust: &Trust, parties: &[String]) -> Result<Verified> {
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
    let key = decode_public(&entry.public).map_err(|e| anyhow!("{}", e.0))?;
    check(&key, &canonical(&s.canary), &s.sig).map_err(|e| anyhow!("canary {e}"))?;
    let heard = match (s.heard, s.heard_sig) {
        (Some(h), Some(sig)) => {
            check(&key, &canonical_heard(&s.canary, &h), &sig)
                .map_err(|e| anyhow!("canary report {e}"))?;
            Some(h)
        }
        (None, None) => None,
        _ => bail!("canary report without its signature"),
    };
    Ok(Verified {
        canary: s.canary,
        heard,
    })
}

/// Writes a lane's health file whole, through a temporary file.
pub fn write(h: &Health, dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let p = dir.join(h.file_name());
    let tmp = dir.join(format!(".{}.tmp-{}", h.file_name(), std::process::id()));
    std::fs::write(&tmp, serde_json::to_vec_pretty(h)?)?;
    std::fs::rename(&tmp, &p)?;
    Ok(())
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

    fn canary(machine: &str) -> Canary {
        Canary {
            machine: machine.into(),
            party: "p".into(),
            ts: 0,
            buses: vec!["goat".into()],
            trust_hash: "h".into(),
        }
    }

    fn report() -> BTreeMap<String, Heard> {
        BTreeMap::from([(
            "beta".to_string(),
            Heard {
                last: 5,
                last_event: Some("E".into()),
            },
        )])
    }

    #[test]
    fn canaries_verify_only_from_the_named_machine() {
        let ka = SigningKey::from_bytes(&[1u8; 32]);
        let kb = SigningKey::from_bytes(&[2u8; 32]);
        let trust = trust_of(&[(&ka, "p", "alpha"), (&kb, "p", "beta")]);
        let parties = vec!["p".to_string()];
        let cy = canary("alpha");
        let ok = verify_canary(&sign_canary(&ka, &cy, &report()), &trust, &parties).unwrap();
        assert_eq!(ok.canary, cy);
        assert_eq!(ok.heard, Some(report()));
        // Signed by beta's key but claiming to be alpha.
        assert!(verify_canary(&sign_canary(&kb, &cy, &report()), &trust, &parties).is_err());
        // Tampered after signing: the canary, or the report beside it.
        let signed = sign_canary(&ka, &cy, &report());
        let mut val: serde_json::Value = serde_json::from_slice(&signed).unwrap();
        val["canary"]["buses"] = serde_json::json!(["other"]);
        assert!(verify_canary(&serde_json::to_vec(&val).unwrap(), &trust, &parties).is_err());
        let mut val: serde_json::Value = serde_json::from_slice(&signed).unwrap();
        val["heard"]["beta"]["last"] = serde_json::json!(999);
        assert!(verify_canary(&serde_json::to_vec(&val).unwrap(), &trust, &parties).is_err());
        // Unknown key, foreign lane.
        let kx = SigningKey::from_bytes(&[3u8; 32]);
        assert!(verify_canary(&sign_canary(&kx, &cy, &report()), &trust, &parties).is_err());
        assert!(
            verify_canary(&sign_canary(&ka, &cy, &report()), &trust, &["q".to_string()]).is_err()
        );
    }

    /// Wire compatibility both ways with the agent-bus daemon (4bd6683): its
    /// canary has no report and verifies here, and ours, report included,
    /// verifies under its rules (a signature over the canary alone, unknown
    /// keys ignored).
    #[test]
    fn agent_bus_canaries_verify_both_ways() {
        let ka = SigningKey::from_bytes(&[1u8; 32]);
        let trust = trust_of(&[(&ka, "p", "alpha")]);
        let parties = vec!["p".to_string()];
        let cy = canary("alpha");
        let theirs = serde_json::to_vec(&serde_json::json!({
            "canary": cy,
            "signer": key_id(&ka.verifying_key()),
            "sig": B64.encode(ka.sign(&canonical(&cy)).to_bytes()),
        }))
        .unwrap();
        let v = verify_canary(&theirs, &trust, &parties).unwrap();
        assert_eq!((v.canary, v.heard), (cy.clone(), None));

        #[derive(Deserialize)]
        struct AgentBusSigned {
            canary: Canary,
            sig: String,
        }
        let ours: AgentBusSigned =
            serde_json::from_slice(&sign_canary(&ka, &cy, &report())).unwrap();
        check(&ka.verifying_key(), &canonical(&ours.canary), &ours.sig).unwrap();
    }

    #[test]
    fn health_file_round_trips() {
        let d = tempfile::tempdir().unwrap();
        let mut h = Health::new("goat", "internal", "alpha", 5, &["beta".into()]);
        h.event("beta", "E", 9);
        write(&h, d.path()).unwrap();
        let back: Health =
            serde_json::from_slice(&std::fs::read(d.path().join("goat.json")).unwrap()).unwrap();
        assert_eq!(back, h);
    }

    #[test]
    fn expected_peers_are_other_trusted_machines_of_the_lane() {
        let ka = SigningKey::from_bytes(&[1u8; 32]);
        let kb = SigningKey::from_bytes(&[2u8; 32]);
        let kc = SigningKey::from_bytes(&[3u8; 32]);
        let trust = trust_of(&[(&ka, "p", "alpha"), (&kb, "p", "beta"), (&kc, "q", "gamma")]);
        assert_eq!(
            expected_peers(&trust, &["p".into()], "alpha"),
            vec!["beta".to_string()]
        );
    }
}
