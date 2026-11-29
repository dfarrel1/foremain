//! Read single keys from a repo marker (`.foremain.yaml`, or the version 1
//! `.claude/agent-workflow.yaml`) without a YAML library.
//!
//! The phase 4 tools need only a handful of scalar keys (`trunk`,
//! `tracker_dir`, the record directories). This reader handles the shapes
//! those keys take: `key: value` at the top level, and `parent:` followed by
//! indented `child: value` lines, read as `parent.child`. Comments and one
//! pair of surrounding quotes are stripped. Anything else (lists, flow maps,
//! multi-line strings) is not a scalar and reads as absent.

/// The value of `key` in `text`, or `None` when absent or empty.
///
/// A dotted key `a.b` reads `b:` indented under a top-level `a:`.
pub fn get(text: &str, key: &str) -> Option<String> {
    let (parent, child) = match key.split_once('.') {
        Some((p, c)) => (Some(p), c),
        None => (None, key),
    };
    let mut in_parent = false;
    for raw in text.lines() {
        let line = raw.trim_end();
        if line.trim_start().starts_with('#') || line.trim().is_empty() {
            continue;
        }
        let indented = line.starts_with(' ') || line.starts_with('\t');
        let body = line.trim_start();
        match parent {
            None => {
                if indented {
                    continue;
                }
                if let Some(v) = value_of(body, child) {
                    return scalar(v);
                }
            }
            Some(p) => {
                if !indented {
                    in_parent = body
                        .strip_prefix(p)
                        .and_then(|r| r.strip_prefix(':'))
                        .is_some_and(|r| strip_comment(r).trim().is_empty());
                    continue;
                }
                if in_parent && let Some(v) = value_of(body, child) {
                    return scalar(v);
                }
            }
        }
    }
    None
}

/// The raw text after `key:` when `body` is that key's line.
fn value_of<'a>(body: &'a str, key: &str) -> Option<&'a str> {
    body.strip_prefix(key)?.strip_prefix(':')
}

/// The scalar value of the raw text after a key; `None` when empty.
fn scalar(raw: &str) -> Option<String> {
    let v = unquote(strip_comment(raw).trim());
    (!v.is_empty()).then(|| v.to_owned())
}

fn strip_comment(s: &str) -> &str {
    // A `#` starts a comment only at the start or after whitespace, as in YAML.
    let bytes = s.as_bytes();
    for (i, b) in bytes.iter().enumerate() {
        if *b == b'#' && (i == 0 || bytes[i - 1].is_ascii_whitespace()) {
            return &s[..i];
        }
    }
    s
}

fn unquote(s: &str) -> &str {
    for q in ['"', '\''] {
        if let Some(inner) = s.strip_prefix(q).and_then(|r| r.strip_suffix(q)) {
            return inner;
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::get;

    #[test]
    fn top_level_value_comment_and_quotes() {
        let t = "trunk: develop  # comment\nbus: \"team\"\nx: 'y'\n";
        assert_eq!(get(t, "trunk").as_deref(), Some("develop"));
        assert_eq!(get(t, "bus").as_deref(), Some("team"));
        assert_eq!(get(t, "x").as_deref(), Some("y"));
        assert_eq!(get(t, "missing"), None);
    }

    #[test]
    fn prefix_of_another_key_does_not_match() {
        let t = "trunk_name: a\ntrunk: b\n";
        assert_eq!(get(t, "trunk").as_deref(), Some("b"));
    }

    #[test]
    fn hash_inside_a_value_is_kept() {
        assert_eq!(get("check: make#1\n", "check").as_deref(), Some("make#1"));
    }

    #[test]
    fn empty_value_is_absent() {
        assert_eq!(get("trunk:\n", "trunk"), None);
        assert_eq!(get("trunk: \"\"\n", "trunk"), None);
    }

    #[test]
    fn nested_key_under_its_parent_only() {
        let t = "records:\n  adr_dir: decisions\n  findings_dir: f # c\nother:\n  adr_dir: wrong\n";
        assert_eq!(get(t, "records.adr_dir").as_deref(), Some("decisions"));
        assert_eq!(get(t, "records.findings_dir").as_deref(), Some("f"));
        assert_eq!(get(t, "adr_dir"), None, "indented keys are not top level");
        assert_eq!(get(t, "other.adr_dir").as_deref(), Some("wrong"));
    }
}
