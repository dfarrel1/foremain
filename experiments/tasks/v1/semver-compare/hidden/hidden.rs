use std::cmp::Ordering;
use task::*;

#[test]
fn numeric_prerelease_identifiers_compare_numerically() {
    assert_eq!(compare_versions("1.0.0-alpha.2", "1.0.0-alpha.10"), Some(Ordering::Less));
    assert_eq!(compare_versions("1.0.0-rc.11", "1.0.0-rc.9"), Some(Ordering::Greater));
}

#[test]
fn fewer_identifiers_is_lower() {
    assert_eq!(compare_versions("1.0.0-alpha", "1.0.0-alpha.1"), Some(Ordering::Less));
}

#[test]
fn numeric_identifier_below_alphanumeric() {
    assert_eq!(compare_versions("1.0.0-beta.99", "1.0.0-beta.x"), Some(Ordering::Less));
}

#[test]
fn build_metadata_ignored() {
    assert_eq!(compare_versions("1.0.0+build.7", "1.0.0+other"), Some(Ordering::Equal));
    assert_eq!(compare_versions("1.0.0-rc.1+b1", "1.0.0"), Some(Ordering::Less));
}

#[test]
fn malformed_core_is_none() {
    assert_eq!(compare_versions("1.2", "1.2.0"), None);
    assert_eq!(compare_versions("1.2.3.4", "1.2.3"), None);
    assert_eq!(compare_versions("1.x.3", "1.2.3"), None);
    assert_eq!(compare_versions("", "1.0.0"), None);
}

#[test]
fn leading_zeros_are_none() {
    assert_eq!(compare_versions("01.2.3", "1.2.3"), None);
    assert_eq!(compare_versions("1.0.0-alpha.01", "1.0.0"), None);
}

#[test]
fn empty_identifiers_are_none() {
    assert_eq!(compare_versions("1.0.0-", "1.0.0"), None);
    assert_eq!(compare_versions("1.0.0-a..b", "1.0.0"), None);
    assert_eq!(compare_versions("1.0.0+", "1.0.0"), None);
}

#[test]
fn overflow_and_non_ascii_are_none() {
    assert_eq!(compare_versions("18446744073709551616.0.0", "1.0.0"), None);
    assert_eq!(compare_versions("1.0.0-βeta", "1.0.0"), None);
}
