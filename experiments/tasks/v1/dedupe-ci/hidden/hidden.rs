use task::*;

#[test]
fn empty_input() {
    assert_eq!(dedupe_ci(&[]), Vec::<String>::new());
}

#[test]
fn non_ascii_case() {
    assert_eq!(dedupe_ci(&["Été", "été", "ÉTÉ"]), vec!["Été"]);
    assert_eq!(dedupe_ci(&["ΩMEGA", "ωmega"]), vec!["ΩMEGA"]);
}

#[test]
fn surrounding_whitespace_ignored() {
    assert_eq!(dedupe_ci(&["  pear", "Pear ", "pear"]), vec!["  pear"]);
}

#[test]
fn inner_whitespace_matters() {
    assert_eq!(dedupe_ci(&["a b", "ab"]), vec!["a b", "ab"]);
}

#[test]
fn empty_strings_and_blank_strings_are_duplicates() {
    assert_eq!(dedupe_ci(&["", "  ", "x", "\t"]), vec!["", "x"]);
}

#[test]
fn single_item() {
    assert_eq!(dedupe_ci(&["Only"]), vec!["Only"]);
}
