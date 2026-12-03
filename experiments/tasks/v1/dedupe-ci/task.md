# Case-insensitive dedupe

Write a function that removes duplicates from a list of strings while keeping the order
of first appearance.

```rust
pub fn dedupe_ci(items: &[&str]) -> Vec<String>
```

Two items count as duplicates when they are equal after ignoring letter case and
ignoring leading and trailing whitespace. Case is compared for all letters, not only
English ones (so `"Été"` and `"été"` are duplicates). The result keeps the first
occurrence of each item exactly as it was given, and drops later duplicates. Order of
the kept items is the order in which they first appeared.

Example: `["apple", "Banana", "APPLE", "cherry", "banana"]` gives
`["apple", "Banana", "cherry"]`.
