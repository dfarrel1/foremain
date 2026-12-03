use std::cell::Cell;
use std::rc::Rc;
use task::*;

struct FakeClock(Rc<Cell<u64>>);

impl Clock for FakeClock {
    fn now_ms(&self) -> u64 {
        self.0.get()
    }
}

fn limiter(cap: u32, rate: u32) -> (RateLimiter<FakeClock>, Rc<Cell<u64>>) {
    let t = Rc::new(Cell::new(0));
    (RateLimiter::new(FakeClock(t.clone()), cap, rate), t)
}

#[test]
fn starts_full_then_empties() {
    let (mut l, _t) = limiter(5, 1);
    for _ in 0..5 {
        assert!(l.try_acquire(1));
    }
    assert!(!l.try_acquire(1));
}

#[test]
fn refills_after_a_second() {
    let (mut l, t) = limiter(5, 1);
    assert!(l.try_acquire(5));
    assert!(!l.try_acquire(1));
    t.set(1000);
    assert!(l.try_acquire(1));
    assert!(!l.try_acquire(1));
}

#[test]
fn multi_token_request() {
    let (mut l, t) = limiter(10, 2);
    assert!(l.try_acquire(10));
    t.set(2000);
    assert!(!l.try_acquire(5));
    assert!(l.try_acquire(4));
}
