//! The name and the logo, one way everywhere.
//!
//! Name: in page text the project is written `foremAIn`. A command, a path or
//! a package name is `foremain` inside `<code>`, `<pre>`, `<kbd>` or `<samp>`.
//! Any other spelling of the word in text outside those (FOREMAIN, Foremain,
//! a bare foremain) is a problem.
//!
//! Logo: every logo picture lives in `site/assets/brand/`. A page or a
//! stylesheet that points at a logo file anywhere else, or a logo file
//! anywhere else under `site/`, is a problem. A logo file is one whose name
//! says lockup, wordmark, mascot, logo, favicon or icon.

use std::fs;
use std::path::{Path, PathBuf};

/// Where the logo files live, under `site/`.
pub const BRAND: &str = "assets/brand/";

const NAME: &str = "foremAIn";
const LOGO_WORDS: &[&str] = &["lockup", "wordmark", "mascot", "logo", "favicon", "icon"];
const IMAGE_EXT: &[&str] = &["svg", "png", "webp", "jpg", "jpeg", "gif", "ico", "avif"];
const SKIP_TAGS: &[&str] = &["code", "pre", "kbd", "samp", "script", "style", "title"];
const VOID: &[&str] = &[
    "br", "img", "input", "meta", "link", "hr", "source", "wbr", "area", "col", "embed", "track",
];

/// Every problem under `site` (the folder `site/`).
pub fn problems(site: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut files = Vec::new();
    walk(site, &mut files);
    for f in &files {
        let rel = f
            .strip_prefix(site)
            .unwrap_or(f)
            .to_string_lossy()
            .replace('\\', "/");
        let ext = f
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if IMAGE_EXT.contains(&ext.as_str()) && is_logo_name(&rel) && !rel.starts_with(BRAND) {
            out.push(format!(
                "site/{rel}: a logo file outside site/{BRAND}\nfix: use the file in site/{BRAND} (lockup, mascot or favicon) and delete this one"
            ));
        }
        if ext == "html" || ext == "css" {
            let text = fs::read_to_string(f).unwrap_or_default();
            for (line, target) in references(&text) {
                if is_logo_name(&target) && !resolves_into_brand(&rel, &target) {
                    out.push(format!(
                        "site/{rel}:{line}: {target} is a logo outside site/{BRAND}\nfix: point at site/{BRAND}lockup-light.svg, lockup-dark.svg, mascot-*.svg or favicon.svg"
                    ));
                }
            }
        }
        if ext == "html" {
            let text = fs::read_to_string(f).unwrap_or_default();
            for (line, word) in name_misspellings(&text) {
                out.push(format!(
                    "site/{rel}:{line}: \"{word}\" in page text\nfix: write foremAIn, or put a command, path or package name in <code>"
                ));
            }
        }
    }
    out
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if p.is_dir() {
            if name != "tools" && name != "target" && !name.starts_with('.') {
                walk(&p, out);
            }
        } else {
            out.push(p);
        }
    }
}

/// The file name of `path` (no folders, no query) names a logo.
fn is_logo_name(path: &str) -> bool {
    let file = path.split(['?', '#']).next().unwrap_or("");
    let base = file.rsplit('/').next().unwrap_or(file).to_ascii_lowercase();
    let Some((stem, ext)) = base.rsplit_once('.') else {
        return false;
    };
    IMAGE_EXT.contains(&ext) && LOGO_WORDS.iter().any(|w| stem.contains(w))
}

/// Whether `target`, referenced from the page or stylesheet at `from`
/// (both under `site/`), resolves into the brand folder.
fn resolves_into_brand(from: &str, target: &str) -> bool {
    if target.starts_with("data:") {
        return false;
    }
    if target.contains("://") {
        return false;
    }
    let file = target.split(['?', '#']).next().unwrap_or("");
    let mut parts: Vec<&str> = from.split('/').collect();
    parts.pop();
    for seg in file.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    parts.join("/").starts_with(BRAND)
}

/// The values of src, href and srcset attributes and of CSS url(...), with
/// their line numbers. A srcset gives each of its candidates.
fn references(text: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    for (n, line) in text.lines().enumerate() {
        for key in ["src=\"", "href=\"", "srcset=\""] {
            let mut rest = line;
            while let Some(i) = rest.find(key) {
                rest = &rest[i + key.len()..];
                let end = rest.find('"').unwrap_or(rest.len());
                let value = &rest[..end];
                if key == "srcset=\"" {
                    for cand in value.split(',') {
                        if let Some(u) = cand.split_whitespace().next() {
                            out.push((n + 1, u.to_owned()));
                        }
                    }
                } else {
                    out.push((n + 1, value.to_owned()));
                }
                rest = &rest[end..];
            }
        }
        let mut rest = line;
        while let Some(i) = rest.find("url(") {
            rest = &rest[i + 4..];
            let end = rest.find(')').unwrap_or(rest.len());
            let value = rest[..end].trim().trim_matches(['"', '\'']);
            out.push((n + 1, value.to_owned()));
            rest = &rest[end..];
        }
    }
    out
}

/// Spellings of the name other than foremAIn in page text, with line numbers.
pub fn name_misspellings(html: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    let mut stack: Vec<String> = Vec::new();
    let bytes = html.as_bytes();
    let mut i = 0;
    let mut line = 1;
    while i < bytes.len() {
        if html[i..].starts_with("<!--") {
            let end = html[i..].find("-->").map_or(bytes.len(), |e| i + e + 3);
            line += html[i..end].matches('\n').count();
            i = end;
            continue;
        }
        if bytes[i] == b'<' {
            let end = html[i..].find('>').map_or(bytes.len(), |e| i + e + 1);
            let tag = &html[i..end];
            line += tag.matches('\n').count();
            let closing = tag.starts_with("</");
            let name: String = tag
                .trim_start_matches('<')
                .trim_start_matches('/')
                .chars()
                .take_while(char::is_ascii_alphanumeric)
                .collect::<String>()
                .to_ascii_lowercase();
            if closing {
                while let Some(t) = stack.pop() {
                    if t == name {
                        break;
                    }
                }
            } else if !name.is_empty() && !tag.ends_with("/>") && !VOID.contains(&name.as_str()) {
                stack.push(name.clone());
                if name == "script" || name == "style" {
                    let close = format!("</{name}");
                    let body_end = html[end..]
                        .to_ascii_lowercase()
                        .find(&close)
                        .map_or(bytes.len(), |e| end + e);
                    line += html[end..body_end].matches('\n').count();
                    i = body_end;
                    continue;
                }
            }
            i = end;
            continue;
        }
        let end = html[i..].find('<').map_or(bytes.len(), |e| i + e);
        let text = &html[i..end];
        if !stack.iter().any(|t| SKIP_TAGS.contains(&t.as_str())) {
            for (off, word) in words_named(text) {
                if word != NAME {
                    out.push((line + text[..off].matches('\n').count(), word));
                }
            }
        }
        line += text.matches('\n').count();
        i = end;
    }
    out
}

/// Each case-insensitive "foremain" in `text` that stands as a word (not part
/// of a longer word, a path or a URL), with its byte offset.
fn words_named(text: &str) -> Vec<(usize, String)> {
    let lower = text.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(i) = lower[from..].find("foremain") {
        let at = from + i;
        let end = at + "foremain".len();
        let before = text[..at].chars().next_back();
        let after = text[end..].chars().next();
        let in_word = before.is_some_and(|c| c.is_alphanumeric() || "_/.$-".contains(c))
            || after.is_some_and(|c| c.is_alphanumeric() || "_/".contains(c));
        let in_url = text[..at]
            .rsplit(char::is_whitespace)
            .next()
            .is_some_and(|w| w.contains("://"));
        let path_ext = after == Some('.')
            && text[end + 1..]
                .chars()
                .next()
                .is_some_and(char::is_alphabetic);
        if !in_word && !in_url && !path_ext {
            out.push((at, text[at..end].to_owned()));
        }
        from = end;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_name_outside_code_must_be_foremain_with_ai() {
        let html = "<p>foremAIn runs <code>foremain top</code>.</p>\n<h2>FOREMAIN</h2><p>Foremain and foremain-lite and foremAIn-lite and foremain.yaml</p>";
        let bad: Vec<String> = name_misspellings(html)
            .into_iter()
            .map(|(_, w)| w)
            .collect();
        assert_eq!(bad, vec!["FOREMAIN", "Foremain", "foremain"]);
    }

    #[test]
    fn script_style_and_comments_are_not_page_text() {
        let html = "<!-- foremain --><script>const foremain = 1;</script><style>.foremain{}</style><p>foremAIn</p>";
        assert!(name_misspellings(html).is_empty());
    }

    #[test]
    fn a_bare_command_word_in_text_is_reported() {
        let html = "<p>the skill and foremain memory</p>";
        assert_eq!(name_misspellings(html).len(), 1);
    }

    #[test]
    fn logo_references_must_resolve_into_the_brand_folder() {
        assert!(resolves_into_brand(
            "skills/memory/index.html",
            "../../assets/brand/lockup-light.svg"
        ));
        assert!(!resolves_into_brand("index.html", "assets/icon.svg"));
        assert!(is_logo_name("../assets/brand/mascot-dark.svg"));
        assert!(!is_logo_name("assets/tiles/inchworm.jpg"));
        assert!(!is_logo_name("assets/site.css"));
    }
}
