const TABLE: [(u32, &str); 13] = [
    (1000, "M"), (900, "CM"), (500, "D"), (400, "CD"), (100, "C"), (90, "XC"),
    (50, "L"), (40, "XL"), (10, "X"), (9, "IX"), (5, "V"), (4, "IV"), (1, "I"),
];

/// Converts `n` to its standard Roman numeral, or `None` if it has no standard form.
pub fn to_roman(n: u32) -> Option<String> {
    if !(1..=3999).contains(&n) {
        return None;
    }
    let mut n = n;
    let mut out = String::new();
    for &(value, sym) in TABLE.iter() {
        while n >= value {
            out.push_str(sym);
            n -= value;
        }
    }
    Some(out)
}

/// Parses a standard-form Roman numeral. Accepts exactly the strings `to_roman`
/// can produce and returns `None` for everything else.
pub fn from_roman(s: &str) -> Option<u32> {
    // Read the value with the additive/subtractive rule, then accept it only if the
    // standard form of that value is exactly `s`.
    let mut total: u32 = 0;
    let mut prev = 0u32;
    for c in s.chars().rev() {
        let v = match c {
            'I' => 1, 'V' => 5, 'X' => 10, 'L' => 50,
            'C' => 100, 'D' => 500, 'M' => 1000,
            _ => return None,
        };
        if v < prev {
            total = total.checked_sub(v)?;
        } else {
            total = total.checked_add(v)?;
            prev = v;
        }
    }
    if to_roman(total)?.as_str() == s {
        Some(total)
    } else {
        None
    }
}
