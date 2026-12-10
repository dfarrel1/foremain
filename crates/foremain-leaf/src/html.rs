//! A small HTML tokenizer: enough to find a page's marked parts, its
//! attributes and the text of an element, with byte offsets for rewriting
//! and line numbers for refusals. It does not build a tree.

/// One attribute of a start tag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attr {
    /// Lower-cased name.
    pub name: String,
    /// Decoded value; empty for a bare attribute.
    pub value: String,
}

/// One token, with its byte range in the source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tok {
    /// `<name attrs>`.
    Start {
        /// Lower-cased tag name.
        name: String,
        /// Attributes in source order.
        attrs: Vec<Attr>,
        /// Byte offset of `<`.
        start: usize,
        /// Byte offset just past `>`.
        end: usize,
        /// Written `<x/>` or a void element.
        closed: bool,
    },
    /// `</name>`.
    End {
        /// Lower-cased tag name.
        name: String,
        /// Byte offset of `<`.
        start: usize,
        /// Byte offset just past `>`.
        end: usize,
    },
    /// Text, a comment or a doctype; `raw` is the inside of a script,
    /// style, title or textarea element.
    Text {
        /// Byte offset of the first byte.
        start: usize,
        /// Byte offset just past the last byte.
        end: usize,
        /// The content of a raw-text element.
        raw: bool,
    },
}

impl Tok {
    /// The byte range.
    pub fn span(&self) -> (usize, usize) {
        match self {
            Tok::Start { start, end, .. }
            | Tok::End { start, end, .. }
            | Tok::Text { start, end, .. } => (*start, *end),
        }
    }

    /// The value of attribute `name` on a start tag.
    pub fn attr(&self, name: &str) -> Option<&str> {
        match self {
            Tok::Start { attrs, .. } => attrs
                .iter()
                .find(|a| a.name == name)
                .map(|a| a.value.as_str()),
            _ => None,
        }
    }

    /// The tag name of a start tag.
    pub fn start_name(&self) -> Option<&str> {
        match self {
            Tok::Start { name, .. } => Some(name),
            _ => None,
        }
    }
}

const VOID: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track",
    "wbr",
];
/// Elements whose content is raw text, up to their own end tag.
pub const RAW: &[&str] = &["script", "style", "title", "textarea"];

/// Tokenize `s`.
pub fn tokens(s: &str) -> Vec<Tok> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    let mut text = 0;
    while i < b.len() {
        if b[i] != b'<' {
            i += 1;
            continue;
        }
        let rest = &s[i..];
        let push_text = |out: &mut Vec<Tok>, a: usize, z: usize| {
            if z > a {
                out.push(Tok::Text {
                    start: a,
                    end: z,
                    raw: false,
                });
            }
        };
        if rest.starts_with("<!--") {
            push_text(&mut out, text, i);
            let z = rest.find("-->").map_or(b.len(), |k| i + k + 3);
            out.push(Tok::Text {
                start: i,
                end: z,
                raw: false,
            });
            i = z;
            text = z;
            continue;
        }
        if rest.starts_with("<!") || rest.starts_with("<?") {
            push_text(&mut out, text, i);
            let z = rest.find('>').map_or(b.len(), |k| i + k + 1);
            out.push(Tok::Text {
                start: i,
                end: z,
                raw: false,
            });
            i = z;
            text = z;
            continue;
        }
        let closing = rest.starts_with("</");
        let n0 = i + if closing { 2 } else { 1 };
        let mut n1 = n0;
        while n1 < b.len() && (b[n1].is_ascii_alphanumeric() || b[n1] == b'-') {
            n1 += 1;
        }
        if n1 == n0 || !b[n0].is_ascii_alphabetic() {
            i += 1;
            continue;
        }
        push_text(&mut out, text, i);
        let name = s[n0..n1].to_ascii_lowercase();
        let (attrs, end, slash) = attributes(s, n1);
        if closing {
            out.push(Tok::End {
                name,
                start: i,
                end,
            });
            i = end;
            text = end;
            continue;
        }
        let closed = slash || VOID.contains(&name.as_str());
        let raw = RAW.contains(&name.as_str()) && !closed;
        out.push(Tok::Start {
            name: name.clone(),
            attrs,
            start: i,
            end,
            closed,
        });
        i = end;
        text = end;
        if raw {
            let close = format!("</{name}");
            let z = find_ci(&s[end..], &close).map_or(b.len(), |k| end + k);
            out.push(Tok::Text {
                start: end,
                end: z,
                raw: true,
            });
            i = z;
            text = z;
        }
    }
    if text < b.len() {
        out.push(Tok::Text {
            start: text,
            end: b.len(),
            raw: false,
        });
    }
    out
}

fn find_ci(hay: &str, needle: &str) -> Option<usize> {
    let n = needle.as_bytes();
    hay.as_bytes()
        .windows(n.len())
        .position(|w| w.eq_ignore_ascii_case(n))
}

/// Parse attributes from `i` (just past the tag name) to `>`; returns the
/// attributes, the offset past `>` and whether the tag ended `/>`.
fn attributes(s: &str, mut i: usize) -> (Vec<Attr>, usize, bool) {
    let b = s.as_bytes();
    let mut attrs = Vec::new();
    let mut slash = false;
    loop {
        while i < b.len() && (b[i].is_ascii_whitespace() || b[i] == b'/') {
            slash = b[i] == b'/';
            i += 1;
        }
        if i >= b.len() {
            return (attrs, b.len(), slash);
        }
        if b[i] == b'>' {
            return (attrs, i + 1, slash);
        }
        slash = false;
        let n0 = i;
        while i < b.len() && !b[i].is_ascii_whitespace() && !matches!(b[i], b'=' | b'>' | b'/') {
            i += 1;
        }
        let name = s[n0..i].to_ascii_lowercase();
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        let mut value = String::new();
        if i < b.len() && b[i] == b'=' {
            i += 1;
            while i < b.len() && b[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < b.len() && (b[i] == b'"' || b[i] == b'\'') {
                let q = b[i];
                let v0 = i + 1;
                let v1 = s[v0..]
                    .bytes()
                    .position(|c| c == q)
                    .map_or(b.len(), |k| v0 + k);
                value = decode(&s[v0..v1]);
                i = (v1 + 1).min(b.len());
            } else {
                let v0 = i;
                while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'>' {
                    i += 1;
                }
                value = decode(&s[v0..i]);
            }
        }
        attrs.push(Attr { name, value });
    }
}

/// Decode the character references a page is likely to hold.
pub fn decode(s: &str) -> String {
    if !s.contains('&') {
        return s.to_owned();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(k) = rest.find('&') {
        out.push_str(&rest[..k]);
        rest = &rest[k..];
        // A reference is at most 12 bytes; cut there on a char boundary.
        let Some(semi) = rest[..rest.floor_char_boundary(12)].find(';') else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let ent = &rest[1..semi];
        let ch = match ent {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some('\u{a0}'),
            _ => ent
                .strip_prefix("#x")
                .or_else(|| ent.strip_prefix("#X"))
                .and_then(|h| u32::from_str_radix(h, 16).ok())
                .or_else(|| ent.strip_prefix('#').and_then(|d| d.parse().ok()))
                .and_then(char::from_u32),
        };
        if let Some(c) = ch {
            out.push(c);
            rest = &rest[semi + 1..];
        } else {
            out.push('&');
            rest = &rest[1..];
        }
    }
    out.push_str(rest);
    out
}

/// Escape text for an element's content.
pub fn escape_text(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Escape text for a double-quoted attribute value.
pub fn escape_attr(s: &str) -> String {
    escape_text(s).replace('"', "&quot;")
}

/// Write a start tag from its parts.
pub fn start_tag(name: &str, attrs: &[Attr], closed: bool) -> String {
    let mut t = format!("<{name}");
    for a in attrs {
        t.push(' ');
        t.push_str(&a.name);
        if !a.value.is_empty() {
            t.push_str("=\"");
            t.push_str(&escape_attr(&a.value));
            t.push('"');
        }
    }
    if closed && !VOID.contains(&name) {
        t.push_str(" /");
    }
    t.push('>');
    t
}

/// The index of the end token matching the start token at `at`, counting
/// nested elements of the same name.
pub fn matching_end(toks: &[Tok], at: usize) -> Option<usize> {
    let Tok::Start { name, closed, .. } = &toks[at] else {
        return None;
    };
    if *closed {
        return Some(at);
    }
    let mut depth = 0usize;
    for (k, t) in toks.iter().enumerate().skip(at + 1) {
        match t {
            Tok::Start {
                name: n,
                closed: false,
                ..
            } if n == name => depth += 1,
            Tok::End { name: n, .. } if n == name => {
                if depth == 0 {
                    return Some(k);
                }
                depth -= 1;
            }
            _ => {}
        }
    }
    None
}

/// The visible text between two byte offsets: tags removed, references
/// decoded, whitespace collapsed and trimmed. `toks` are in page order, so
/// only the tokens inside the range are read.
pub fn text_between(s: &str, toks: &[Tok], from: usize, to: usize) -> String {
    let mut out = String::new();
    let first = toks.partition_point(|t| t.span().0 < from);
    for t in toks[first..].iter().take_while(|t| t.span().0 < to) {
        if let Tok::Text { start, end, .. } = t
            && *end <= to
            && !s[*start..*end].starts_with("<!")
        {
            out.push_str(&decode(&s[*start..*end]));
            out.push(' ');
        }
    }
    collapse(&out)
}

/// Collapse runs of whitespace to one space and trim.
pub fn collapse(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Where each line of a text starts, to find the line of many offsets.
#[derive(Debug)]
pub struct Lines(Vec<usize>);

impl Lines {
    /// The line starts of `s`.
    pub fn new(s: &str) -> Lines {
        Lines(
            std::iter::once(0)
                .chain(s.match_indices('\n').map(|(i, _)| i + 1))
                .collect(),
        )
    }

    /// The 1-based line of byte offset `at`.
    pub fn of(&self, at: usize) -> usize {
        self.0.partition_point(|&p| p <= at)
    }
}

/// The 1-based line of byte offset `at`.
pub fn line_of(s: &str, at: usize) -> usize {
    s.as_bytes()[..at.min(s.len())]
        .split(|&c| c == b'\n')
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_text_open_at_the_end_is_text_not_a_panic() {
        // Found by `fuzz/fuzz_targets/leaf_check.rs`: the closing tag is longer
        // than what is left of the page.
        for src in ["<script>", "<script>x", "<title>", "<p><style>a"] {
            let _ = tokens(src);
        }
        assert_eq!(find_ci("ab", "</script"), None);
        assert_eq!(find_ci("x</SCRIPT>", "</script"), Some(1));
    }

    #[test]
    fn tags_attributes_and_raw_text() {
        let s = r#"<!DOCTYPE html><p class=a data-x="1 &amp; 2">hi<br>there</p><script id="s">if (a < b) {}</script>"#;
        let t = tokens(s);
        assert_eq!(t[1].attr("data-x"), Some("1 & 2"));
        assert_eq!(t[1].attr("class"), Some("a"));
        let sc = t
            .iter()
            .position(|x| x.start_name() == Some("script"))
            .unwrap();
        let Tok::Text { start, end, raw } = t[sc + 1] else {
            panic!()
        };
        assert!(raw);
        assert_eq!(&s[start..end], "if (a < b) {}");
        let end = matching_end(&t, 1).unwrap();
        assert_eq!(
            text_between(s, &t, t[1].span().1, t[end].span().0),
            "hi there"
        );
    }

    #[test]
    fn nested_same_name_elements_match() {
        let s = "<div a><div>x</div></div><div>y</div>";
        let t = tokens(s);
        let e = matching_end(&t, 0).unwrap();
        assert_eq!(t[e].span(), (19, 25));
    }

    #[test]
    fn references_decode() {
        assert_eq!(decode("a &lt;b&gt; &#65;&#x42; & c"), "a <b> AB & c");
    }

    #[test]
    fn decode_cuts_its_window_on_a_char_boundary() {
        // '&', ten ASCII bytes, then a two-byte char at bytes 11..13.
        assert_eq!(decode("&aaaaaaaaaa\u{6bb};"), "&aaaaaaaaaa\u{6bb};");
        assert_eq!(decode("&amp;\u{6bb}"), "&\u{6bb}");
    }
}
