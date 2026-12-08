//! lens's labels for tool calls and its terminal text rules, ported from
//! today's `register.tsx` (phase 7): the label of a call, a duration, and a
//! cut to terminal columns. lens calls them through `foremain.wasm`; the
//! events and the clock stay in the TypeScript entry.

use std::sync::LazyLock;

use regex::Regex;

use crate::js::{self, Json};

static LABEL_PATH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[^\n\r\u{2028}\u{2029}]*/(src|repo|github\.com)/").expect("label path")
});

/// lens's `labelFor`: the short label of a tool call (`e` is the call's
/// event object: the tool's input fields plus `tool` and `tool_use_id`).
pub fn label_for(tool: &str, e: &Json) -> String {
    let pick = |k: &str| e.get(k).and_then(Json::as_str).unwrap_or("").to_owned();
    let desc = pick("description");
    let or_desc = |f: String| if desc.is_empty() { f } else { desc.clone() };
    match tool {
        "Bash" => or_desc(js::clip(&js::one_line(&pick("command")), 70)),
        "Read" | "Write" | "Edit" => LABEL_PATH.replace(&pick("file_path"), "").into_owned(),
        "Grep" | "Glob" => js::trim(&format!("{} {}", pick("pattern"), pick("path"))).to_owned(),
        "Agent" => or_desc(js::clip(&js::one_line(&pick("prompt")), 60)),
        _ => or_desc(js::clip(
            &js::one_line(js::slice(&e.stringify(), 0, Some(200))),
            60,
        )),
    }
}

/// lens's `dur`: `850ms`, `42s`, `3m 07s`.
pub fn dur(ms: f64) -> String {
    let s = js::round(ms / 1000.0);
    if s < 60.0 {
        return if ms < 1000.0 {
            format!("{}ms", js::number_to_string(ms))
        } else {
            format!("{}s", js::number_to_string(s))
        };
    }
    let rem = js::number_to_string(s % 60.0);
    format!(
        "{}m {}{rem}s",
        js::number_to_string((s / 60.0).floor()),
        if js::len16(&rem) < 2 { "0" } else { "" }
    )
}

static PICTO: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\p{Extended_Pictographic}$").expect("pictographic"));

fn cols_of_char(c: char) -> usize {
    let mut b = [0u8; 4];
    if PICTO.is_match(c.encode_utf8(&mut b)) {
        2
    } else {
        1
    }
}

/// lens's `colsOf`: terminal columns, pictographs taking two.
pub fn cols_of(s: &str) -> usize {
    s.chars().map(cols_of_char).sum()
}

/// lens's `cut`: at most `w` columns, ending in `…` when cut.
pub fn cut(s: &str, w: usize) -> String {
    if cols_of(s) <= w {
        return s.to_owned();
    }
    let mut out = String::new();
    let mut n = 0;
    for ch in s.chars() {
        let c = cols_of_char(ch);
        if n + c > w.saturating_sub(1) {
            break;
        }
        out.push(ch);
        n += c;
    }
    out + "…"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        assert_eq!(dur(850.0), "850ms");
        assert_eq!(dur(187_000.0), "3m 07s");
        assert_eq!(cut("abcdef", 4), "abc…");
        assert_eq!(cols_of("a😀"), 3);
    }
}
