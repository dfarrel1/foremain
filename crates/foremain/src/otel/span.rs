//! The span and gauge model and its OTLP JSON encoding (design 26.1, 26.3).
//!
//! Spans are written directly in the OTLP/HTTP JSON encoding: trace and span
//! ids as hex, times as decimal strings of Unix nanoseconds, 64-bit integers
//! as decimal strings. Every id is derived from the harness's own ids with
//! SHA-256, so the same record exported twice gives the same ids.

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// The instrumentation scope's name.
pub const SCOPE: &str = "foremain";

/// A span kind (the OTLP enumeration's values).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// An operation inside foremAIn or the harness.
    Internal = 1,
    /// A call to a remote service (a model call).
    Client = 3,
}

/// One attribute value.
#[derive(Debug, Clone, PartialEq)]
pub enum Attr {
    /// Text: only identifiers, classes and names, never content (26.2).
    Str(String),
    /// A count.
    Int(i64),
    /// A measure.
    Double(f64),
    /// A flag.
    Bool(bool),
}

impl Attr {
    fn encode(&self) -> Value {
        match self {
            Attr::Str(s) => json!({"stringValue": s}),
            Attr::Int(i) => json!({"intValue": i.to_string()}),
            Attr::Double(d) => json!({"doubleValue": d}),
            Attr::Bool(b) => json!({"boolValue": b}),
        }
    }
}

/// Attributes in insertion order; empty strings are not added.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Attrs(pub Vec<(&'static str, Attr)>);

impl Attrs {
    /// Add a string unless it is empty.
    pub fn s(&mut self, k: &'static str, v: impl Into<String>) -> &mut Self {
        let v = v.into();
        if !v.is_empty() {
            self.0.push((k, Attr::Str(v)));
        }
        self
    }

    /// Add a count, when known.
    pub fn i(&mut self, k: &'static str, v: Option<u64>) -> &mut Self {
        if let Some(v) = v {
            self.0
                .push((k, Attr::Int(i64::try_from(v).unwrap_or(i64::MAX))));
        }
        self
    }

    /// Add a measure.
    pub fn d(&mut self, k: &'static str, v: f64) -> &mut Self {
        self.0.push((k, Attr::Double(v)));
        self
    }

    /// Add a flag.
    pub fn b(&mut self, k: &'static str, v: bool) -> &mut Self {
        self.0.push((k, Attr::Bool(v)));
        self
    }

    /// The value of a key.
    pub fn get(&self, k: &str) -> Option<&Attr> {
        self.0.iter().find(|(n, _)| *n == k).map(|(_, v)| v)
    }

    fn encode(&self) -> Value {
        Value::Array(
            self.0
                .iter()
                .map(|(k, v)| json!({"key": k, "value": v.encode()}))
                .collect(),
        )
    }
}

/// One span.
#[derive(Debug, Clone, PartialEq)]
pub struct Span {
    /// The machine it ran on; spans are grouped into one resource per machine.
    pub machine: String,
    /// Trace id.
    pub trace_id: [u8; 16],
    /// Span id.
    pub span_id: [u8; 8],
    /// Parent span id.
    pub parent: Option<[u8; 8]>,
    /// Name.
    pub name: String,
    /// Kind.
    pub kind: Kind,
    /// Start, Unix nanoseconds.
    pub start_ns: u64,
    /// End, Unix nanoseconds.
    pub end_ns: u64,
    /// Attributes.
    pub attrs: Attrs,
    /// The operation failed.
    pub error: bool,
}

/// One gauge data point.
#[derive(Debug, Clone, PartialEq)]
pub struct Gauge {
    /// The machine it was read on.
    pub machine: String,
    /// Metric name.
    pub name: &'static str,
    /// Unit (`s`, ...).
    pub unit: &'static str,
    /// When it was read, Unix nanoseconds.
    pub ts_ns: u64,
    /// Value.
    pub value: f64,
    /// Attributes.
    pub attrs: Attrs,
}

fn digest(parts: &[&str]) -> [u8; 32] {
    let mut h = Sha256::new();
    for p in parts {
        h.update(p.as_bytes());
        h.update([0u8]);
    }
    h.finalize().into()
}

/// The trace of one session.
pub fn trace_id(harness: &str, session: &str) -> [u8; 16] {
    let d = digest(&["foremain/trace", harness, session]);
    let mut out = [0u8; 16];
    out.copy_from_slice(&d[..16]);
    out
}

/// The trace of one bus event (design 26.1, coordination): derived from the
/// event id alone, so every machine's hops of the event join one trace.
pub fn bus_trace_id(event_id: &str) -> [u8; 16] {
    let d = digest(&["foremain/bus", event_id]);
    let mut out = [0u8; 16];
    out.copy_from_slice(&d[..16]);
    out
}

/// The post span of a bus event: the root of its trace, which every other
/// hop names as its parent.
pub fn bus_post_span_id(event_id: &str) -> [u8; 8] {
    span_id(&["bus-post", event_id])
}

/// A span id from the parts that name it uniquely.
pub fn span_id(parts: &[&str]) -> [u8; 8] {
    let mut all = vec!["foremain/span"];
    all.extend_from_slice(parts);
    let d = digest(&all);
    let mut out = [0u8; 8];
    out.copy_from_slice(&d[..8]);
    out
}

/// The session span's id.
pub fn session_span_id(harness: &str, session: &str) -> [u8; 8] {
    span_id(&["session", harness, session])
}

/// The id of the span for one model call.
pub fn call_span_id(harness: &str, session: &str, call_id: &str) -> [u8; 8] {
    span_id(&["call", harness, session, call_id])
}

/// The first 16 hex characters of SHA-256 over a text (26.2): repeats can be
/// counted, the text cannot be read back.
pub fn text_hash(text: &str) -> String {
    let d = Sha256::digest(text.as_bytes());
    hex::encode(&d[..8])
}

/// Seconds to nanoseconds.
pub fn ns(secs: i64) -> u64 {
    u64::try_from(secs).unwrap_or(0) * 1_000_000_000
}

/// An RFC 3339 UTC time (`2026-11-19T08:28:11.495Z`, fraction optional) to
/// Unix nanoseconds.
pub fn parse_ns(ts: &str) -> Option<u64> {
    let (whole, frac) = match ts.find('.') {
        Some(19) => {
            let digits: String = ts[20..].chars().take_while(char::is_ascii_digit).collect();
            (format!("{}Z", &ts[..19]), digits)
        }
        _ => (ts.to_owned(), String::new()),
    };
    let secs = foremain_core::session::parse_rfc3339(&whole)?;
    let mut nanos = 0u64;
    for (i, c) in frac.chars().take(9).enumerate() {
        nanos += u64::from(c.to_digit(10)?) * 10u64.pow(8 - u32::try_from(i).ok()?);
    }
    Some(ns(secs) + nanos)
}

/// Resource attributes for one machine.
fn resource(machine: &str, party: &str) -> Value {
    let mut a = Attrs::default();
    a.s("service.name", "foremain")
        .s("service.version", foremain_core::VERSION)
        .s("host.name", machine)
        .s("foremain.party", party);
    json!({"attributes": a.encode()})
}

fn machines<'a>(it: impl Iterator<Item = &'a String>) -> Vec<&'a String> {
    let mut v: Vec<&String> = it.collect();
    v.sort();
    v.dedup();
    v
}

/// An OTLP `ExportTraceServiceRequest` in JSON, one resource per machine.
pub fn encode_traces(spans: &[Span], party: &str) -> Value {
    let rs: Vec<Value> = machines(spans.iter().map(|s| &s.machine))
        .into_iter()
        .map(|m| {
            let list: Vec<Value> = spans
                .iter()
                .filter(|s| &s.machine == m)
                .map(|s| {
                    let mut v = json!({
                        "traceId": hex::encode(s.trace_id),
                        "spanId": hex::encode(s.span_id),
                        "name": s.name,
                        "kind": s.kind as i32,
                        "startTimeUnixNano": s.start_ns.to_string(),
                        "endTimeUnixNano": s.end_ns.max(s.start_ns).to_string(),
                        "attributes": s.attrs.encode(),
                    });
                    if let Some(p) = s.parent {
                        v["parentSpanId"] = json!(hex::encode(p));
                    }
                    if s.error {
                        v["status"] = json!({"code": 2});
                    }
                    v
                })
                .collect();
            json!({
                "resource": resource(m, party),
                "scopeSpans": [{
                    "scope": {"name": SCOPE, "version": foremain_core::VERSION},
                    "spans": list,
                }],
            })
        })
        .collect();
    json!({"resourceSpans": rs})
}

/// An OTLP `ExportMetricsServiceRequest` in JSON: one gauge metric per name,
/// one resource per machine.
pub fn encode_metrics(gauges: &[Gauge], party: &str) -> Value {
    let rm: Vec<Value> = machines(gauges.iter().map(|g| &g.machine))
        .into_iter()
        .map(|m| {
            let mut names: Vec<(&str, &str)> = gauges
                .iter()
                .filter(|g| &g.machine == m)
                .map(|g| (g.name, g.unit))
                .collect();
            names.sort_unstable();
            names.dedup();
            let metrics: Vec<Value> = names
                .into_iter()
                .map(|(name, unit)| {
                    let points: Vec<Value> = gauges
                        .iter()
                        .filter(|g| &g.machine == m && g.name == name)
                        .map(|g| {
                            json!({
                                "timeUnixNano": g.ts_ns.to_string(),
                                "asDouble": g.value,
                                "attributes": g.attrs.encode(),
                            })
                        })
                        .collect();
                    json!({"name": name, "unit": unit, "gauge": {"dataPoints": points}})
                })
                .collect();
            json!({
                "resource": resource(m, party),
                "scopeMetrics": [{
                    "scope": {"name": SCOPE, "version": foremain_core::VERSION},
                    "metrics": metrics,
                }],
            })
        })
        .collect();
    json!({"resourceMetrics": rm})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_parse_to_nanoseconds() {
        assert_eq!(parse_ns("1970-01-01T00:00:01Z"), Some(1_000_000_000));
        assert_eq!(parse_ns("1970-01-01T00:00:01.5Z"), Some(1_500_000_000));
        assert_eq!(parse_ns("1970-01-01T00:00:01.495Z"), Some(1_495_000_000));
        assert_eq!(parse_ns("nonsense"), None);
    }

    #[test]
    fn ids_are_stable_and_distinct() {
        assert_eq!(trace_id("h", "s"), trace_id("h", "s"));
        assert_ne!(trace_id("h", "s"), trace_id("h", "t"));
        assert_ne!(span_id(&["a", "bc"]), span_id(&["ab", "c"]));
        assert_eq!(text_hash("ls").len(), 16);
    }
}
