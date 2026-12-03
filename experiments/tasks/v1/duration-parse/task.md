# Parse a duration

Write a function that turns a compact duration string into a number of seconds.

```rust
pub fn parse_duration(s: &str) -> Option<u64>
```

A duration is one or more components written with no separators. Each component is a
whole number written in ASCII digits followed immediately by a unit letter:

- `h` hours (3600 seconds)
- `m` minutes (60 seconds)
- `s` seconds

Each unit may appear at most once, and units that do appear must be in the order
`h`, `m`, `s`. Examples: `"1h30m15s"` is 5415, `"45s"` is 45, `"2h"` is 7200,
`"10m5s"` is 605.

The function returns `Some(total_seconds)` for a valid duration and `None` for any input
that is not a valid duration as described above, including any input whose total does
not fit in a `u64`. It must never panic.
