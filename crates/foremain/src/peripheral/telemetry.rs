//! Peripheral awareness on the OTLP export of design 26 (design 30.5).
//!
//! One trace per fleet check. Its root span `peripheral.fleet` sits on the
//! machine that ran the check; under it one `peripheral.fingerprint` span
//! per machine, harness and account, whose resource names them
//! (`host.name`, `container.name`, `foremain.harness`, `foremain.account`).
//! Each drift row is a span event `foremain.peripheral.drift` on the span
//! of the side that was compared. The gauge `foremain.peripheral.drift`
//! counts rows per machine and severity, so the store holds drift over
//! time. Events ride the traces pipeline the store already has.
//! Names, hashes and counts only (design 26.2).

use std::collections::BTreeMap;

use foremain_core::peripheral::Fingerprint;
use foremain_core::peripheral_drift::{Drift, Newer, Severity};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// One fingerprinted target in a fleet check.
#[derive(Debug, Clone)]
pub struct Taken<'a> {
    /// Its fingerprint.
    pub fp: &'a Fingerprint,
    /// The container or VM name, for an exec target.
    pub container: Option<String>,
}

fn kv(k: &str, v: &Value) -> Value {
    let val = match v {
        Value::String(s) => json!({"stringValue": s}),
        Value::Bool(b) => json!({"boolValue": b}),
        Value::Number(n) if n.is_i64() || n.is_u64() => json!({"intValue": n.to_string()}),
        Value::Number(n) => json!({"doubleValue": n.as_f64()}),
        other => json!({"stringValue": other.to_string()}),
    };
    json!({"key": k, "value": val})
}

fn attrs(pairs: &[(&str, Value)]) -> Value {
    Value::Array(
        pairs
            .iter()
            .filter(|(_, v)| !matches!(v, Value::Null) && v.as_str() != Some(""))
            .map(|(k, v)| kv(k, v))
            .collect(),
    )
}

fn digest(parts: &[&str]) -> [u8; 32] {
    let mut h = Sha256::new();
    for p in parts {
        h.update(p.as_bytes());
        h.update([0u8]);
    }
    h.finalize().into()
}

fn id16(parts: &[&str]) -> String {
    hex::encode(&digest(parts)[..16])
}

fn id8(parts: &[&str]) -> String {
    hex::encode(&digest(parts)[..8])
}

fn resource(
    machine: &str,
    container: Option<&str>,
    harness: Option<&str>,
    account: Option<&str>,
    party: &str,
) -> Value {
    json!({"attributes": attrs(&[
        ("service.name", json!("foremain")),
        ("service.version", json!(foremain_core::VERSION)),
        ("host.name", json!(machine)),
        ("container.name", json!(container.unwrap_or(""))),
        ("foremain.harness", json!(harness.unwrap_or(""))),
        ("foremain.account", json!(account.unwrap_or(""))),
        ("foremain.party", json!(party)),
    ])})
}

fn scope() -> Value {
    json!({"name": "foremain.peripheral", "version": foremain_core::VERSION})
}

fn drift_event(d: &Drift, ts: &str) -> Value {
    json!({
        "name": "foremain.peripheral.drift",
        "timeUnixNano": ts,
        "attributes": attrs(&[
            ("foremain.peripheral.kind", json!(d.kind)),
            ("foremain.peripheral.item", json!(d.item)),
            ("foremain.peripheral.machine.a", json!(d.machine_a)),
            ("foremain.peripheral.machine.b", json!(d.machine_b)),
            ("foremain.peripheral.hash.a", json!(d.a)),
            ("foremain.peripheral.hash.b", json!(d.b)),
            ("foremain.peripheral.newer", json!(match d.newer {
                Some(Newer::A) => d.machine_a.as_str(),
                Some(Newer::B) => d.machine_b.as_str(),
                None => "",
            })),
            ("foremain.peripheral.severity", json!(d.severity.word())),
        ]),
    })
}

/// The OTLP traces request for one fleet check: `checker` ran it at
/// `now_ns`; `drift` holds each target's rows against the reference.
pub fn traces(
    checker: &str,
    now_ns: u64,
    taken: &[Taken<'_>],
    drift: &BTreeMap<String, Vec<Drift>>,
    party: &str,
) -> Value {
    let ts = now_ns.to_string();
    let trace = id16(&["peripheral.fleet", checker, &ts]);
    let root = id8(&["peripheral.fleet", checker, &ts, "root"]);
    let mut groups: Vec<Value> = vec![json!({
        "resource": resource(checker, None, None, None, party),
        "scopeSpans": [{"scope": scope(), "spans": [{
            "traceId": trace, "spanId": root, "name": "peripheral.fleet", "kind": 1,
            "startTimeUnixNano": ts, "endTimeUnixNano": ts,
            "attributes": attrs(&[("foremain.peripheral.targets", json!(taken.len()))]),
        }]}],
    })];
    for t in taken {
        let m = &t.fp.machine;
        let rows = drift.get(m).map_or(&[][..], Vec::as_slice);
        for h in &t.fp.harnesses {
            if !h.present {
                continue;
            }
            let acct = h.account.as_deref();
            let mut mem_files = 0u64;
            let mut mem_bytes = 0u64;
            let mut truncated = false;
            let mut proj_instr = 0usize;
            for p in
                t.fp.projects
                    .iter()
                    .filter(|p| p.harness == h.harness && p.account == h.account)
            {
                proj_instr += p.instructions.len();
                if let Some(mm) = &p.memory {
                    mem_files += mm.files;
                    mem_bytes += mm.index_bytes;
                    truncated |= mm.truncated;
                }
            }
            let events: Vec<Value> = rows
                .iter()
                .filter(|d| d.harness == h.harness && d.account == h.account)
                .map(|d| drift_event(d, &ts))
                .collect();
            let matters = rows
                .iter()
                .filter(|d| {
                    d.harness == h.harness
                        && d.account == h.account
                        && d.severity == Severity::Matters
                })
                .count();
            let span = json!({
                "traceId": trace,
                "spanId": id8(&["peripheral.fingerprint", m, &h.harness, acct.unwrap_or(""), &ts]),
                "parentSpanId": root,
                "name": "peripheral.fingerprint",
                "kind": 1,
                "startTimeUnixNano": ts,
                "endTimeUnixNano": ts,
                "attributes": attrs(&[
                    ("foremain.peripheral.version", json!(h.version.clone().unwrap_or_default())),
                    ("foremain.peripheral.model", json!(h.model.clone().unwrap_or_default())),
                    ("foremain.peripheral.effort", json!(h.effort.clone().unwrap_or_default())),
                    ("foremain.peripheral.instructions", json!(h.instructions.len())),
                    ("foremain.peripheral.project_instructions", json!(proj_instr)),
                    ("foremain.peripheral.memory.files", json!(mem_files)),
                    ("foremain.peripheral.memory.index_bytes", json!(mem_bytes)),
                    ("foremain.peripheral.memory.truncated", json!(truncated)),
                    ("foremain.peripheral.plugins", json!(h.plugins.iter().filter(|p| p.enabled).count())),
                    ("foremain.peripheral.skills", json!(h.skills.len())),
                    ("foremain.peripheral.hook_events", json!(h.hooks.len())),
                    ("foremain.peripheral.mcp_servers", json!(h.mcp_servers.len())),
                    ("foremain.peripheral.drift.matters", json!(matters)),
                ]),
                "events": events,
            });
            groups.push(json!({
                "resource": resource(m, t.container.as_deref(), Some(&h.harness), acct, party),
                "scopeSpans": [{"scope": scope(), "spans": [span]}],
            }));
        }
    }
    json!({"resourceSpans": groups})
}

/// The OTLP metrics request: drift rows per machine and severity, and
/// sessions whose folder loads no project context.
pub fn metrics(
    now_ns: u64,
    taken: &[Taken<'_>],
    drift: &BTreeMap<String, Vec<Drift>>,
    party: &str,
) -> Value {
    let ts = now_ns.to_string();
    let rm: Vec<Value> = taken
        .iter()
        .map(|t| {
            let m = &t.fp.machine;
            let rows = drift.get(m).map_or(&[][..], Vec::as_slice);
            let points: Vec<Value> = [Severity::Matters, Severity::Minor]
                .iter()
                .map(|s| {
                    json!({
                        "timeUnixNano": ts,
                        "asDouble": f64::from(u32::try_from(rows.iter().filter(|d| d.severity == *s).count()).unwrap_or(u32::MAX)),
                        "attributes": attrs(&[("foremain.peripheral.severity", json!(s.word()))]),
                    })
                })
                .collect();
            let bare = f64::from(u32::try_from(t.fp.bare_sessions().len()).unwrap_or(u32::MAX));
            json!({
                "resource": resource(m, t.container.as_deref(), None, None, party),
                "scopeMetrics": [{"scope": scope(), "metrics": [
                    {"name": "foremain.peripheral.drift", "unit": "{row}", "gauge": {"dataPoints": points}},
                    {"name": "foremain.peripheral.bare_sessions", "unit": "{session}", "gauge": {"dataPoints": [
                        {"timeUnixNano": ts, "asDouble": bare, "attributes": []}
                    ]}},
                ]}],
            })
        })
        .collect();
    json!({"resourceMetrics": rm})
}

#[cfg(test)]
mod tests {
    use super::*;
    use foremain_core::peripheral::{FileSig, HarnessContext, SCHEMA_VERSION};

    fn fp(machine: &str, text: &str) -> Fingerprint {
        Fingerprint {
            schema: "peripheral-fingerprint".into(),
            schema_version: SCHEMA_VERSION,
            machine: machine.into(),
            taken_at: "2026-12-04T00:00:00Z".into(),
            foremain_version: "0".into(),
            harnesses: vec![HarnessContext {
                harness: "claude-code".into(),
                account: Some("default".into()),
                config_dir: "~/.claude".into(),
                present: true,
                instructions: vec![FileSig::of("~/.claude/CLAUDE.md", text, None)],
                ..HarnessContext::default()
            }],
            projects: vec![],
            sessions: vec![],
            resources: None,
        }
    }

    #[test]
    fn drift_becomes_span_events_and_a_gauge_with_no_body_text() {
        let a = fp("host-a", "# U\n## Section A\nBODY-MARKER\n");
        let b = fp("host-b", "# U\n");
        let rows = foremain_core::peripheral_drift::diff(&a, &b);
        let mut drift = BTreeMap::new();
        drift.insert("host-b".to_owned(), rows);
        let taken = [
            Taken {
                fp: &a,
                container: None,
            },
            Taken {
                fp: &b,
                container: Some("box".into()),
            },
        ];
        let t = traces("host-a", 1_000, &taken, &drift, "p");
        let text = t.to_string();
        assert!(!text.contains("BODY-MARKER"));
        assert!(text.contains("foremain.peripheral.drift"));
        assert!(text.contains("\"container.name\""));
        let spans = t["resourceSpans"].as_array().unwrap();
        assert_eq!(spans.len(), 3);
        let ev = &spans[2]["scopeSpans"][0]["spans"][0]["events"];
        assert_eq!(ev.as_array().unwrap().len(), 1);
        let m = metrics(1_000, &taken, &drift, "p");
        let pts = &m["resourceMetrics"][1]["scopeMetrics"][0]["metrics"][0]["gauge"]["dataPoints"];
        assert_eq!(pts[0]["asDouble"], 1.0);
        // The same check sent twice has the same ids.
        assert_eq!(t, traces("host-a", 1_000, &taken, &drift, "p"));
    }
}
