# Roman numerals both ways

Write two functions that convert between integers and standard Roman numerals.

```rust
pub fn to_roman(n: u32) -> Option<String>
pub fn from_roman(s: &str) -> Option<u32>
```

Standard Roman numerals use the uppercase letters `I V X L C D M` (1, 5, 10, 50, 100,
500, 1000) with the subtractive forms `IV IX XL XC CD CM` (4, 9, 40, 90, 400, 900).
Standard form can express exactly the integers 1 to 3999, and each of those integers has
exactly one standard form (for example 1994 is `MCMXCIV`, 4 is `IV`, never `IIII`).

- `to_roman` returns the standard form of `n`, or `None` if `n` has no standard form.
- `from_roman` returns the value of `s` if `s` is a numeral in standard form, and `None`
  for every other string. In other words, `from_roman` accepts exactly the strings
  `to_roman` can produce.
