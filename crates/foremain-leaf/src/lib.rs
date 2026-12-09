//! foreleaf's kernel (docs/foreleaf.md 1 to 3): a page is one HTML file
//! with a manifest, a data block, the visible page and the standard
//! runtime; a person's answer is a typed event in the page's inbox.
//!
//! This crate holds the format, the check, the build, the inbox and the
//! loopback server; the `foremain leaf` commands are in the `foremain`
//! crate.

pub mod build;
pub mod errors;
pub mod html;
pub mod inbox;
pub mod model;
pub mod page;
pub mod schema;
pub mod serve;
pub mod verbs;

use base64::Engine as _;
use sha2::{Digest as _, Sha256};

/// The largest page, in bytes.
pub const MAX_PAGE: usize = 2 * 1024 * 1024;

/// Every released runtime, oldest first: version and exact text. A
/// released runtime never changes; a new one is a new entry, so old pages
/// keep passing `check`.
pub const RUNTIMES: &[(&str, &str)] = &[("1.0.0", include_str!("../runtime/runtime-1.0.0.js"))];

/// The runtime `build` writes: the newest.
pub fn runtime() -> &'static str {
    RUNTIMES.last().expect("a runtime").1
}

/// The page's policy: nothing loads, and only `runtime` runs.
pub fn csp(runtime: &str) -> String {
    let hash = base64::engine::general_purpose::STANDARD.encode(Sha256::digest(runtime.as_bytes()));
    format!(
        "default-src 'none'; script-src 'sha256-{hash}'; style-src 'unsafe-inline'; img-src data:; base-uri 'none'; form-action 'none'"
    )
}

/// A page's identity: `sha256:<64 hex>` of its bytes.
pub fn digest(bytes: &[u8]) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(bytes)))
}

/// Parse a duration: `90s`, `30m`, `2h`, `1d`, or bare seconds.
pub fn duration(s: &str) -> Option<std::time::Duration> {
    let s = s.trim();
    let (n, unit) = s
        .find(|c: char| !c.is_ascii_digit())
        .map_or((s, "s"), |i| (&s[..i], &s[i..]));
    let n: u64 = n.parse().ok()?;
    let mul = match unit {
        "s" => 1,
        "m" => 60,
        "h" => 3600,
        "d" => 86400,
        _ => return None,
    };
    Some(std::time::Duration::from_secs(n.checked_mul(mul)?))
}

/// 128 random bits, base64url without padding.
pub fn token() -> String {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).expect("the system's random source");
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        assert_eq!(duration("30m").unwrap().as_secs(), 1800);
        assert_eq!(duration("45").unwrap().as_secs(), 45);
        assert!(duration("3w").is_none());
        assert_eq!(token().len(), 22);
    }
}
