use task::*;

#[test]
fn full_duration() {
    assert_eq!(parse_duration("1h30m15s"), Some(5415));
}

#[test]
fn seconds_only() {
    assert_eq!(parse_duration("45s"), Some(45));
}

#[test]
fn hours_only() {
    assert_eq!(parse_duration("2h"), Some(7200));
}

#[test]
fn minutes_and_seconds() {
    assert_eq!(parse_duration("10m5s"), Some(605));
}
