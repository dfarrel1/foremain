# Token-bucket rate limiter with an injected clock

Write a token-bucket rate limiter that reads time from a clock it is given, so tests can
control time.

```rust
pub trait Clock {
    /// Current time in milliseconds.
    fn now_ms(&self) -> u64;
}

pub struct RateLimiter<C: Clock> { /* private */ }

impl<C: Clock> RateLimiter<C> {
    pub fn new(clock: C, capacity: u32, refill_per_sec: u32) -> Self;
    pub fn try_acquire(&mut self, n: u32) -> bool;
}
```

- The bucket holds at most `capacity` tokens and starts full.
- Tokens are added continuously at `refill_per_sec` tokens per second of clock time:
  after `t` milliseconds the bucket has gained `t * refill_per_sec / 1000` tokens,
  counting fractions of a token, up to the capacity. Time must not be lost between
  calls: two calls 500 ms apart earn the same as one call after 1000 ms.
- `try_acquire(n)` takes `n` whole tokens and returns `true` if at least `n` are
  available at the clock's current time. Otherwise it takes nothing and returns `false`.
- The clock is not guaranteed to be monotonic. If it reports a time earlier than one
  it reported before, no tokens are added for that call, and later refill counts from
  the latest time seen.
- Clock values may be anywhere in the `u64` range. Nothing may panic.

Example: capacity 5, refill 1 per second. Five `try_acquire(1)` calls at time 0 succeed;
a sixth fails; after the clock advances 1000 ms one more succeeds.
