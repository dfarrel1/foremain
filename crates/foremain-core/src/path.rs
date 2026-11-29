//! Lexical path helpers: no filesystem access, so `..` is resolved by text,
//! the way a guard must read a path that may not exist yet.

/// Join `rel` onto `base` as git and `cd` do: an absolute `rel` replaces
/// `base`.
pub fn join(base: &str, rel: &str) -> String {
    if rel.starts_with('/') || base.is_empty() {
        rel.to_owned()
    } else if base.ends_with('/') {
        format!("{base}{rel}")
    } else {
        format!("{base}/{rel}")
    }
}

/// Normalize `.` and `..` components and repeated slashes, by text.
/// `..` above the root stays at the root; a relative path keeps leading
/// `..` components.
pub fn normalize(p: &str) -> String {
    let abs = p.starts_with('/');
    let mut out: Vec<&str> = Vec::new();
    for c in p.split('/') {
        match c {
            "" | "." => {}
            ".." => {
                if out.last().is_some_and(|l| *l != "..") {
                    out.pop();
                } else if !abs {
                    out.push("..");
                }
            }
            c => out.push(c),
        }
    }
    let body = out.join("/");
    if abs {
        format!("/{body}")
    } else if body.is_empty() {
        ".".to_owned()
    } else {
        body
    }
}

/// Expand a leading `~` or `~/` against `home`. `~user` is not expanded
/// (returns `None`), because its value depends on the system.
pub fn expand_tilde(p: &str, home: Option<&str>) -> Option<String> {
    if p == "~" {
        return home.map(str::to_owned);
    }
    if let Some(rest) = p.strip_prefix("~/") {
        return home.map(|h| join(h, rest));
    }
    if p.starts_with('~') {
        return None;
    }
    Some(p.to_owned())
}

/// True when `p` is `root` or inside it (both normalized absolute paths).
pub fn is_within(p: &str, root: &str) -> bool {
    let root = root.trim_end_matches('/');
    p == root || p.strip_prefix(root).is_some_and(|r| r.starts_with('/'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_resolves_by_text() {
        assert_eq!(normalize("/a/b/../c/./d/"), "/a/c/d");
        assert_eq!(normalize("/a/.."), "/");
        assert_eq!(normalize("/.."), "/");
        assert_eq!(normalize("a/../../b"), "../b");
        assert_eq!(normalize("a/.."), ".");
    }

    #[test]
    fn join_and_tilde() {
        assert_eq!(join("/a", "b"), "/a/b");
        assert_eq!(join("/a", "/b"), "/b");
        assert_eq!(expand_tilde("~/x", Some("/h")).as_deref(), Some("/h/x"));
        assert_eq!(expand_tilde("~bob/x", Some("/h")), None);
        assert!(is_within("/a/b", "/a"));
        assert!(!is_within("/ab", "/a"));
    }
}
