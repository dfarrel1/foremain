/// Parses a compact duration such as `"1h30m15s"` into a number of seconds.
pub fn parse_duration(s: &str) -> Option<u64> {
    let mut total = 0u64;
    let mut current = 0u64;
    for c in s.chars() {
        if let Some(d) = c.to_digit(10) {
            current = current * 10 + d as u64;
        } else {
            let mult = match c {
                'h' => 3600,
                'm' => 60,
                's' => 1,
                _ => return None,
            };
            total += current * mult;
            current = 0;
        }
    }
    Some(total)
}
