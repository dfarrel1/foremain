//! The design system, held: every page builds on `site/design/system.css`.
//!
//! - Every HTML page links `design/system.css` as its first stylesheet.
//! - No colour literal (`#hex`, `rgb()`, `hsl()`) in a stylesheet, a `<style>`
//!   block, a `style=""` attribute or an inline SVG's `fill`/`stroke`, outside
//!   `site/design/system.css`: a page uses the tokens. SVG drawing files, the
//!   brand folder, vendored code and the starter folder a reader downloads
//!   are not read.
//! - No font family outside `system.css` other than `var(--sans)`,
//!   `var(--mono)` or `var(--serif)`.
//! - Every raster picture (`<img>` that is not SVG) reads in the dark scheme:
//!   it sits in a `<picture>` with a `prefers-color-scheme: dark` source, or
//!   carries `data-theme="neutral"` (a photo or drawn scene that reads on both).
//!
//! - A link to a line of a Markdown file on GitHub carries `?plain=1`
//!   (`SKILL.md?plain=1#L19`): GitHub ignores `#L19` on a rendered `.md` and
//!   opens the top of the file. This one holds on every page, pending or not.
//!
//! Pages listed in [`PENDING`] are being rebuilt onto the system; their
//! problems are reported as notes, not failures. A page leaves the list in the
//! change that brings it onto the system, and the list only shrinks.

use std::fs;
use std::path::{Path, PathBuf};

pub const SYSTEM: &str = "design/system.css";

/// Pages (and their own stylesheets) not yet on the system, each with the
/// work that brings it on. Remove an entry in the change that fixes the page.
#[rustfmt::skip] // one entry per line, so branches that each remove one merge cleanly
pub const PENDING: &[&str] = &[
];

fn pending(rel: &str) -> bool {
    PENDING
        .iter()
        .any(|p| rel == *p || (p.ends_with('/') && rel.starts_with(p)))
}

/// Every problem under `site`, split into failures and notes (pending pages).
pub fn problems(site: &Path) -> (Vec<String>, Vec<String>) {
    let mut files = Vec::new();
    walk(site, &mut files);
    let (mut bad, mut notes) = (Vec::new(), Vec::new());
    for f in &files {
        let rel = f
            .strip_prefix(site)
            .unwrap_or(f)
            .to_string_lossy()
            .replace('\\', "/");
        if rel == SYSTEM {
            continue;
        }
        let ext = f.extension().and_then(|e| e.to_str()).unwrap_or("");
        let text = fs::read_to_string(f).unwrap_or_default();
        let mut found = Vec::new();
        match ext {
            "css" => {
                found.extend(colours(&text, &rel));
                found.extend(fonts(&text, &rel));
            }
            "html" => {
                found.extend(first_stylesheet(&text, &rel));
                for (start, css) in css_regions(&text) {
                    let line = text[..start].lines().count().max(1);
                    for p in colours(&css, &rel).into_iter().chain(fonts(&css, &rel)) {
                        found.push(p.replacen(
                            &format!("site/{rel}:"),
                            &format!("site/{rel}:~{line}+"),
                            1,
                        ));
                    }
                }
                found.extend(svg_paint(&text, &rel));
                found.extend(dark_pictures(&text, &rel));
            }
            _ => {}
        }
        if pending(&rel) {
            notes.extend(found);
        } else {
            bad.extend(found);
        }
        if ext == "html" || ext == "js" {
            bad.extend(md_line_links(&text, &rel));
        }
    }
    (bad, notes)
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if p.is_dir() {
            if !matches!(name, "tools" | "target" | "vendor" | "brand" | "starter")
                && !name.starts_with('.')
            {
                walk(&p, out);
            }
        } else {
            out.push(p);
        }
    }
}

fn line_of(text: &str, at: usize) -> usize {
    text[..at].matches('\n').count() + 1
}

/// Colour literals in CSS text.
fn colours(css: &str, rel: &str) -> Vec<String> {
    let mut out = Vec::new();
    let b = css.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let hit = if b[i] == b'#' {
            let n = b[i + 1..]
                .iter()
                .take_while(|c| c.is_ascii_hexdigit())
                .count();
            let after = b.get(i + 1 + n).copied().unwrap_or(b' ');
            // a colour, not an id selector: 3, 4, 6 or 8 hex digits, followed by a value delimiter
            let delim = matches!(
                after,
                b' ' | b';' | b',' | b')' | b'}' | b'\n' | b'"' | b'\'' | b'!' | b'/'
            );
            (matches!(n, 3 | 4 | 6 | 8) && delim && in_value(css, i)).then_some(1 + n)
        } else {
            ["rgb(", "rgba(", "hsl(", "hsla("]
                .iter()
                .find(|f| {
                    b[i..].starts_with(f.as_bytes())
                        && (i == 0 || !b[i - 1].is_ascii_alphanumeric() && b[i - 1] != b'-')
                })
                .map(|f| f.len())
        };
        if let Some(n) = hit {
            let lit: String = css[i..(i + n).min(css.len())].chars().take(12).collect();
            out.push(format!(
                "site/{rel}:{}: colour {lit} outside the design system\nfix: use a token from site/{SYSTEM} (--ink, --quiet, --accent, --link, --warn, --fail ...)",
                line_of(css, i)
            ));
            i += n;
        } else {
            i += 1;
        }
    }
    out
}

/// Whether position `i` is inside a declaration value (after a `:` and
/// before the `;` or `}` that ends it), so `#id` selectors are not colours.
fn in_value(css: &str, i: usize) -> bool {
    let before = &css[..i];
    let colon = before.rfind(':');
    let end = before.rfind([';', '{', '}']);
    match (colon, end) {
        (Some(c), Some(e)) => c > e,
        (Some(_), None) => true,
        _ => false,
    }
}

/// Font families named outside the tokens.
fn fonts(css: &str, rel: &str) -> Vec<String> {
    let mut out = Vec::new();
    for (n, line) in css.lines().enumerate() {
        for decl in line.split([';', '{', '}']) {
            let Some((prop, val)) = decl.split_once(':') else {
                continue;
            };
            let prop = prop.trim();
            let val = val.trim();
            let names_font = match prop {
                "font-family" => !val.starts_with("var(--") && val != "inherit",
                "font" => {
                    let v = val.to_ascii_lowercase();
                    !v.contains("var(--")
                        && v != "inherit"
                        && (v.contains('"')
                            || v.contains(',')
                            || v.ends_with("serif")
                            || v.ends_with("monospace")
                            || v.ends_with("sans-serif"))
                }
                _ => false,
            };
            if names_font {
                out.push(format!(
                    "site/{rel}:{}: font \"{val}\" outside the design system\nfix: use var(--sans), var(--mono) or var(--serif)",
                    n + 1
                ));
            }
        }
    }
    out
}

/// The CSS inside `<style>` blocks and `style=""` attributes, with where it starts.
fn css_regions(html: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(s) = html[at..].find("<style") {
        let s = at + s;
        let Some(open_end) = html[s..].find('>') else {
            break;
        };
        let body = s + open_end + 1;
        let Some(close) = html[body..].find("</style>") else {
            break;
        };
        out.push((body, html[body..body + close].to_string()));
        at = body + close;
    }
    let mut at = 0;
    while let Some(s) = html[at..].find(" style=\"") {
        let v = at + s + 8;
        let Some(e) = html[v..].find('"') else { break };
        // a style attribute is one declaration list: give it a selector so values parse
        out.push((v, format!("x{{{}}}", &html[v..v + e])));
        at = v + e;
    }
    out
}

/// `fill="#..."` and `stroke="#..."` on inline SVG.
fn svg_paint(html: &str, rel: &str) -> Vec<String> {
    let mut out = Vec::new();
    for attr in [
        "fill=\"#",
        "stroke=\"#",
        "stop-color=\"#",
        "fill=\"rgb",
        "stroke=\"rgb",
    ] {
        let mut at = 0;
        while let Some(i) = html[at..].find(attr) {
            let i = at + i;
            out.push(format!(
                "site/{rel}:{}: inline SVG paint {} outside the design system\nfix: style the SVG with the tokens (fill: var(--accent)) or currentColor",
                line_of(html, i),
                &html[i..(i + attr.len() + 6).min(html.len())]
            ));
            at = i + attr.len();
        }
    }
    out
}

/// The first stylesheet in `<head>` is the design system.
fn first_stylesheet(html: &str, rel: &str) -> Vec<String> {
    let head = html.split("</head>").next().unwrap_or("");
    let first_link = head.find("<link rel=\"stylesheet\"");
    let first_style = head.find("<style");
    let ok = match first_link {
        Some(l) => {
            let tag_end = head[l..].find('>').map_or(head.len(), |e| l + e);
            head[l..tag_end].contains(SYSTEM) && first_style.is_none_or(|s| s > l)
        }
        None => false,
    };
    if ok {
        Vec::new()
    } else {
        vec![format!(
            "site/{rel}: the first stylesheet in <head> is not {SYSTEM}\nfix: <link rel=\"stylesheet\" href=\"<relative path to site/>{SYSTEM}\"> before any other stylesheet or <style>"
        )]
    }
}

/// Raster pictures with no dark version and no neutral mark.
fn dark_pictures(html: &str, rel: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(i) = html[at..].find("<img") {
        let i = at + i;
        let end = html[i..].find('>').map_or(html.len(), |e| i + e);
        let tag = &html[i..end];
        at = end;
        let src = tag
            .split("src=\"")
            .nth(1)
            .and_then(|s| s.split('"').next())
            .unwrap_or("");
        if src.ends_with(".svg") || tag.contains("data-theme=\"neutral\"") {
            continue;
        }
        let before = &html[..i];
        let open = before.rfind("<picture");
        let close = before.rfind("</picture>");
        let dark = match open {
            Some(o) if close.is_none_or(|c| c < o) => {
                before[o..].contains("prefers-color-scheme: dark")
            }
            _ => false,
        };
        if !dark {
            out.push(format!(
                "site/{rel}:{}: {src} has no dark version\nfix: a <picture> with <source media=\"(prefers-color-scheme: dark)\" srcset=\"...-dark...\">, or data-theme=\"neutral\" on a photo or drawn scene that reads on both",
                line_of(html, i)
            ));
        }
    }
    out
}

/// Whether `b` starts with a line anchor, `L12` or `L12-L20`, and ends there
/// (a heading anchor such as `L3-components` does not count).
fn is_line_anchor(b: &[u8]) -> bool {
    let digits = |b: &[u8]| b.iter().take_while(|c| c.is_ascii_digit()).count();
    let mut n = 1 + digits(&b[1..]);
    if n == 1 {
        return false;
    }
    if b[n..].starts_with(b"-L") {
        let m = digits(&b[n + 2..]);
        if m == 0 {
            return false;
        }
        n += 2 + m;
    }
    !b.get(n)
        .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'-' || *c == b'_')
}

/// Links to a line of a Markdown file that GitHub would open at the top.
fn md_line_links(text: &str, rel: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(i) = text[at..].find(".md#L") {
        let i = at + i;
        at = i + 5;
        let digit = is_line_anchor(&text.as_bytes()[i + 4..]);
        let start = text[..i]
            .rfind(['"', '\'', ' ', '(', '\n'])
            .map_or(0, |s| s + 1);
        if digit && text[start..i].contains("github.com/") {
            out.push(format!(
                "site/{rel}:{}: {}#L... opens the top of the rendered file\nfix: link {}?plain=1#L...",
                line_of(text, i),
                &text[start..i + 3],
                &text[start..i + 3]
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hex_value_is_a_colour_and_an_id_selector_is_not() {
        assert_eq!(colours("a { color: #15202b; }", "x.css").len(), 1);
        assert_eq!(colours("#top { margin: 0; }", "x.css").len(), 0);
        assert_eq!(
            colours("a { box-shadow: 0 0 2px rgb(0 0 0 / .2); }", "x.css").len(),
            1
        );
        assert_eq!(colours("a { color: var(--ink); }", "x.css").len(), 0);
    }

    #[test]
    fn a_stylesheet_with_non_ascii_text_is_read_without_a_panic() {
        assert!(
            colours(
                "a::before { content: \"■ ↓ é\"; color: var(--ink); }",
                "x.css"
            )
            .is_empty()
        );
        assert_eq!(
            colours("a::before { content: \"■\"; color: #b02a1e; }", "x.css").len(),
            1
        );
        assert_eq!(
            colours("a::before { content: \"■\"; color: rgb(0 0 0); }", "x.css").len(),
            1
        );
        assert!(fonts("a::before { content: \"■\"; }", "x.css").is_empty());
    }

    #[test]
    fn a_line_link_to_markdown_needs_plain() {
        let bad = "<a href=\"https://github.com/o/r/blob/main/skills/x/SKILL.md#L19-L21\">";
        assert_eq!(md_line_links(bad, "p.html").len(), 1);
        let ok = "<a href=\"https://github.com/o/r/blob/main/skills/x/SKILL.md?plain=1#L19-L21\">";
        assert!(md_line_links(ok, "p.html").is_empty());
        let heading = "<a href=\"https://github.com/o/r/blob/main/docs/design.md#L3-components\">";
        assert!(md_line_links(heading, "p.html").is_empty());
        let local = "<a href=\"notes.md#L4\">";
        assert!(md_line_links(local, "p.html").is_empty());
    }

    #[test]
    fn a_named_font_fails_and_a_token_passes() {
        assert_eq!(
            fonts("a { font-family: Georgia, serif; }", "x.css").len(),
            1
        );
        assert_eq!(fonts("a { font: 700 13px var(--mono); }", "x.css").len(), 0);
        assert_eq!(
            fonts("a { font: 700 13px ui-monospace, monospace; }", "x.css").len(),
            1
        );
        assert_eq!(fonts("a { font-weight: 700; }", "x.css").len(), 0);
    }

    #[test]
    fn a_raster_picture_needs_a_dark_source_or_a_neutral_mark() {
        assert_eq!(dark_pictures("<img src=\"a.jpg\">", "p.html").len(), 1);
        assert_eq!(dark_pictures("<img src=\"a.svg\">", "p.html").len(), 0);
        assert_eq!(
            dark_pictures("<img data-theme=\"neutral\" src=\"a.webp\">", "p.html").len(),
            0
        );
        let ok = "<picture><source media=\"(prefers-color-scheme: dark)\" srcset=\"a-dark.jpg\"><img src=\"a.jpg\"></picture>";
        assert_eq!(dark_pictures(ok, "p.html").len(), 0);
        let after = "<picture><source media=\"(prefers-color-scheme: dark)\" srcset=\"a-dark.jpg\"><img src=\"a.jpg\"></picture><img src=\"b.jpg\">";
        assert_eq!(dark_pictures(after, "p.html").len(), 1);
    }

    #[test]
    fn the_design_system_must_be_the_first_stylesheet() {
        let ok = "<head><link rel=\"stylesheet\" href=\"../design/system.css\"><style>a{}</style></head>";
        assert!(first_stylesheet(ok, "p.html").is_empty());
        let late = "<head><style>a{}</style><link rel=\"stylesheet\" href=\"../design/system.css\"></head>";
        assert_eq!(first_stylesheet(late, "p.html").len(), 1);
        assert_eq!(first_stylesheet("<head></head>", "p.html").len(), 1);
    }

    #[test]
    fn pending_matches_a_folder_or_a_file() {
        for p in PENDING {
            let page = if p.ends_with('/') {
                format!("{p}index.html")
            } else {
                (*p).to_string()
            };
            assert!(pending(&page), "{page}");
        }
        assert!(!pending("bus/index.html"));
    }
}
