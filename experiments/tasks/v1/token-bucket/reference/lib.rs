/// A source of time in milliseconds.
pub trait Clock {
    /// Current time in milliseconds.
    fn now_ms(&self) -> u64;
}

/// A token-bucket rate limiter that reads time from an injected clock.
///
/// Tokens are kept in thousandths so refill over any number of milliseconds is exact.
pub struct RateLimiter<C: Clock> {
    clock: C,
    capacity_milli: u128,
    refill_per_sec: u128,
    tokens_milli: u128,
    last_ms: u64,
}

impl<C: Clock> RateLimiter<C> {
    /// Makes a full bucket of `capacity` tokens refilling at `refill_per_sec`.
    pub fn new(clock: C, capacity: u32, refill_per_sec: u32) -> Self {
        let last_ms = clock.now_ms();
        let capacity_milli = capacity as u128 * 1000;
        RateLimiter {
            clock,
            capacity_milli,
            refill_per_sec: refill_per_sec as u128,
            tokens_milli: capacity_milli,
            last_ms,
        }
    }

    fn refill(&mut self) {
        let now = self.clock.now_ms();
        if now > self.last_ms {
            let elapsed = (now - self.last_ms) as u128;
            // elapsed ms * tokens/s = thousandths of a token.
            let gained = elapsed * self.refill_per_sec;
            self.tokens_milli = (self.tokens_milli + gained).min(self.capacity_milli);
            self.last_ms = now;
        }
    }

    /// Takes `n` tokens and returns `true` if that many are available now;
    /// otherwise takes nothing and returns `false`.
    pub fn try_acquire(&mut self, n: u32) -> bool {
        self.refill();
        let need = n as u128 * 1000;
        if need <= self.tokens_milli {
            self.tokens_milli -= need;
            true
        } else {
            false
        }
    }
}
