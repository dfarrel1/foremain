//! A harness's config files as `adapter install|uninstall|status` sees them:
//! a file as read ([`FileState`]), what a step would do to it
//! ([`FileChange`]), and what status says about it ([`Status`]). The
//! functions here take files already read and touch no filesystem.

use std::path::{Path, PathBuf};

use serde_json::Value;

/// A file as read: its path and its text, `None` when absent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileState {
    /// Where the file is.
    pub path: PathBuf,
    /// Its text; `None` when the file does not exist.
    pub text: Option<String>,
}

/// What a step would do to one file: its text before and after, `None` when
/// absent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileChange {
    /// Where the file is.
    pub path: PathBuf,
    /// Its text now; `None` when the file does not exist.
    pub before: Option<String>,
    /// Its text after the step; `None` when the step removes it.
    pub after: Option<String>,
}

impl FileChange {
    /// True when the step changes the file.
    pub fn changed(&self) -> bool {
        self.before != self.after
    }
}

/// What `adapter status` says about a harness's wiring: the lines it prints
/// and whether everything is in place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    /// The lines to print, in order.
    pub lines: Vec<String>,
    /// True when the wiring is complete.
    pub ok: bool,
}

/// `v` as pretty JSON with a trailing newline: how foremAIn writes a config
/// file.
pub fn pretty_json(v: &Value) -> String {
    let mut s = serde_json::to_string_pretty(v).unwrap_or_default();
    s.push('\n');
    s
}

/// `text` parsed as JSON. The error names `path`.
pub fn parse_json(path: &Path, text: &str) -> Result<Value, String> {
    serde_json::from_str(text).map_err(|e| format!("{} is not valid JSON: {e}", path.display()))
}

/// `text` parsed as JSON; blank text is an empty object. The error names
/// `path`.
pub fn parse_json_or_empty(path: &Path, text: &str) -> Result<Value, String> {
    if text.trim().is_empty() {
        return Ok(serde_json::json!({}));
    }
    parse_json(path, text)
}

/// The text a JSON config file has after a step that left `doc`: the file's
/// own bytes when `doc` equals what it already held, no file when uninstall
/// left it `empty`, otherwise `doc` as pretty JSON.
pub fn json_after(before: Option<&str>, doc: &Value, install: bool, empty: bool) -> Option<String> {
    let unchanged = before
        .and_then(|b| serde_json::from_str::<Value>(b).ok())
        .is_some_and(|b| b == *doc);
    match before {
        Some(b) if unchanged => Some(b.to_owned()),
        _ if !install && empty => None,
        _ => Some(pretty_json(doc)),
    }
}

/// The change install (`merge`) or uninstall (`strip`) makes to a JSON
/// config file, and what `merge` returned. An absent file starts as `{}`; a
/// `merge` error names the file.
pub(crate) fn json_change<T>(
    file: &FileState,
    install: bool,
    merge: impl FnOnce(&mut Value) -> Result<T, String>,
    strip: impl FnOnce(&mut Value),
) -> Result<(FileChange, Option<T>), String> {
    let mut doc = match &file.text {
        Some(t) => parse_json_or_empty(&file.path, t)?,
        None => serde_json::json!({}),
    };
    let merged = if install {
        Some(merge(&mut doc).map_err(|e| format!("{}: {e}", file.path.display()))?)
    } else {
        strip(&mut doc);
        None
    };
    let empty = doc.as_object().is_some_and(serde_json::Map::is_empty);
    let after = json_after(file.text.as_deref(), &doc, install, empty);
    let change = FileChange {
        path: file.path.clone(),
        before: file.text.clone(),
        after,
    };
    Ok((change, merged))
}

/// The status line of a JSON hooks file read with `parse` (`<path>: N of M
/// events wired`, its parse error, or `<path>: absent`), and the parsed
/// document when there is one.
pub(crate) fn wired_status(
    file: &FileState,
    parse: fn(&Path, &str) -> Result<Value, String>,
    wired: fn(&Value) -> (Vec<&'static str>, Vec<&'static str>),
) -> (Status, Option<Value>) {
    let Some(text) = &file.text else {
        let line = format!("{}: absent", file.path.display());
        return (
            Status {
                lines: vec![line],
                ok: false,
            },
            None,
        );
    };
    match parse(&file.path, text) {
        Ok(doc) => {
            let (have, lack) = wired(&doc);
            let line = format!(
                "{}: {} of {} events wired{}",
                file.path.display(),
                have.len(),
                have.len() + lack.len(),
                if lack.is_empty() {
                    String::new()
                } else {
                    format!(" (missing: {})", lack.join(", "))
                }
            );
            let status = Status {
                lines: vec![line],
                ok: lack.is_empty(),
            };
            (status, Some(doc))
        }
        Err(e) => (
            Status {
                lines: vec![e],
                ok: false,
            },
            None,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blank_text_is_an_empty_object_and_bad_json_names_the_file() {
        let p = Path::new("/r/x.json");
        assert_eq!(
            parse_json_or_empty(p, " \n").unwrap(),
            serde_json::json!({})
        );
        let e = parse_json_or_empty(p, "{").unwrap_err();
        assert!(e.starts_with("/r/x.json is not valid JSON: "), "{e}");
    }

    #[test]
    fn parse_json_refuses_blank_text_with_the_same_error_shape() {
        let p = Path::new("/r/x.json");
        assert_eq!(
            parse_json(p, "{\"a\":1}").unwrap(),
            serde_json::json!({"a": 1})
        );
        let e = parse_json(p, "").unwrap_err();
        assert!(e.starts_with("/r/x.json is not valid JSON: "), "{e}");
    }

    #[test]
    fn json_after_keeps_equal_bytes_and_drops_an_emptied_file() {
        let doc = serde_json::json!({"a": 1});
        assert_eq!(
            json_after(Some("{ \"a\" :1 }"), &doc, true, false).as_deref(),
            Some("{ \"a\" :1 }")
        );
        assert_eq!(
            json_after(None, &doc, true, false).as_deref(),
            Some("{\n  \"a\": 1\n}\n")
        );
        let empty = serde_json::json!({});
        assert_eq!(json_after(Some("{\"b\":2}"), &empty, false, true), None);
        assert_eq!(
            json_after(Some("{\"b\":2}"), &empty, true, true).as_deref(),
            Some("{}\n")
        );
    }
}
