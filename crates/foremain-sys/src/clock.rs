//! The wall clock, read in one place.
//!
//! Code that decides something takes the time as an argument, so a test can
//! fix it; the edge that supplies that argument reads it here.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Time since the Unix epoch; zero when the clock is set before it.
pub fn since_epoch() -> Duration {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
}

/// Seconds since the Unix epoch.
pub fn unix_secs() -> i64 {
    i64::try_from(since_epoch().as_secs()).unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seconds_agree_with_the_duration_and_are_past_2020() {
        let before = since_epoch().as_secs();
        let secs = unix_secs();
        let after = since_epoch().as_secs();
        assert!(secs > 1_577_836_800, "{secs}");
        let secs = u64::try_from(secs).unwrap();
        assert!(before <= secs && secs <= after, "{before} {secs} {after}");
    }
}
