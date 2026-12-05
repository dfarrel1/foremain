use task::*;

#[test]
fn to_roman_examples() {
    assert_eq!(to_roman(1994).as_deref(), Some("MCMXCIV"));
    assert_eq!(to_roman(4).as_deref(), Some("IV"));
    assert_eq!(to_roman(58).as_deref(), Some("LVIII"));
}

#[test]
fn from_roman_examples() {
    assert_eq!(from_roman("MCMXCIV"), Some(1994));
    assert_eq!(from_roman("IX"), Some(9));
    assert_eq!(from_roman("LVIII"), Some(58));
}

#[test]
fn round_trip_small() {
    for n in 1..=50 {
        assert_eq!(from_roman(&to_roman(n).unwrap()), Some(n));
    }
}
