use task::*;

#[test]
fn basic_example() {
    assert_eq!(
        dedupe_ci(&["apple", "Banana", "APPLE", "cherry", "banana"]),
        vec!["apple", "Banana", "cherry"]
    );
}

#[test]
fn no_duplicates_unchanged() {
    assert_eq!(dedupe_ci(&["one", "two", "three"]), vec!["one", "two", "three"]);
}

#[test]
fn keeps_first_spelling() {
    assert_eq!(dedupe_ci(&["Rust", "rust", "RUST"]), vec!["Rust"]);
}

#[test]
fn order_of_first_appearance() {
    assert_eq!(dedupe_ci(&["b", "a", "B", "c", "A"]), vec!["b", "a", "c"]);
}
