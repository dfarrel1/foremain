# Compare semantic versions

Write a function that compares two version strings by Semantic Versioning 2.0.0
precedence.

```rust
use std::cmp::Ordering;
pub fn compare_versions(a: &str, b: &str) -> Option<Ordering>
```

A version is `MAJOR.MINOR.PATCH`, optionally followed by `-PRERELEASE`, optionally
followed by `+BUILD`.

- `MAJOR`, `MINOR` and `PATCH` are non-negative integers in ASCII digits with no
  leading zeros (`0` itself is fine). They compare numerically, left to right.
- `PRERELEASE` is one or more dot-separated identifiers. Each identifier is non-empty
  and made of ASCII letters, digits and `-`. An identifier of digits only is numeric and
  has no leading zeros.
- `BUILD` is one or more dot-separated non-empty identifiers of ASCII letters, digits
  and `-`. It is ignored for precedence.

Precedence follows the specification: when the three numbers are equal, a version with
a pre-release is lower than the same version without one. Two pre-releases compare
identifier by identifier: numeric identifiers compare numerically, other identifiers
compare by ASCII order, a numeric identifier is lower than a non-numeric one, and if
all shared identifiers are equal the one with fewer identifiers is lower.

Examples: `1.2.3 < 1.2.4`, `1.10.0 > 1.9.0`, `1.0.0-alpha < 1.0.0`.

Return `Some(ordering)` of `a` relative to `b`, or `None` if either string is not a
valid version as described. Numbers must fit in a `u64`. It must never panic.
