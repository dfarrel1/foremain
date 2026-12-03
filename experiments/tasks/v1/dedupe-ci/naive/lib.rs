use std::collections::HashSet;

/// Removes duplicates, keeping the first occurrence of each item as given.
pub fn dedupe_ci(items: &[&str]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for item in items {
        if seen.insert(item.to_ascii_lowercase()) {
            out.push(item.to_string());
        }
    }
    out
}
