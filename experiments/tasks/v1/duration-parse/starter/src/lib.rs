/// Parses a compact duration such as `"1h30m15s"` into a number of seconds.
///
/// Components are ASCII digits followed by one of `h`, `m`, `s`; each unit appears at
/// most once and in that order. Returns `None` for any input that is not a valid
/// duration, or whose total does not fit in a `u64`. Never panics.
pub fn parse_duration(s: &str) -> Option<u64> {
    let _ = s;
    todo!()
}
