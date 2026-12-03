/// Parses a compact duration such as `"1h30m15s"` into a number of seconds.
///
/// Components are ASCII digits followed by one of `h`, `m`, `s`; each unit appears at
/// most once and in that order. Returns `None` for any input that is not a valid
/// duration, or whose total does not fit in a `u64`. Never panics.
pub fn parse_duration(s: &str) -> Option<u64> {
    if s.is_empty() {
        return None;
    }
    let mut total: u64 = 0;
    let mut current: Option<u64> = None;
    // Index of the last unit used in "hms"; the next unit must have a larger index.
    let mut last_unit: Option<usize> = None;
    for c in s.chars() {
        if c.is_ascii_digit() {
            let d = c as u64 - '0' as u64;
            current = Some(current.unwrap_or(0).checked_mul(10)?.checked_add(d)?);
        } else {
            let (idx, mult) = match c {
                'h' => (0, 3600u64),
                'm' => (1, 60),
                's' => (2, 1),
                _ => return None,
            };
            if let Some(prev) = last_unit {
                if idx <= prev {
                    return None;
                }
            }
            let n = current.take()?;
            total = total.checked_add(n.checked_mul(mult)?)?;
            last_unit = Some(idx);
        }
    }
    if current.is_some() {
        return None;
    }
    Some(total)
}
