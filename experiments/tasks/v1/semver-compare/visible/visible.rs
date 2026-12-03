use std::cmp::Ordering;
use task::*;

#[test]
fn patch_less() {
    assert_eq!(compare_versions("1.2.3", "1.2.4"), Some(Ordering::Less));
}

#[test]
fn major_greater() {
    assert_eq!(compare_versions("2.0.0", "1.9.9"), Some(Ordering::Greater));
}

#[test]
fn numeric_not_lexical() {
    assert_eq!(compare_versions("1.10.0", "1.9.0"), Some(Ordering::Greater));
}

#[test]
fn prerelease_below_release() {
    assert_eq!(compare_versions("1.0.0-alpha", "1.0.0"), Some(Ordering::Less));
}

#[test]
fn equal_versions() {
    assert_eq!(compare_versions("3.4.5", "3.4.5"), Some(Ordering::Equal));
}
