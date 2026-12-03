/// A source of time in milliseconds.
pub trait Clock {
    /// Current time in milliseconds.
    fn now_ms(&self) -> u64;
}

/// A token-bucket rate limiter that reads time from an injected clock.
pub struct RateLimiter<C: Clock> {
    _clock: C,
}

impl<C: Clock> RateLimiter<C> {
    /// Makes a full bucket of `capacity` tokens refilling at `refill_per_sec`.
    pub fn new(clock: C, capacity: u32, refill_per_sec: u32) -> Self {
        let _ = (capacity, refill_per_sec);
        let _ = clock;
        todo!()
    }

    /// Takes `n` tokens and returns `true` if that many are available now;
    /// otherwise takes nothing and returns `false`.
    pub fn try_acquire(&mut self, n: u32) -> bool {
        let _ = n;
        todo!()
    }
}
