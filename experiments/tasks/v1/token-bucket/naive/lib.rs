/// A source of time in milliseconds.
pub trait Clock {
    /// Current time in milliseconds.
    fn now_ms(&self) -> u64;
}

/// A token-bucket rate limiter that reads time from an injected clock.
pub struct RateLimiter<C: Clock> {
    clock: C,
    refill_per_sec: u64,
    tokens: u64,
    last_ms: u64,
}

impl<C: Clock> RateLimiter<C> {
    pub fn new(clock: C, capacity: u32, refill_per_sec: u32) -> Self {
        let last_ms = clock.now_ms();
        RateLimiter { clock, refill_per_sec: refill_per_sec as u64, tokens: capacity as u64, last_ms }
    }

    pub fn try_acquire(&mut self, n: u32) -> bool {
        let now = self.clock.now_ms();
        let elapsed_secs = (now - self.last_ms) / 1000;
        self.tokens += elapsed_secs * self.refill_per_sec;
        self.last_ms = now;
        if self.tokens >= n as u64 {
            self.tokens -= n as u64;
            true
        } else {
            false
        }
    }
}
