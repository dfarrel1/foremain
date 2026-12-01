//! Per-request checks (design 11.3): every write carries a nonce and a
//! timestamp and is refused when the nonce was seen or the time is more
//! than 60 seconds off; each device, and pairing as a whole, has a rate
//! limit.

use std::collections::HashMap;
use std::sync::Mutex;

/// A write's timestamp may differ from the server clock by this much.
pub const MAX_SKEW_SECS: i64 = 60;

/// Requests per minute a device may make.
pub const READS_PER_MIN: f64 = 120.0;
/// Writes per minute a device may make.
pub const WRITES_PER_MIN: f64 = 20.0;
/// Pairing attempts per minute, from anyone.
pub const PAIRS_PER_MIN: f64 = 5.0;

/// A token bucket refilled at `rate` per minute, holding at most `rate`.
#[derive(Debug, Clone, Copy)]
struct Bucket {
    tokens: f64,
    at: f64,
}

/// The shared state of the checks.
#[derive(Debug, Default)]
pub struct Gate {
    nonces: Mutex<HashMap<String, i64>>,
    buckets: Mutex<HashMap<String, Bucket>>,
}

impl Gate {
    /// Accept a write's nonce and time once. `now` is Unix seconds.
    pub fn fresh(&self, nonce: &str, time: &str, now: i64) -> Result<(), &'static str> {
        let nonce = nonce.trim();
        if nonce.len() < 16 || nonce.len() > 128 || !nonce.bytes().all(|b| b.is_ascii_graphic()) {
            return Err("missing or malformed nonce");
        }
        let t: i64 = time
            .trim()
            .parse()
            .map_err(|_| "missing or malformed time")?;
        if (now - t).abs() > MAX_SKEW_SECS {
            return Err("request time is more than 60 seconds off");
        }
        let mut seen = self
            .nonces
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        seen.retain(|_, at| now - *at <= 2 * MAX_SKEW_SECS);
        if seen.contains_key(nonce) {
            return Err("nonce already used");
        }
        seen.insert(nonce.to_owned(), now);
        Ok(())
    }

    /// Take one token from the bucket `key`, refilled at `per_min`.
    /// `now` is seconds as a float, for sub-second refill.
    pub fn allow(&self, key: &str, per_min: f64, now: f64) -> bool {
        let mut b = self
            .buckets
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let e = b.entry(key.to_owned()).or_insert(Bucket {
            tokens: per_min,
            at: now,
        });
        e.tokens = (e.tokens + (now - e.at).max(0.0) * per_min / 60.0).min(per_min);
        e.at = now;
        if e.tokens >= 1.0 {
            e.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nonces_work_once_and_time_must_be_close() {
        let g = Gate::default();
        let n = "0123456789abcdef";
        assert!(g.fresh(n, "1000", 1000).is_ok());
        assert_eq!(g.fresh(n, "1000", 1001), Err("nonce already used"));
        assert!(g.fresh("0123456789abcdeX", "939", 1000).is_err());
        assert!(g.fresh("0123456789abcdeY", "1061", 1000).is_err());
        assert!(g.fresh("0123456789abcdeZ", "1060", 1000).is_ok());
        assert!(g.fresh("short", "1000", 1000).is_err());
        assert!(g.fresh("0123456789abcdeW", "soon", 1000).is_err());
        // Old nonces are forgotten only after they could no longer pass the
        // time check.
        assert!(g.fresh(n, "1200", 1200).is_ok());
    }

    #[test]
    fn buckets_limit_and_refill() {
        let g = Gate::default();
        let got = (0..10).filter(|_| g.allow("d", 5.0, 0.0)).count();
        assert_eq!(got, 5);
        assert!(!g.allow("d", 5.0, 1.0));
        assert!(g.allow("d", 5.0, 13.0), "one token back after 12 s");
        assert!(g.allow("other", 5.0, 13.0), "buckets are per key");
    }
}
