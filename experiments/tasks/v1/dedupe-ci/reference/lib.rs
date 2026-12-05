use std::collections::HashSet;

/// Removes duplicates, keeping the first occurrence of each item as given.
///
/// Items are duplicates when equal after ignoring letter case (all scripts, not only
/// ASCII) and leading/trailing whitespace. Order of first appearance is preserved.
pub fn dedupe_ci(items: &[&str]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for item in items {
        let key = item.trim().to_lowercase();
        if seen.insert(key) {
            out.push(item.to_string());
        }
    }
    out
}
