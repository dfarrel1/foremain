//! `foremain otel report`: the saved queries of design 26.5, run against
//! `ClickHouse` over HTTP and printed as tables.

use std::time::Duration;

/// The saved queries: (name, what it answers, SQL).
pub const QUERIES: &[(&str, &str, &str)] = &[
    (
        "work-overhead-split",
        "Work, overhead and other as shares of weighted tokens, per day and machine, with the largest sessions",
        include_str!("../../../../docs/observability/queries/work-overhead-split.sql"),
    ),
    (
        "limit-idle-hours",
        "Hours sessions sat at a usage limit",
        include_str!("../../../../docs/observability/queries/limit-idle-hours.sql"),
    ),
    (
        "repeated-long-commands",
        "Commands over 60 seconds run again in the same session within 30 minutes",
        include_str!("../../../../docs/observability/queries/repeated-long-commands.sql"),
    ),
    (
        "context-over-200k",
        "Sessions whose context passed 200,000 tokens",
        include_str!("../../../../docs/observability/queries/context-over-200k.sql"),
    ),
    (
        "ci-wait-per-pr",
        "Time inside model turns polling or waiting on CI, per PR",
        include_str!("../../../../docs/observability/queries/ci-wait-per-pr.sql"),
    ),
    (
        "peripheral-drift",
        "Peripheral drift per machine and day, beside weighted tokens and sessions (design 30.5)",
        include_str!("../../../../docs/observability/queries/peripheral-drift.sql"),
    ),
    (
        "resource-headroom",
        "Load against cores, memory and disk free, and disk forecasts per machine and hour (design 30.8)",
        include_str!("../../../../docs/observability/queries/resource-headroom.sql"),
    ),
];

/// The default `ClickHouse` HTTP address (the store recipe's).
pub const DEFAULT_URL: &str = "http://127.0.0.1:18123";

/// The `ClickHouse` HTTP address: `FOREMAIN_CLICKHOUSE_URL`, else the default.
pub fn url(get: impl Fn(&str) -> Option<String>) -> String {
    get("FOREMAIN_CLICKHOUSE_URL")
        .filter(|v| !v.trim().is_empty())
        .map_or_else(
            || DEFAULT_URL.to_owned(),
            |v| v.trim().trim_end_matches('/').to_owned(),
        )
}

/// Run one query; `ClickHouse` formats the result.
pub fn run_query(base: &str, sql: &str, days: u32, format: &str) -> Result<String, String> {
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(120)))
        .http_status_as_error(false)
        .build()
        .new_agent();
    let mut resp = agent
        .post(base)
        .query("param_days", days.to_string())
        .query("default_format", format)
        .query("readonly", "2")
        .send(sql)
        .map_err(|e| format!("{base}: {e}"))?;
    let status = resp.status().as_u16();
    let text = resp
        .body_mut()
        .with_config()
        .limit(64 * 1024 * 1024)
        .read_to_string()
        .map_err(|e| e.to_string())?;
    if (200..300).contains(&status) {
        Ok(text)
    } else {
        Err(format!("HTTP {status}: {}", text.trim()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_query_takes_the_window_and_counts_a_span_once() {
        for (name, _, sql) in QUERIES {
            assert!(sql.contains("{days:UInt32}"), "{name} ignores --days");
            // Gauge queries (otel_metrics_gauge) have no span ids.
            assert!(
                !sql.contains("otel_traces") || sql.contains("GROUP BY SpanId"),
                "{name} counts a span id more than once"
            );
        }
    }

    #[test]
    fn the_url_comes_from_the_environment() {
        assert_eq!(url(|_| None), DEFAULT_URL);
        let env = |_: &str| Some("http://ch:8123/".to_owned());
        assert_eq!(url(env), "http://ch:8123");
    }
}
