//! API list prices per million tokens (design 35.4), the same rows as
//! `docs/audit/prices.md`, read 4 December 2026. A test fails when the two
//! differ.

use super::model::ModelCall;

/// The date the prices were read.
pub const READ_ON: &str = "2026-12-04";

/// One model's rates in US dollars per million tokens.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Price {
    /// Model id.
    pub model: &'static str,
    /// Input.
    pub input: f64,
    /// Cache write (the 5-minute rate where there are two).
    pub cache_write: f64,
    /// Cache read.
    pub cache_read: f64,
    /// Output.
    pub output: f64,
    /// Above this many context tokens the `long` rates apply.
    pub long_over: Option<u64>,
}

const fn p(
    model: &'static str,
    input: f64,
    cache_write: f64,
    cache_read: f64,
    output: f64,
) -> Price {
    Price {
        model,
        input,
        cache_write,
        cache_read,
        output,
        long_over: None,
    }
}

const fn tiered(base: Price, over: u64) -> Price {
    Price {
        long_over: Some(over),
        ..base
    }
}

/// Standard rates. Long-context rates are in [`LONG`].
pub const PRICES: &[Price] = &[
    p("claude-fable-5-2", 8.00, 10.00, 0.20, 40.00),
    p("claude-mythos-5-2", 8.00, 10.00, 0.20, 40.00),
    p("claude-fable-5-1", 10.00, 12.50, 0.25, 50.00),
    p("claude-mythos-5-1", 10.00, 12.50, 0.25, 50.00),
    p("claude-fable-5", 10.00, 12.50, 1.00, 50.00),
    p("claude-mythos-5", 10.00, 12.50, 1.00, 50.00),
    p("claude-opus-5-5", 4.00, 5.00, 0.20, 20.00),
    p("claude-opus-5", 5.00, 6.25, 0.50, 25.00),
    p("claude-opus-4-8", 5.00, 6.25, 0.50, 25.00),
    p("claude-opus-4-7", 5.00, 6.25, 0.50, 25.00),
    p("claude-opus-4-6", 5.00, 6.25, 0.50, 25.00),
    p("claude-opus-4-5", 5.00, 6.25, 0.50, 25.00),
    p("claude-opus-4-1", 15.00, 18.75, 1.50, 75.00),
    p("claude-opus-4", 15.00, 18.75, 1.50, 75.00),
    p("claude-sonnet-5-5", 2.00, 2.50, 0.10, 10.00),
    p("claude-sonnet-5", 2.00, 2.50, 0.20, 10.00),
    p("claude-sonnet-4-6", 3.00, 3.75, 0.30, 15.00),
    p("claude-sonnet-4-5", 3.00, 3.75, 0.30, 15.00),
    p("claude-sonnet-4", 3.00, 3.75, 0.30, 15.00),
    tiered(p("claude-haiku-5-5", 0.10, 0.125, 0.01, 0.50), 100_000),
    p("claude-haiku-4-5", 1.00, 1.25, 0.10, 5.00),
    p("gpt-5.6-sol", 5.00, 5.00, 0.50, 30.00),
    p("gpt-5.6-terra", 2.00, 2.00, 0.20, 12.00),
    p("gpt-5.6-luna", 0.20, 0.20, 0.02, 1.20),
    tiered(p("gpt-5.5", 5.00, 5.00, 0.50, 30.00), 272_000),
    tiered(p("gpt-5.4", 2.50, 2.50, 0.25, 15.00), 272_000),
    p("gpt-5.4-mini", 0.75, 0.75, 0.075, 4.50),
    p("gpt-5.4-nano", 0.20, 0.20, 0.02, 1.25),
    p("gpt-5.3-codex", 1.75, 1.75, 0.175, 14.00),
    p("gpt-5.2", 1.75, 1.75, 0.175, 14.00),
    p("gpt-5.1", 1.25, 1.25, 0.125, 10.00),
    p("gpt-5", 1.25, 1.25, 0.125, 10.00),
    p("gpt-5-mini", 0.25, 0.25, 0.025, 2.00),
    p("gpt-5-nano", 0.05, 0.05, 0.005, 0.40),
    tiered(
        p("gemini-3.1-pro-preview", 2.00, 2.00, 0.20, 12.00),
        200_000,
    ),
    p("gemini-3.8-flash", 0.75, 0.75, 0.075, 3.75),
    p("gemini-3.6-flash", 0.75, 0.75, 0.075, 3.75),
    p("gemini-3-flash-preview", 0.50, 0.50, 0.05, 3.00),
    p("gemini-3.5-flash-lite", 0.30, 0.30, 0.03, 2.50),
    p("gemini-3.1-flash-lite", 0.25, 0.25, 0.025, 1.50),
    p("gemini-2.5-flash-lite", 0.10, 0.10, 0.01, 0.40),
];

/// Rates over the long-context threshold, by model.
pub const LONG: &[Price] = &[
    p("claude-haiku-5-5", 0.50, 0.625, 0.05, 2.50),
    p("gpt-5.5", 10.00, 10.00, 1.00, 45.00),
    p("gpt-5.4", 5.00, 5.00, 0.50, 22.50),
    p("gemini-3.1-pro-preview", 4.00, 4.00, 0.40, 18.00),
];

/// The model id as the table spells it: lower case, without a provider
/// prefix (`anthropic/`), a context tag (`[1m]`) or a date suffix
/// (`-20260401`, `@20251101`).
pub fn normalize(model: &str) -> String {
    let mut m = model.trim().to_ascii_lowercase();
    if let Some((_, rest)) = m.rsplit_once('/') {
        m = rest.to_owned();
    }
    if let Some(i) = m.find('[') {
        m.truncate(i);
    }
    if let Some(i) = m.find('@') {
        m.truncate(i);
    }
    if let Some((head, tail)) = m.rsplit_once('-')
        && tail.len() == 8
        && tail.bytes().all(|b| b.is_ascii_digit())
    {
        m = head.to_owned();
    }
    m
}

/// The price row for a model, if it is in the table.
pub fn lookup(model: &str) -> Option<&'static Price> {
    let m = normalize(model);
    PRICES.iter().find(|p| p.model == m)
}

/// The rates that apply to one call (the long-context row when its context
/// is over the threshold).
pub fn rates(call: &ModelCall) -> Option<&'static Price> {
    let base = lookup(&call.model)?;
    match base.long_over {
        Some(over) if call.context() > over => LONG.iter().find(|p| p.model == base.model),
        _ => Some(base),
    }
}

/// Dollars for a call, `None` when it is not priced.
pub fn cost(call: &ModelCall) -> Option<f64> {
    if !call.has_tokens {
        return None;
    }
    let r = rates(call)?;
    Some(
        (call.input as f64 * r.input
            + call.cache_write as f64 * r.cache_write
            + call.cache_read as f64 * r.cache_read
            + call.output as f64 * r.output)
            / 1e6,
    )
}

/// Dollars for a call's input side only (input, cache write, cache read).
pub fn input_cost(call: &ModelCall) -> Option<f64> {
    if !call.has_tokens {
        return None;
    }
    let r = rates(call)?;
    Some(
        (call.input as f64 * r.input
            + call.cache_write as f64 * r.cache_write
            + call.cache_read as f64 * r.cache_read)
            / 1e6,
    )
}

/// What a call's cache write cost over reading the same tokens from the
/// cache.
pub fn rewrite_premium(call: &ModelCall) -> Option<f64> {
    if !call.has_tokens {
        return None;
    }
    let r = rates(call)?;
    Some(call.cache_write as f64 * (r.cache_write - r.cache_read).max(0.0) / 1e6)
}

/// Provider family of a model id, for output that must not carry an
/// unknown model's name.
pub fn family(model: &str) -> &'static str {
    let m = normalize(model);
    if let Some(p) = lookup(&m) {
        return p.model;
    }
    if m.starts_with("claude") {
        "claude (other)"
    } else if m.starts_with("gpt") || m.starts_with("o3") || m.starts_with("o4") {
        "gpt (other)"
    } else if m.starts_with("gemini") {
        "gemini (other)"
    } else {
        "other"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn num(s: &str) -> f64 {
        s.trim()
            .parse()
            .unwrap_or_else(|_| panic!("not a number: {s}"))
    }

    #[test]
    fn table_matches_the_document() {
        let doc = include_str!("../../../../docs/audit/prices.md");
        let mut seen = 0;
        for line in doc.lines() {
            let cells: Vec<&str> = line.split('|').map(str::trim).collect();
            if cells.len() < 7
                || !(cells[1].starts_with("claude")
                    || cells[1].starts_with("gpt")
                    || cells[1].starts_with("gemini"))
            {
                continue;
            }
            let (id, long) = match cells[1].split_once(" (over") {
                Some((id, _)) => (id, true),
                None => (cells[1], false),
            };
            let table = if long { LONG } else { PRICES };
            let row = table
                .iter()
                .find(|p| p.model == id)
                .unwrap_or_else(|| panic!("{id} is in prices.md but not in prices.rs"));
            assert_eq!(
                (row.input, row.cache_write, row.cache_read, row.output),
                (num(cells[2]), num(cells[3]), num(cells[4]), num(cells[5])),
                "{id}"
            );
            seen += 1;
        }
        assert_eq!(
            seen,
            PRICES.len() + LONG.len(),
            "every row in prices.rs is in prices.md"
        );
    }

    #[test]
    fn ids_are_normalized() {
        assert_eq!(normalize("claude-opus-4-5-20251101"), "claude-opus-4-5");
        assert_eq!(
            normalize("anthropic/claude-sonnet-4-6"),
            "claude-sonnet-4-6"
        );
        assert_eq!(normalize("claude-opus-5-5[1m]"), "claude-opus-5-5");
        assert_eq!(normalize("claude-opus-4-5@20251101"), "claude-opus-4-5");
        assert_eq!(normalize("gpt-5.5"), "gpt-5.5");
        assert!(lookup("qwen3-coder:30b").is_none());
    }

    #[test]
    fn long_context_rate_applies_over_the_threshold() {
        let mut c = ModelCall {
            model: "claude-haiku-5-5".into(),
            has_tokens: true,
            input: 1_000_000,
            ..ModelCall::default()
        };
        assert!((cost(&c).unwrap() - 0.50).abs() < 1e-9);
        c.input = 50_000;
        assert!((cost(&c).unwrap() - 0.005).abs() < 1e-9);
    }

    #[test]
    fn opus_cost_and_premium() {
        let c = ModelCall {
            model: "claude-opus-5-5".into(),
            has_tokens: true,
            input: 1_000_000,
            cache_write: 1_000_000,
            cache_read: 1_000_000,
            output: 1_000_000,
            ..ModelCall::default()
        };
        assert!((cost(&c).unwrap() - (4.0 + 5.0 + 0.2 + 20.0)).abs() < 1e-9);
        assert!((rewrite_premium(&c).unwrap() - 4.8).abs() < 1e-9);
        assert_eq!(family("my-local-model"), "other");
    }
}
