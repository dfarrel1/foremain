use task::*;

fn v(xs: &[&str]) -> Option<Vec<String>> {
    Some(xs.iter().map(|s| s.to_string()).collect())
}

#[test]
fn doubled_quotes_become_one() {
    assert_eq!(
        split_csv_line("\"she said \"\"no\"\"\",x"),
        v(&["she said \"no\"", "x"])
    );
}

#[test]
fn empty_line_is_one_empty_field() {
    assert_eq!(split_csv_line(""), v(&[""]));
}

#[test]
fn trailing_comma_gives_trailing_empty_field() {
    assert_eq!(split_csv_line("a,"), v(&["a", ""]));
    assert_eq!(split_csv_line(","), v(&["", ""]));
}

#[test]
fn empty_quoted_field() {
    assert_eq!(split_csv_line("\"\",b"), v(&["", "b"]));
}

#[test]
fn unterminated_quote_is_none() {
    assert_eq!(split_csv_line("\"abc,def"), None);
    assert_eq!(split_csv_line("a,\""), None);
}

#[test]
fn text_after_closing_quote_is_none() {
    assert_eq!(split_csv_line("\"ab\"c,d"), None);
}

#[test]
fn quote_inside_unquoted_field_is_none() {
    assert_eq!(split_csv_line("ab\"c,d"), None);
}

#[test]
fn unicode_content() {
    assert_eq!(
        split_csv_line("\"café, crème\",naïve,日本"),
        v(&["café, crème", "naïve", "日本"])
    );
}
