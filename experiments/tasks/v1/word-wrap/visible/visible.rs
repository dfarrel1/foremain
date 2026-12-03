use task::*;

#[test]
fn basic_example() {
    assert_eq!(wrap("the quick brown fox", 10), vec!["the quick", "brown fox"]);
}

#[test]
fn fits_on_one_line() {
    assert_eq!(wrap("hello world", 20), vec!["hello world"]);
}

#[test]
fn exact_width() {
    assert_eq!(wrap("abc def ghi", 7), vec!["abc def", "ghi"]);
}

#[test]
fn one_word_per_line() {
    assert_eq!(wrap("aa bb cc", 3), vec!["aa", "bb", "cc"]);
}
