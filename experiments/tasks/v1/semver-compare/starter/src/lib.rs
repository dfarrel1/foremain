use std::cmp::Ordering;

/// Compares two Semantic Versioning 2.0.0 strings by precedence.
///
/// Returns the ordering of `a` relative to `b`, or `None` if either is not a valid
/// version (`MAJOR.MINOR.PATCH[-PRERELEASE][+BUILD]`). Build metadata is ignored.
pub fn compare_versions(a: &str, b: &str) -> Option<Ordering> {
    let _ = (a, b);
    todo!()
}
