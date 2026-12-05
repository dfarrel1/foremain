use task::*;

fn v(xs: &[&str]) -> Option<Vec<String>> {
    Some(xs.iter().map(|s| s.to_string()).collect())
}

#[test]
fn plain_fields() {
    assert_eq!(split_csv_line("a,b,c"), v(&["a", "b", "c"]));
}

#[test]
fn quoted_comma() {
    assert_eq!(split_csv_line("a,\"b,c\",d"), v(&["a", "b,c", "d"]));
}

#[test]
fn empty_middle_field() {
    assert_eq!(split_csv_line("x,,z"), v(&["x", "", "z"]));
}

#[test]
fn quoted_simple_field() {
    assert_eq!(split_csv_line("1,\"two\",3"), v(&["1", "two", "3"]));
}
