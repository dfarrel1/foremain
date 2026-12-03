use task::*;

#[test]
fn zero_has_no_form() {
    assert_eq!(to_roman(0), None);
}

#[test]
fn range_boundaries() {
    assert_eq!(to_roman(3999).as_deref(), Some("MMMCMXCIX"));
    assert_eq!(to_roman(4000), None);
    assert_eq!(to_roman(u32::MAX), None);
}

#[test]
fn empty_string_is_none() {
    assert_eq!(from_roman(""), None);
}

#[test]
fn non_standard_repetition_is_none() {
    assert_eq!(from_roman("IIII"), None);
    assert_eq!(from_roman("VV"), None);
    assert_eq!(from_roman("MMMM"), None);
}

#[test]
fn invalid_subtraction_is_none() {
    assert_eq!(from_roman("IC"), None);
    assert_eq!(from_roman("IL"), None);
    assert_eq!(from_roman("XM"), None);
    assert_eq!(from_roman("IIX"), None);
}

#[test]
fn lowercase_and_other_chars_are_none() {
    assert_eq!(from_roman("xiv"), None);
    assert_eq!(from_roman("X IV"), None);
    assert_eq!(from_roman("Ⅻ"), None);
}

#[test]
fn full_round_trip() {
    for n in 1..=3999 {
        assert_eq!(from_roman(&to_roman(n).unwrap()), Some(n));
    }
}
