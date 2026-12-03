# Overwriting ring buffer

Write a fixed-capacity first-in-first-out buffer that, when full, makes room for a new
item by discarding the oldest one.

```rust
pub struct RingBuffer<T> { /* private */ }

impl<T> RingBuffer<T> {
    pub fn new(capacity: usize) -> Self;
    pub fn capacity(&self) -> usize;
    pub fn len(&self) -> usize;
    pub fn is_empty(&self) -> bool;
    pub fn push(&mut self, item: T) -> Option<T>;
    pub fn pop(&mut self) -> Option<T>;
    pub fn to_vec(&self) -> Vec<T> where T: Clone;
}
```

- `new(capacity)` makes an empty buffer that holds at most `capacity` items. Any
  `capacity`, including 0, is allowed.
- `push` adds `item` as the newest item. If the buffer was already holding `capacity`
  items, it first removes the oldest item to make room. `push` returns whichever item
  left the buffer as a result of the call (the removed oldest item), or `None` if
  nothing left. The buffer never holds more than `capacity` items.
- `pop` removes and returns the oldest item, or `None` if the buffer is empty.
- `len`, `is_empty` and `capacity` report the current count, whether the count is 0,
  and the capacity given to `new`.
- `to_vec` returns clones of the held items from oldest to newest.

None of these may panic.
