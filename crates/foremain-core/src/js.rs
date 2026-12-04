//! JavaScript value semantics for the lens port (design 7.1, phase 7).
//!
//! lens's rules were written in TypeScript and its parity gate compares the
//! Rust port with today's functions on captured vectors, so the port has to
//! reproduce what JavaScript does with the same input: object key order,
//! `String(x)`, `Number(x)`, number formatting, `Math.round`, `toFixed`,
//! UTF-16 lengths and slices, `\s` and `trim()`. [`Json`] is a JSON value
//! that keeps JavaScript's property order (integer-like keys ascending, then
//! first insertion; a repeated key keeps its first place and takes the last
//! value), which `serde_json::Value` does not.

use std::fmt::Write as _;

use serde::de::{Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};

/// A JSON value with JavaScript semantics.
#[derive(Debug, Clone, PartialEq)]
pub enum Json {
    /// `null`.
    Null,
    /// `true` or `false`.
    Bool(bool),
    /// A number (an IEEE double, as in JavaScript).
    Num(f64),
    /// A string.
    Str(String),
    /// An array.
    Arr(Vec<Json>),
    /// An object, its entries in JavaScript property order.
    Obj(Vec<(String, Json)>),
}

/// An array index key (`"0"` .. `"4294967294"`), which JavaScript orders
/// first and numerically.
fn index_key(k: &str) -> Option<u32> {
    if k.is_empty() || (k.len() > 1 && k.starts_with('0')) {
        return None;
    }
    k.parse::<u32>().ok().filter(|&n| n != u32::MAX)
}

impl Json {
    /// An object from entries in insertion order, ordered as JavaScript
    /// orders an object's own properties.
    pub fn object(entries: Vec<(String, Json)>) -> Json {
        let mut out: Vec<(String, Json)> = Vec::with_capacity(entries.len());
        for (k, v) in entries {
            match out.iter_mut().find(|(e, _)| *e == k) {
                Some(slot) => slot.1 = v,
                None => out.push((k, v)),
            }
        }
        let (mut idx, rest): (Vec<_>, Vec<_>) =
            out.into_iter().partition(|(k, _)| index_key(k).is_some());
        idx.sort_by_key(|(k, _)| index_key(k));
        idx.extend(rest);
        Json::Obj(idx)
    }

    /// Parse JSON text.
    pub fn parse(text: &str) -> Option<Json> {
        serde_json::from_str(text).ok()
    }

    /// `obj[key]`: the value, or `None` for undefined (also on non-objects).
    pub fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(es) => es.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    /// The string, when this is a string.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Json::Str(s) => Some(s),
            _ => None,
        }
    }

    /// The array, when this is an array.
    pub fn as_array(&self) -> Option<&[Json]> {
        match self {
            Json::Arr(a) => Some(a),
            _ => None,
        }
    }

    /// JavaScript truthiness.
    pub fn truthy(&self) -> bool {
        match self {
            Json::Null => false,
            Json::Bool(b) => *b,
            Json::Num(n) => *n != 0.0 && !n.is_nan(),
            Json::Str(s) => !s.is_empty(),
            Json::Arr(_) | Json::Obj(_) => true,
        }
    }

    /// `JSON.stringify(value)` without indentation.
    pub fn stringify(&self) -> String {
        let mut out = String::new();
        self.write(&mut out, false);
        out
    }

    /// JSON with object keys sorted by UTF-16 code units at every level: the
    /// form the parity vectors are compared in.
    pub fn canonical(&self) -> String {
        let mut out = String::new();
        self.write(&mut out, true);
        out
    }

    fn write(&self, out: &mut String, sorted: bool) {
        match self {
            Json::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Json::Num(n) if n.is_finite() => out.push_str(&number_to_string(*n)),
            // JSON.stringify writes NaN and the infinities as null.
            Json::Null | Json::Num(_) => out.push_str("null"),
            Json::Str(s) => quote(s, out),
            Json::Arr(a) => {
                out.push('[');
                for (i, v) in a.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    v.write(out, sorted);
                }
                out.push(']');
            }
            Json::Obj(es) => {
                let mut refs: Vec<&(String, Json)> = es.iter().collect();
                if sorted {
                    refs.sort_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16()));
                }
                out.push('{');
                for (i, (k, v)) in refs.into_iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    quote(k, out);
                    out.push(':');
                    v.write(out, sorted);
                }
                out.push('}');
            }
        }
    }
}

impl From<&str> for Json {
    fn from(s: &str) -> Json {
        Json::Str(s.to_owned())
    }
}

impl From<String> for Json {
    fn from(s: String) -> Json {
        Json::Str(s)
    }
}

impl From<f64> for Json {
    fn from(n: f64) -> Json {
        Json::Num(n)
    }
}

impl From<bool> for Json {
    fn from(b: bool) -> Json {
        Json::Bool(b)
    }
}

impl From<Vec<String>> for Json {
    fn from(v: Vec<String>) -> Json {
        Json::Arr(v.into_iter().map(Json::Str).collect())
    }
}

impl<T: Into<Json>> From<Option<T>> for Json {
    fn from(v: Option<T>) -> Json {
        v.map_or(Json::Null, Into::into)
    }
}

/// Build an object from `(key, value)` pairs in insertion order.
#[macro_export]
macro_rules! js_obj {
    ($($k:expr => $v:expr),* $(,)?) => {
        $crate::js::Json::object(vec![$(($k.to_string(), $crate::js::Json::from($v))),*])
    };
}

impl<'de> Deserialize<'de> for Json {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Json, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Json;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("JSON")
            }
            fn visit_unit<E>(self) -> Result<Json, E> {
                Ok(Json::Null)
            }
            fn visit_none<E>(self) -> Result<Json, E> {
                Ok(Json::Null)
            }
            fn visit_some<D2: Deserializer<'de>>(self, d: D2) -> Result<Json, D2::Error> {
                Json::deserialize(d)
            }
            fn visit_bool<E>(self, b: bool) -> Result<Json, E> {
                Ok(Json::Bool(b))
            }
            #[allow(clippy::cast_precision_loss)]
            fn visit_i64<E>(self, n: i64) -> Result<Json, E> {
                Ok(Json::Num(n as f64))
            }
            #[allow(clippy::cast_precision_loss)]
            fn visit_u64<E>(self, n: u64) -> Result<Json, E> {
                Ok(Json::Num(n as f64))
            }
            fn visit_f64<E>(self, n: f64) -> Result<Json, E> {
                Ok(Json::Num(n))
            }
            fn visit_str<E>(self, s: &str) -> Result<Json, E> {
                Ok(Json::Str(s.to_owned()))
            }
            fn visit_string<E>(self, s: String) -> Result<Json, E> {
                Ok(Json::Str(s))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Json, A::Error> {
                let mut v = Vec::new();
                while let Some(x) = a.next_element()? {
                    v.push(x);
                }
                Ok(Json::Arr(v))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Json, A::Error> {
                let mut es = Vec::new();
                while let Some((k, v)) = a.next_entry::<String, Json>()? {
                    es.push((k, v));
                }
                Ok(Json::object(es))
            }
        }
        d.deserialize_any(V)
    }
}

/// Write `s` as a JSON string literal, escaped as `JSON.stringify` does.
fn quote(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// ECMAScript `Number::toString(x)` for a finite or non-finite double. The
/// names follow the specification's (k digits, exponent n).
#[allow(clippy::many_single_char_names)]
pub fn number_to_string(x: f64) -> String {
    if x.is_nan() {
        return "NaN".into();
    }
    if x.is_infinite() {
        return if x > 0.0 { "Infinity" } else { "-Infinity" }.into();
    }
    if x == 0.0 {
        return "0".into();
    }
    let neg = x < 0.0;
    // Rust's `{:e}` prints the shortest digits that round-trip, as ECMAScript
    // requires; only the layout differs.
    let e = format!("{:e}", x.abs());
    let (mant, exp) = e.split_once('e').unwrap_or((&e, "0"));
    let digits: String = mant.chars().filter(char::is_ascii_digit).collect();
    let k = i64::try_from(digits.len()).unwrap_or(i64::MAX);
    let n = exp.parse::<i64>().unwrap_or(0) + 1;
    let mut s = String::new();
    if neg {
        s.push('-');
    }
    let zeros = |c: i64| "0".repeat(usize::try_from(c).unwrap_or(0));
    if k <= n && n <= 21 {
        s.push_str(&digits);
        s.push_str(&zeros(n - k));
    } else if 0 < n && n <= 21 {
        let (a, b) = digits.split_at(usize::try_from(n).unwrap_or(0));
        s.push_str(a);
        s.push('.');
        s.push_str(b);
    } else if -6 < n && n <= 0 {
        s.push_str("0.");
        s.push_str(&zeros(-n));
        s.push_str(&digits);
    } else {
        let (a, b) = digits.split_at(1);
        s.push_str(a);
        if !b.is_empty() {
            s.push('.');
            s.push_str(b);
        }
        s.push('e');
        s.push(if n > 0 { '+' } else { '-' });
        s.push_str(&(n - 1).abs().to_string());
    }
    s
}

/// `String(v)`; `None` is `undefined`.
pub fn string(v: Option<&Json>) -> String {
    match v {
        None => "undefined".into(),
        Some(Json::Null) => "null".into(),
        Some(Json::Bool(b)) => b.to_string(),
        Some(Json::Num(n)) => number_to_string(*n),
        Some(Json::Str(s)) => s.clone(),
        Some(Json::Arr(a)) => a
            .iter()
            .map(|x| match x {
                Json::Null => String::new(),
                x => string(Some(x)),
            })
            .collect::<Vec<_>>()
            .join(","),
        Some(Json::Obj(_)) => "[object Object]".into(),
    }
}

/// `String(v ?? fallback)`.
pub fn string_or(v: Option<&Json>, fallback: &str) -> String {
    match v {
        None | Some(Json::Null) => fallback.into(),
        v => string(v),
    }
}

/// True when `v` is present and truthy.
pub fn truthy(v: Option<&Json>) -> bool {
    v.is_some_and(Json::truthy)
}

/// `Number(v)`; `None` is `undefined` (NaN).
pub fn number(v: Option<&Json>) -> f64 {
    match v {
        None | Some(Json::Obj(_)) => f64::NAN,
        Some(Json::Null) => 0.0,
        Some(Json::Bool(b)) => f64::from(u8::from(*b)),
        Some(Json::Num(n)) => *n,
        Some(Json::Str(s)) => string_to_number(s),
        Some(Json::Arr(a)) => match a.as_slice() {
            [] => 0.0,
            [x] => string_to_number(&string(Some(x))),
            _ => f64::NAN,
        },
    }
}

fn string_to_number(s: &str) -> f64 {
    let t = trim(s);
    if t.is_empty() {
        return 0.0;
    }
    #[allow(clippy::cast_precision_loss)]
    let radix = |p: &str, r: u32| {
        u64::from_str_radix(p, r)
            .ok()
            .map_or(f64::NAN, |n| n as f64)
    };
    match t.get(..2) {
        Some("0x" | "0X") => return radix(&t[2..], 16),
        Some("0o" | "0O") => return radix(&t[2..], 8),
        Some("0b" | "0B") => return radix(&t[2..], 2),
        _ => {}
    }
    match t {
        "Infinity" | "+Infinity" => return f64::INFINITY,
        "-Infinity" => return f64::NEG_INFINITY,
        _ => {}
    }
    let ok = t
        .chars()
        .all(|c| c.is_ascii_digit() || matches!(c, '.' | 'e' | 'E' | '+' | '-'));
    if ok {
        t.parse::<f64>().unwrap_or(f64::NAN)
    } else {
        f64::NAN
    }
}

/// `Math.round(x)`: halves round up, toward positive infinity.
pub fn round(x: f64) -> f64 {
    let f = x.floor();
    if x - f >= 0.5 { f + 1.0 } else { f }
}

/// `x.toFixed(digits)` for `|x| < 1e21`: ties round away from zero on the
/// exact binary value, as ECMAScript specifies (Rust rounds ties to even).
pub fn to_fixed(x: f64, digits: usize) -> String {
    if !x.is_finite() || x.abs() >= 1e21 {
        return number_to_string(x);
    }
    // 1100 fractional digits print every double exactly.
    let exact = format!("{:.1100}", x.abs());
    let (int, frac) = exact.split_once('.').unwrap_or((&exact, ""));
    let mut keep: Vec<u8> = int.bytes().chain(frac.bytes().take(digits)).collect();
    if frac.as_bytes().get(digits).is_some_and(|&d| d >= b'5') {
        let mut i = keep.len();
        loop {
            if i == 0 {
                keep.insert(0, b'1');
                break;
            }
            i -= 1;
            if keep[i] == b'9' {
                keep[i] = b'0';
            } else {
                keep[i] += 1;
                break;
            }
        }
    }
    let split = keep.len() - digits;
    let mut s = String::from_utf8_lossy(&keep[..split]).into_owned();
    if digits > 0 {
        s.push('.');
        s.push_str(&String::from_utf8_lossy(&keep[split..]));
    }
    let zero = s.bytes().all(|b| b == b'0' || b == b'.');
    if x < 0.0 && !zero {
        s.insert(0, '-');
    }
    s
}

/// ECMAScript white space and line terminators: what `\s` and `trim()` match.
pub fn is_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

/// ECMAScript line terminators: what `.` does not match.
pub fn is_line_terminator(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

/// `s.trim()`.
pub fn trim(s: &str) -> &str {
    s.trim_matches(is_space)
}

/// `s.split(/\s+/)`.
pub fn split_space(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut in_space = false;
    let mut cur_end = 0;
    for (i, c) in s.char_indices() {
        if is_space(c) {
            if !in_space {
                cur_end = i;
                in_space = true;
            }
        } else if in_space {
            out.push(&s[start..cur_end]);
            start = i;
            in_space = false;
        }
    }
    if in_space {
        out.push(&s[start..cur_end]);
        out.push("");
    } else {
        out.push(&s[start..]);
    }
    out
}

/// `s.replace(/\s+/g, ' ').trim()`.
pub fn one_line(s: &str) -> String {
    split_space(trim(s)).join(" ")
}

/// `s.length`: UTF-16 code units.
pub fn len16(s: &str) -> usize {
    s.encode_utf16().count()
}

/// The byte offset of UTF-16 unit `n` (clamped to the string; a position
/// inside a surrogate pair moves back to the pair's start).
pub fn byte_at16(s: &str, n: usize) -> usize {
    let mut units = 0;
    for (i, c) in s.char_indices() {
        if units + c.len_utf16() > n {
            return i;
        }
        units += c.len_utf16();
    }
    s.len()
}

/// `s.slice(start, end)` in UTF-16 units, with negative indices from the end.
pub fn slice(s: &str, start: i64, end: Option<i64>) -> &str {
    let len = i64::try_from(len16(s)).unwrap_or(i64::MAX);
    let norm = |i: i64| {
        let i = if i < 0 { (len + i).max(0) } else { i.min(len) };
        usize::try_from(i).unwrap_or(0)
    };
    let (a, b) = (norm(start), norm(end.unwrap_or(len)));
    if a >= b {
        return "";
    }
    &s[byte_at16(s, a)..byte_at16(s, b)]
}

/// `s.indexOf(needle)` in UTF-16 units, or -1.
pub fn index_of(s: &str, needle: &str) -> i64 {
    s.find(needle)
        .map_or(-1, |b| i64::try_from(len16(&s[..b])).unwrap_or(-1))
}

/// `s.lastIndexOf(needle)` in UTF-16 units, or -1.
pub fn last_index_of(s: &str, needle: &str) -> i64 {
    s.rfind(needle)
        .map_or(-1, |b| i64::try_from(len16(&s[..b])).unwrap_or(-1))
}

/// lens's `clip(s, n)`: the first `n` UTF-16 units and ` …` when cut.
pub fn clip(s: &str, n: usize) -> String {
    if len16(s) > n {
        format!("{} …", &s[..byte_at16(s, n)])
    } else {
        s.to_owned()
    }
}

/// `JSON.parse(text)`, or `None` where JavaScript throws.
pub fn json_parse(text: &str) -> Option<Json> {
    Json::parse(text)
}

/// `JSON.parse(text.slice(text.indexOf('{'), text.lastIndexOf('}') + 1))`.
pub fn parse_braced(text: &str) -> Option<Json> {
    let a = index_of(text, "{");
    let b = last_index_of(text, "}");
    json_parse(slice(text, a, Some(b + 1)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_print_as_ecmascript_does() {
        for (x, s) in [
            (0.0, "0"),
            (100.0, "100"),
            (1.5, "1.5"),
            (-0.25, "-0.25"),
            (1e21, "1e+21"),
            (1.5e-7, "1.5e-7"),
            (0.000_001, "0.000001"),
            (123_456_789_012_345_680_000.0, "123456789012345680000"),
            (0.1 + 0.2, "0.30000000000000004"),
        ] {
            assert_eq!(number_to_string(x), s, "{x}");
        }
    }

    #[test]
    fn to_fixed_rounds_ties_up() {
        assert_eq!(to_fixed(1.25, 1), "1.3");
        assert_eq!(to_fixed(1.05, 1), "1.1"); // 1.05 is 1.0500000000000000444
        assert_eq!(to_fixed(2.45, 1), "2.5"); // 2.45 is 2.4500000000000001776
        assert_eq!(to_fixed(9.96, 1), "10.0");
        assert_eq!(to_fixed(12.0, 0), "12");
    }

    #[test]
    fn objects_keep_javascript_property_order() {
        let j: Json = serde_json::from_str(r#"{"b":1,"2":0,"a":2,"1":0,"b":3}"#).unwrap();
        assert_eq!(j.stringify(), r#"{"1":0,"2":0,"b":3,"a":2}"#);
        assert_eq!(j.canonical(), r#"{"1":0,"2":0,"a":2,"b":3}"#);
    }

    #[test]
    fn string_and_number_conversions() {
        let arr = Json::Arr(vec![Json::Num(1.0), Json::Null, Json::from("x")]);
        assert_eq!(string(Some(&arr)), "1,,x");
        assert_eq!(string(None), "undefined");
        assert!((number(Some(&Json::from(" 0x10 "))) - 16.0).abs() < f64::EPSILON);
        assert!(number(Some(&Json::from("abc"))).is_nan());
        assert!(number(Some(&Json::from(""))).abs() < f64::EPSILON);
    }

    #[test]
    fn utf16_slices_and_clip() {
        assert_eq!(len16("a😀b"), 4);
        assert_eq!(slice("hello", -3, None), "llo");
        assert_eq!(clip("abcdef", 3), "abc …");
        assert_eq!(one_line("  a \n\t b  "), "a b");
        assert_eq!(split_space(" a b"), vec!["", "a", "b"]);
        assert_eq!(split_space("a "), vec!["a", ""]);
    }

    #[test]
    fn round_matches_math_round() {
        assert!((round(2.5) - 3.0).abs() < f64::EPSILON);
        assert!((round(-2.5) + 2.0).abs() < f64::EPSILON);
        assert!(round(0.499_999_999_999_999_94).abs() < f64::EPSILON);
    }
}
