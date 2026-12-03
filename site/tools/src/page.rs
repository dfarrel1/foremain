//! Reading and rewriting `site/index.html`.

use std::fs;

use crate::root;

pub fn path() -> std::path::PathBuf {
    root().join("site/index.html")
}

pub fn read() -> Result<String, String> {
    fs::read_to_string(path()).map_err(|e| format!("site/index.html: {e}"))
}

pub fn write(text: &str) -> Result<(), String> {
    fs::write(path(), text).map_err(|e| format!("site/index.html: {e}"))
}

/// Replace what lies between `<!-- <name>:start -->` and `<!-- <name>:end -->`.
pub fn replace_between(html: &str, name: &str, body: &str) -> Result<String, String> {
    let (open, close) = (
        format!("<!-- {name}:start -->"),
        format!("<!-- {name}:end -->"),
    );
    let a = html
        .find(&open)
        .ok_or_else(|| format!("site/index.html: no {open}"))?
        + open.len();
    let b = html[a..]
        .find(&close)
        .ok_or_else(|| format!("site/index.html: no {close}"))?
        + a;
    Ok(format!("{}{body}{}", &html[..a], &html[b..]))
}

/// What lies between the markers, if they are there.
pub fn between<'a>(html: &'a str, name: &str) -> Option<&'a str> {
    let (open, close) = (
        format!("<!-- {name}:start -->"),
        format!("<!-- {name}:end -->"),
    );
    let a = html.find(&open)? + open.len();
    let b = html[a..].find(&close)? + a;
    Some(&html[a..b])
}

/// Every `data-measure="<key>">value<` on the page, in order.
pub fn stated(html: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let tag = "data-measure=\"";
    let mut rest = html;
    while let Some(i) = rest.find(tag) {
        rest = &rest[i + tag.len()..];
        let Some(q) = rest.find('"') else { break };
        let key = rest[..q].to_owned();
        let after = &rest[q..];
        let Some(gt) = after.find('>') else { break };
        let val_start = &after[gt + 1..];
        let end = val_start.find('<').unwrap_or(val_start.len());
        out.push((key, val_start[..end].to_owned()));
        rest = val_start;
    }
    out
}

/// Set every `data-measure="<key>"` element's text to `value`.
pub fn set_measure(html: &str, key: &str, value: &str) -> String {
    let tag = format!("data-measure=\"{key}\"");
    let mut out = String::new();
    let mut rest = html;
    while let Some(i) = rest.find(&tag) {
        let after = &rest[i..];
        let Some(gt) = after.find('>') else { break };
        let val = &after[gt + 1..];
        let end = val.find('<').unwrap_or(val.len());
        out.push_str(&rest[..i + gt + 1]);
        out.push_str(value);
        rest = &val[end..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measures_round_trip() {
        let h = "<b data-measure=\"a\" class=\"n\">1</b> <i data-measure=\"b\">x</i>";
        assert_eq!(
            stated(h),
            vec![("a".into(), "1".into()), ("b".into(), "x".into())]
        );
        let h2 = set_measure(h, "a", "7");
        assert_eq!(stated(&h2)[0].1, "7");
        assert_eq!(stated(&h2)[1].1, "x");
    }

    #[test]
    fn markers() {
        let h = "x<!-- c:start -->old<!-- c:end -->y";
        assert_eq!(between(h, "c"), Some("old"));
        assert_eq!(
            replace_between(h, "c", "new").unwrap(),
            "x<!-- c:start -->new<!-- c:end -->y"
        );
    }
}
