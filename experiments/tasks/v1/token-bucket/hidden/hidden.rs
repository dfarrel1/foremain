use std::cell::Cell;
use std::rc::Rc;
use task::*;

struct FakeClock(Rc<Cell<u64>>);

impl Clock for FakeClock {
    fn now_ms(&self) -> u64 {
        self.0.get()
    }
}

fn limiter_at(start: u64, cap: u32, rate: u32) -> (RateLimiter<FakeClock>, Rc<Cell<u64>>) {
    let t = Rc::new(Cell::new(start));
    (RateLimiter::new(FakeClock(t.clone()), cap, rate), t)
}

#[test]
fn refill_is_capped() {
    let (mut l, t) = limiter_at(0, 3, 1);
    assert!(l.try_acquire(3));
    t.set(60_000);
    assert!(l.try_acquire(3));
    assert!(!l.try_acquire(1));
}

#[test]
fn fractional_time_is_not_lost() {
    let (mut l, t) = limiter_at(0, 1, 1);
    assert!(l.try_acquire(1));
    t.set(500);
    assert!(!l.try_acquire(1));
    t.set(1000);
    assert!(l.try_acquire(1));
}

#[test]
fn failed_request_takes_nothing() {
    let (mut l, _t) = limiter_at(0, 4, 1);
    assert!(!l.try_acquire(5));
    assert!(l.try_acquire(4));
}

#[test]
fn clock_going_backwards_does_not_panic_or_refill() {
    let (mut l, t) = limiter_at(10_000, 2, 1);
    assert!(l.try_acquire(2));
    t.set(5_000);
    assert!(!l.try_acquire(1));
    t.set(10_999);
    assert!(!l.try_acquire(1));
    t.set(11_000);
    assert!(l.try_acquire(1));
}

#[test]
fn huge_clock_values_do_not_overflow() {
    let (mut l, t) = limiter_at(0, u32::MAX, u32::MAX);
    assert!(l.try_acquire(u32::MAX));
    t.set(u64::MAX);
    assert!(l.try_acquire(u32::MAX));
    assert!(!l.try_acquire(1));
}

#[test]
fn zero_tokens_always_granted() {
    let (mut l, _t) = limiter_at(0, 1, 1);
    assert!(l.try_acquire(1));
    assert!(l.try_acquire(0));
}

#[test]
fn zero_refill_never_refills() {
    let (mut l, t) = limiter_at(0, 2, 0);
    assert!(l.try_acquire(2));
    t.set(1_000_000);
    assert!(!l.try_acquire(1));
}
