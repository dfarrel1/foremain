use task::*;

#[test]
fn empty_text_gives_no_lines() {
    assert_eq!(wrap("", 10), Vec::<String>::new());
}

#[test]
fn whitespace_only_gives_no_lines() {
    assert_eq!(wrap("   \n\t ", 10), Vec::<String>::new());
}

#[test]
fn runs_of_whitespace_collapse() {
    assert_eq!(wrap("  one   two\tthree\nfour  ", 9), vec!["one two", "three", "four"]);
}

#[test]
fn long_word_on_its_own_line() {
    assert_eq!(
        wrap("a extraordinarily b", 5),
        vec!["a", "extraordinarily", "b"]
    );
}

#[test]
fn width_counts_characters_not_bytes() {
    assert_eq!(wrap("héllo wörld", 11), vec!["héllo wörld"]);
    assert_eq!(wrap("日本 語の 文", 5), vec!["日本 語の", "文"]);
}

#[test]
fn width_zero_puts_each_word_alone() {
    assert_eq!(wrap("a b", 0), vec!["a", "b"]);
}
