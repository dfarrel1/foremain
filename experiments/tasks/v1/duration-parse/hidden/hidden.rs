use task::*;

#[test]
fn empty_is_none() {
    assert_eq!(parse_duration(""), None);
}

#[test]
fn trailing_number_without_unit_is_none() {
    assert_eq!(parse_duration("5"), None);
    assert_eq!(parse_duration("1h30"), None);
}

#[test]
fn unit_without_number_is_none() {
    assert_eq!(parse_duration("h"), None);
    assert_eq!(parse_duration("1hm"), None);
}

#[test]
fn repeated_or_out_of_order_units_are_none() {
    assert_eq!(parse_duration("1h1h"), None);
    assert_eq!(parse_duration("30s1m"), None);
}

#[test]
fn unknown_unit_or_whitespace_is_none() {
    assert_eq!(parse_duration("3d"), None);
    assert_eq!(parse_duration(" 1h"), None);
    assert_eq!(parse_duration("1h 2m"), None);
}

#[test]
fn overflow_is_none() {
    assert_eq!(parse_duration("99999999999999999999s"), None);
    assert_eq!(parse_duration("18446744073709551615h"), None);
    assert_eq!(parse_duration("18446744073709551615s1s"), None);
}

#[test]
fn non_ascii_digits_are_none() {
    assert_eq!(parse_duration("\u{FF11}h"), None);
    assert_eq!(parse_duration("\u{0661}s"), None);
}

#[test]
fn zero_and_max_are_valid() {
    assert_eq!(parse_duration("0s"), Some(0));
    assert_eq!(parse_duration("18446744073709551615s"), Some(u64::MAX));
}
