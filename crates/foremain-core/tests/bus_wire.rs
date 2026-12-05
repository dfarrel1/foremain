//! Wire compatibility with today's `abus` (Go) and `abusd` (Rust), replayed
//! from fixtures captured from those programs (see
//! `tests/fixtures/bus/README.md`). Nothing here is invented: each line was
//! written by the Go bus package, and each envelope was signed by a running
//! `abusd`.

use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use ed25519_dalek::SigningKey;
use foremain_core::bus::{
    self, Envelope, Event, Policy, Trust, derived_id, line_id, parse_line, sign, ulid, verify,
};
use serde::Deserialize;

#[derive(Deserialize)]
struct GoFixture {
    name: String,
    line: String,
    id: String,
    #[serde(default)]
    id_ms: u64,
    valid: bool,
}

#[derive(Deserialize)]
struct EnvelopeFixtures {
    seed_b64: String,
    trust: Trust,
    envelopes: Vec<Envelope>,
}

fn go_fixtures() -> Vec<GoFixture> {
    serde_json::from_str(include_str!("fixtures/bus/go-events.json")).unwrap()
}

fn envelope_fixtures() -> EnvelopeFixtures {
    serde_json::from_str(include_str!("fixtures/bus/abusd-envelopes.json")).unwrap()
}

/// A line Go wrote parses here and is written back byte for byte, so a line
/// foremAIn writes is the line Go would write for the same event.
#[test]
fn go_lines_round_trip_byte_for_byte() {
    let fx = go_fixtures();
    assert!(fx.len() >= 10, "fixture file is incomplete");
    for f in &fx {
        let ev = Event::from_line(&f.line).unwrap_or_else(|| panic!("{}: does not parse", f.name));
        assert_eq!(
            ev.to_line(),
            f.line,
            "{}: written differently from Go",
            f.name
        );
        let view = parse_line(&f.line).unwrap();
        assert_eq!(line_id(&f.line, &view), f.id, "{}: id", f.name);
        if ev.v == 0 {
            assert_eq!(derived_id(&f.line), f.id, "{}: derived id", f.name);
        } else {
            assert_eq!(ulid::id_ms(&ev.id), Some(f.id_ms), "{}: ULID time", f.name);
            assert_eq!(ev.validate().is_ok(), f.valid, "{}: validation", f.name);
        }
    }
}

/// The escaping rules of Go's encoder, checked on the fixture that exercises
/// each of them.
#[test]
fn go_escapes() {
    let fx = go_fixtures();
    let f = fx.iter().find(|f| f.name == "escapes").unwrap();
    for frag in [
        r#"quote\" "#,
        r"back\\ ",
        concat!("lt", "\\", "u003c"),
        concat!("gt", "\\", "u003e"),
        concat!("amp", "\\", "u0026"),
        r"bs\b",
        r"ff\f",
        concat!("ctl", "\\", "u0001"),
        concat!("us", "\\", "u001f"),
        "del\u{7f}",
        concat!("ls", "\\", "u2028"),
        concat!("ps", "\\", "u2029"),
        "emoji\u{1F642}",
        " /slash",
    ] {
        assert!(f.line.contains(frag), "{frag:?} not in {}", f.line);
    }
}

fn policy_parties() -> Vec<String> {
    vec!["acme".to_string()]
}

/// Every envelope today's `abusd` signed verifies here.
#[test]
fn abusd_envelopes_verify() {
    let fx = envelope_fixtures();
    assert!(fx.envelopes.len() >= 8, "fixture file is incomplete");
    let parties = policy_parties();
    for env in &fx.envelopes {
        let view = parse_line(&env.line).unwrap();
        let policy = Policy {
            own_party: "acme",
            ns: &env.ns,
            bus: &env.bus,
            parties: &parties,
        };
        let topic = bus::line_topic(&view);
        verify(env, &fx.trust, &policy, Some(&topic)).unwrap_or_else(|e| panic!("{}: {e}", env.id));
        let mut tampered = env.clone();
        tampered.line = tampered.line.replacen("\"msg\":\"", "\"msg\":\"x", 1);
        assert!(verify(&tampered, &fx.trust, &policy, None).is_err());
    }
}

/// The same key and line give the same envelope here as in today's `abusd`,
/// so today's daemon verifies what foremAIn signs.
#[test]
fn signing_matches_abusd() {
    let fx = envelope_fixtures();
    let seed: [u8; 32] = B64.decode(&fx.seed_b64).unwrap().try_into().unwrap();
    let key = SigningKey::from_bytes(&seed);
    for env in &fx.envelopes {
        let again = sign(&key, &env.party, &env.ns, &env.bus, &env.id, &env.line);
        assert_eq!(&again, env, "{}", env.id);
    }
    let (kid, entry) = Trust::entry_for(&key, "acme", "host-a");
    assert_eq!(fx.trust.keys.get(&kid), Some(&entry));
}

/// Lines foremAIn writes for the Go fixtures' events are signed and verified
/// as today's daemon signs and verifies Go's lines.
#[test]
fn foremain_lines_sign_like_go_lines() {
    let fx = envelope_fixtures();
    let seed: [u8; 32] = B64.decode(&fx.seed_b64).unwrap().try_into().unwrap();
    let key = SigningKey::from_bytes(&seed);
    for env in &fx.envelopes {
        let ours = Event::from_line(&env.line).unwrap().to_line();
        let view = parse_line(&ours).unwrap();
        let signed = sign(
            &key,
            "acme",
            &env.ns,
            &env.bus,
            &line_id(&ours, &view),
            &ours,
        );
        assert_eq!(signed.sig, env.sig, "{}", env.id);
    }
}

/// Every line Go wrote as valid, and every line a running `abusd` signed,
/// passes the daemon's wire check, so the check refuses nothing today's
/// tools send.
#[test]
fn go_and_abusd_lines_pass_the_wire_check() {
    let far_future = bus::time::parse_ts("2100-01-01T00:00:00Z").unwrap();
    for f in go_fixtures() {
        let ev = Event::from_line(&f.line).unwrap();
        if ev.v == 0 || f.valid {
            let ns = if ev.ns.is_empty() {
                "internal"
            } else {
                ev.ns.as_str()
            };
            let b = if ev.bus.is_empty() {
                "b"
            } else {
                ev.bus.as_str()
            };
            bus::check_wire_line(&f.line, ns, b, far_future)
                .unwrap_or_else(|e| panic!("{}: refused: {e}", f.name));
        }
    }
    for e in envelope_fixtures().envelopes {
        bus::check_wire_line(&e.line, &e.ns, &e.bus, far_future)
            .unwrap_or_else(|err| panic!("envelope {}: refused: {err}", e.id));
    }
}
