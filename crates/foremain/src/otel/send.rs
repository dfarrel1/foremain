//! OTLP over HTTP: JSON bodies, gzip, to `<endpoint>/v1/traces` and
//! `<endpoint>/v1/metrics` (design 26.3).

use std::io::Write as _;
use std::path::Path;
use std::time::Duration;

use serde_json::Value;

/// Spans per request.
pub const BATCH: usize = 2000;

/// The OTLP base endpoint: `OTEL_EXPORTER_OTLP_ENDPOINT`, else `endpoint` in
/// `<config dir>/otel.json`. `None` turns export off.
pub fn endpoint(get: impl Fn(&str) -> Option<String>, config_dir: Option<&Path>) -> Option<String> {
    let from_env = get("OTEL_EXPORTER_OTLP_ENDPOINT").filter(|v| !v.trim().is_empty());
    let from_file = || {
        let b = std::fs::read(config_dir?.join("otel.json")).ok()?;
        let v: Value = serde_json::from_slice(&b).ok()?;
        v.get("endpoint")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned)
    };
    from_env
        .or_else(from_file)
        .map(|e| e.trim().trim_end_matches('/').to_owned())
}

/// Sends export requests to one collector.
#[derive(Debug)]
pub struct Sender {
    agent: ureq::Agent,
    base: String,
}

impl Sender {
    /// A sender to `base` with an overall timeout per request.
    pub fn new(base: &str, timeout: Duration) -> Self {
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(timeout))
            .http_status_as_error(false)
            .user_agent(concat!("foremain/", env!("CARGO_PKG_VERSION")))
            .build()
            .new_agent();
        Self {
            agent,
            base: base.to_owned(),
        }
    }

    /// POST one request body to `path` (`/v1/traces`, `/v1/metrics`).
    pub fn post(&self, path: &str, body: &Value) -> Result<(), String> {
        let raw = serde_json::to_vec(body).map_err(|e| e.to_string())?;
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gz.write_all(&raw).map_err(|e| e.to_string())?;
        let bytes = gz.finish().map_err(|e| e.to_string())?;
        let url = format!("{}{path}", self.base);
        let mut resp = self
            .agent
            .post(&url)
            .header("Content-Type", "application/json")
            .header("Content-Encoding", "gzip")
            .send(&bytes[..])
            .map_err(|e| format!("{url}: {e}"))?;
        let status = resp.status().as_u16();
        if (200..300).contains(&status) {
            return Ok(());
        }
        let text = resp
            .body_mut()
            .with_config()
            .limit(64 * 1024)
            .read_to_string()
            .unwrap_or_default();
        Err(format!("{url}: HTTP {status} {}", text.trim()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_environment_wins_over_the_file() {
        let t = tempfile::tempdir().unwrap();
        std::fs::write(
            t.path().join("otel.json"),
            r#"{"endpoint":"http://file:4318/"}"#,
        )
        .unwrap();
        let none = |_: &str| None;
        assert_eq!(
            endpoint(none, Some(t.path())).as_deref(),
            Some("http://file:4318")
        );
        let env =
            |k: &str| (k == "OTEL_EXPORTER_OTLP_ENDPOINT").then(|| "http://env:4318".to_owned());
        assert_eq!(
            endpoint(env, Some(t.path())).as_deref(),
            Some("http://env:4318")
        );
        assert_eq!(endpoint(none, None), None);
    }
}
