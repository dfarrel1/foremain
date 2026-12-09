//! Reading a page (docs/foreleaf.md 2.1) and checking it (2.2).

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;
use serde_json::Value;

use crate::errors::Refusal;
use crate::html::{self, Tok};
use crate::model::{Kind, MANIFEST_SCHEMA, MAX_TEXT, Manifest};

/// `script#leaf-manifest`'s type.
pub const MANIFEST_TYPE: &str = "application/leaf-manifest+json";
/// `script#leaf-data`'s type.
pub const DATA_TYPE: &str = "application/leaf-data+json";

/// A page read as data: its manifest and data block.
#[derive(Debug, Clone)]
pub struct Read {
    /// The manifest.
    pub manifest: Manifest,
    /// The data block.
    pub data: Value,
}

/// One `data-leaf-bind` element.
#[derive(Debug, Clone)]
pub struct Bind {
    /// The JSON pointer.
    pub pointer: String,
    /// `data-leaf-format`, default `text`.
    pub format: String,
    /// The element's visible text.
    pub text: String,
    /// Its line.
    pub line: usize,
}

/// The result of `check`.
#[derive(Debug, Clone, Serialize)]
pub struct Report {
    /// Always `leaf.check.v1`.
    pub schema: &'static str,
    /// `sha256:<hex>` of the page.
    pub digest: String,
    /// True when nothing was refused.
    pub ok: bool,
    /// The refusals, in page order.
    pub refusals: Vec<Refusal>,
    /// Data values shown by a bind.
    pub bound: usize,
    /// Scalar values in the data block.
    pub values: usize,
    /// Declared controls.
    pub controls: usize,
}

fn script_text<'a>(src: &'a str, toks: &[Tok], at: usize) -> &'a str {
    match toks.get(at + 1) {
        Some(Tok::Text {
            start,
            end,
            raw: true,
        }) => &src[*start..*end],
        _ => "",
    }
}

/// Read the manifest and data block; `LEAF-001`, `LEAF-002` or `LEAF-004`
/// when the file is not a page.
pub fn read(src: &str) -> Result<Read, Refusal> {
    let toks = html::tokens(src);
    read_toks(src, &toks).map(|(r, _, _)| r)
}

fn read_toks(src: &str, toks: &[Tok]) -> Result<(Read, usize, usize), Refusal> {
    let line_index = html::Lines::new(src);
    let html_tag = toks.iter().find(|t| t.start_name() == Some("html"));
    let version = html_tag.and_then(|t| t.attr("data-leaf"));
    if version != Some("1") {
        let line = html_tag.map(|t| line_index.of(t.span().0));
        return Err(Refusal::new(
            "LEAF-004",
            line,
            match version {
                Some(v) => format!("data-leaf=\"{v}\" is not a version this binary reads"),
                None => "<html> lacks data-leaf=\"1\"".to_owned(),
            },
        ));
    }
    let mut found: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (i, t) in toks.iter().enumerate() {
        if t.start_name() == Some("script") {
            for (ty, id) in [(MANIFEST_TYPE, "leaf-manifest"), (DATA_TYPE, "leaf-data")] {
                if t.attr("type") == Some(ty) || t.attr("id") == Some(id) {
                    found.entry(id).or_default().push(i);
                }
            }
        }
    }
    let one = |id: &str, ty: &str| -> Result<(Value, usize), Refusal> {
        let at = found.get(id).map_or(&[][..], Vec::as_slice);
        let [i] = at else {
            let line = at.get(1).map(|&i| line_index.of(toks[i].span().0));
            let what = if at.is_empty() {
                "missing"
            } else {
                "duplicated"
            };
            return Err(Refusal::new(
                "LEAF-001",
                line,
                format!("script#{id} ({ty}) is {what}"),
            ));
        };
        let line = line_index.of(toks[*i].span().0);
        if toks[*i].attr("type") != Some(ty) || toks[*i].attr("id") != Some(id) {
            return Err(Refusal::new(
                "LEAF-001",
                Some(line),
                format!("script#{id} must have type {ty}"),
            ));
        }
        serde_json::from_str(script_text(src, toks, *i))
            .map(|v| (v, line))
            .map_err(|e| Refusal::new("LEAF-001", Some(line), format!("script#{id}: {e}")))
    };
    let (m, mline) = one("leaf-manifest", MANIFEST_TYPE)?;
    let (data, dline) = one("leaf-data", DATA_TYPE)?;
    let manifest: Manifest = serde_json::from_value(m)
        .map_err(|e| Refusal::new("LEAF-002", Some(mline), format!("manifest: {e}")))?;
    Ok((Read { manifest, data }, mline, dline))
}

/// The rules of `leaf.manifest.v1` beyond its shape.
pub fn manifest_rules(m: &Manifest) -> Vec<String> {
    let mut e = Vec::new();
    if m.schema != MANIFEST_SCHEMA {
        e.push(format!("schema is {:?}, not {MANIFEST_SCHEMA:?}", m.schema));
    }
    if m.title.trim().is_empty() {
        e.push("title is empty".to_owned());
    }
    if let Some(s) = &m.data_schema {
        for k in crate::schema::unsupported(s) {
            e.push(format!(
                "data_schema{k}: a keyword the kernel does not check"
            ));
        }
    }
    let ids: Vec<&str> = m.controls.iter().map(|c| c.id.as_str()).collect();
    let mut seen = BTreeSet::new();
    for c in &m.controls {
        let id = &c.id;
        if id.is_empty()
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            e.push(format!("control id {id:?}: letters, digits, - and _ only"));
        }
        if !seen.insert(id.as_str()) {
            e.push(format!("control id {id:?} is declared twice"));
        }
        let listed = matches!(c.kind, Kind::Choice | Kind::Multi | Kind::Rank);
        if listed && c.options.is_empty() {
            e.push(format!("control {id:?}: a {} needs options", c.kind.name()));
        }
        if c.options_from.is_some() {
            e.push(format!(
                "control {id:?}: options_from is for templates; build resolves it"
            ));
        }
        if c.max_length.is_some_and(|n| n > MAX_TEXT) {
            e.push(format!("control {id:?}: max_length is at most {MAX_TEXT}"));
        }
        for t in &c.controls {
            let target = m.controls.iter().find(|x| &x.id == t);
            if c.kind != Kind::Submit {
                e.push(format!("control {id:?}: only a submit lists controls"));
                break;
            }
            match target {
                None => e.push(format!("control {id:?} sends {t:?}, which is not declared")),
                Some(x) if matches!(x.kind, Kind::Submit | Kind::Filter | Kind::Button) => {
                    e.push(format!("control {id:?} cannot send a {}", x.kind.name()));
                }
                Some(_) => {}
            }
        }
        for k in c.show_if.iter().flat_map(BTreeMap::keys) {
            if !ids.contains(&k.as_str()) {
                e.push(format!(
                    "control {id:?}: show_if names {k:?}, which is not declared"
                ));
            }
        }
    }
    e
}

/// Format `v` as a bind with `format` shows it.
pub fn format_value(v: &Value, format: &str) -> Result<String, String> {
    let scalar = |v: &Value| -> Result<String, String> {
        Ok(match v {
            Value::String(s) => s.clone(),
            Value::Number(n) => n.to_string(),
            Value::Bool(b) => b.to_string(),
            Value::Null => String::new(),
            _ => return Err("an object or a list is not text".to_owned()),
        })
    };
    match format {
        "text" => scalar(v),
        "date" => match v.as_str() {
            Some(s)
                if s.get(..10).is_some_and(crate::inbox::is_date)
                    && (s.len() == 10 || s.as_bytes()[10] == b'T') =>
            {
                Ok(s.to_owned())
            }
            _ => Err("date shows an ISO 8601 date, YYYY-MM-DD".to_owned()),
        },
        "number" => match v {
            Value::Number(n) => Ok(n.to_string()),
            _ => Err("number shows a number".to_owned()),
        },
        "percent" => {
            let n = v.as_f64().ok_or("percent shows a number")?;
            let p = (n * 1000.0).round() / 10.0;
            Ok(format!("{p}%"))
        }
        "list" => match v {
            Value::Array(a) => Ok(a
                .iter()
                .map(scalar)
                .collect::<Result<Vec<_>, _>>()?
                .join(", ")),
            _ => Err("list shows a list".to_owned()),
        },
        f => Err(format!(
            "{f:?} is not one of text, number, date, percent, list"
        )),
    }
}

/// Every scalar value's pointer in `v`.
fn leaves(v: &Value, at: &str, out: &mut BTreeSet<String>) {
    match v {
        Value::Object(m) => {
            for (k, x) in m {
                leaves(
                    x,
                    &format!("{at}/{}", k.replace('~', "~0").replace('/', "~1")),
                    out,
                );
            }
        }
        Value::Array(a) => {
            for (i, x) in a.iter().enumerate() {
                leaves(x, &format!("{at}/{i}"), out);
            }
        }
        _ => {
            out.insert(at.to_owned());
        }
    }
}

/// The page's `data-leaf-bind` elements.
pub fn binds(src: &str, toks: &[Tok]) -> Vec<Bind> {
    let line_index = html::Lines::new(src);
    let mut out = Vec::new();
    for (i, t) in toks.iter().enumerate() {
        let Some(p) = t.attr("data-leaf-bind") else {
            continue;
        };
        let from = t.span().1;
        let to = html::matching_end(toks, i).map_or(from, |e| toks[e].span().0);
        out.push(Bind {
            pointer: p.to_owned(),
            format: t.attr("data-leaf-format").unwrap_or("text").to_owned(),
            text: html::text_between(src, toks, from, to),
            line: line_index.of(t.span().0),
        });
    }
    out
}

const URL_ATTRS: &[&str] = &[
    "src",
    "href",
    "srcset",
    "action",
    "formaction",
    "poster",
    "data",
    "background",
    "xlink:href",
    "ping",
    "manifest",
    "codebase",
];
const FRAMES: &[&str] = &[
    "iframe", "frame", "object", "embed", "applet", "base", "link", "portal",
];
const CREDENTIALS: &[&str] = &[
    "current-password",
    "new-password",
    "one-time-code",
    "webauthn",
    "cc-name",
    "cc-given-name",
    "cc-family-name",
    "cc-number",
    "cc-exp",
    "cc-exp-month",
    "cc-exp-year",
    "cc-csc",
    "cc-type",
];

fn url_origin(u: &str) -> Option<String> {
    let (scheme, rest) = u.split_once("://")?;
    let host = rest.split(['/', '?', '#']).next()?;
    Some(format!(
        "{}://{}",
        scheme.to_ascii_lowercase(),
        host.to_ascii_lowercase()
    ))
}

fn css_refusals(css: &str, line: usize, out: &mut Vec<Refusal>) {
    let low = css.to_ascii_lowercase();
    if low.contains("@import") {
        out.push(Refusal::new(
            "LEAF-031",
            Some(line),
            "CSS @import loads a stylesheet from outside the page",
        ));
    }
    for (i, _) in low.match_indices("url(") {
        let arg = low[i + 4..].trim_start_matches([' ', '"', '\'']);
        if !arg.starts_with("data:") && !arg.starts_with('#') {
            out.push(Refusal::new(
                "LEAF-031",
                Some(line),
                "CSS url() refers to something outside the page",
            ));
        }
    }
}

/// A tag that never reaches its `>`, or an end tag that runs into the next
/// tag, swallows the markup after it; a raw-text element never closed takes
/// the rest of the page as its text. Either way nothing after it, the runtime
/// included, is read as an element.
fn unclosed(src: &str, toks: &[Tok], lines: &html::Lines, out: &mut Vec<Refusal>) {
    for (i, t) in toks.iter().enumerate() {
        let (a, z) = t.span();
        let message = match t {
            Tok::Start { name, .. } | Tok::End { name, .. } if !src[a..z].ends_with('>') => {
                format!("<{name} is never closed with >, so it takes the markup after it")
            }
            Tok::End { name, .. } if src[a + 1..z].contains('<') => {
                format!("</{name} runs into the next tag; an end tag is </{name}>")
            }
            Tok::Start { name, attrs, .. } if attrs.iter().any(|x| x.name.contains('<')) => {
                format!("<{name} runs into the next tag before its >")
            }
            Tok::Start {
                name,
                closed: false,
                ..
            } if html::RAW.contains(&name.as_str()) && html::matching_end(toks, i).is_none() => {
                format!("<{name}> is never closed, so the rest of the page is its text")
            }
            _ => continue,
        };
        out.push(
            Refusal::new("LEAF-001", Some(lines.of(a)), message)
                .fix("Close the tag where it ends, then build the page again."),
        );
    }
}

/// Check a page: every rule of docs/foreleaf.md 2.2.
#[allow(clippy::too_many_lines)] // one pass over the rules of 2.2, in order
pub fn check(src: &str) -> Report {
    let line_index = html::Lines::new(src);
    let toks = html::tokens(src);
    let mut out = Vec::new();
    let digest = crate::digest(src.as_bytes());
    if src.len() > crate::MAX_PAGE {
        out.push(Refusal::new(
            "LEAF-040",
            None,
            format!(
                "the page is {} bytes; the limit is {}",
                src.len(),
                crate::MAX_PAGE
            ),
        ));
    }
    unclosed(src, &toks, &line_index, &mut out);
    let read = match read_toks(src, &toks) {
        Ok(r) => Some(r),
        Err(r) => {
            out.push(r);
            None
        }
    };
    let (mut bound, mut values, mut controls) = (0, 0, 0);
    if let Some((r, mline, dline)) = &read {
        for e in manifest_rules(&r.manifest) {
            out.push(Refusal::new("LEAF-002", Some(*mline), e));
        }
        if let Some(s) = &r.manifest.data_schema
            && crate::schema::unsupported(s).is_empty()
        {
            for e in crate::schema::validate(s, &r.data) {
                out.push(Refusal::new("LEAF-003", Some(*dline), e));
            }
        }
        let mut all = BTreeSet::new();
        leaves(&r.data, "", &mut all);
        values = all.len();
        let mut shown = BTreeSet::new();
        for b in binds(src, &toks) {
            let Some(v) = r.data.pointer(&b.pointer) else {
                out.push(Refusal::new(
                    "LEAF-010",
                    Some(b.line),
                    format!(
                        "data-leaf-bind=\"{}\" resolves to nothing in the data",
                        b.pointer
                    ),
                ));
                continue;
            };
            match format_value(v, &b.format) {
                Err(e) => out.push(Refusal::new(
                    "LEAF-011",
                    Some(b.line),
                    format!("data-leaf-bind=\"{}\": {e}", b.pointer),
                )),
                Ok(want) if html::collapse(&want) != b.text => out.push(
                    Refusal::new("LEAF-012", Some(b.line), "bound text differs from data")
                        .fix("foremain leaf build <page.html> --rebind")
                        .detail(format!(
                            "page: {:?}    data {}: {:?}",
                            b.text, b.pointer, want
                        )),
                ),
                Ok(_) => {
                    let mut s = BTreeSet::new();
                    leaves(v, &b.pointer, &mut s);
                    shown.extend(s);
                }
            }
        }
        bound = shown.len();
        controls = r.manifest.controls.len();
        let mut drawn: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
        for t in &toks {
            if let Some(c) = t.attr("data-leaf-control") {
                drawn.entry(c).or_default().push(line_index.of(t.span().0));
            }
        }
        for c in &r.manifest.controls {
            match drawn.get(c.id.as_str()).map(Vec::as_slice) {
                None | Some([]) => out.push(Refusal::new(
                    "LEAF-020",
                    Some(*mline),
                    format!("control {:?} is declared but not drawn", c.id),
                )),
                Some([_]) => {}
                Some([_, again, ..]) => out.push(Refusal::new(
                    "LEAF-020",
                    Some(*again),
                    format!("control {:?} is drawn twice", c.id),
                )),
            }
        }
        for (id, lines) in &drawn {
            if !r.manifest.controls.iter().any(|c| c.id == *id) {
                out.push(Refusal::new(
                    "LEAF-020",
                    lines.first().copied(),
                    format!("control {id:?} is drawn but not declared"),
                ));
            }
        }
    }
    resources(src, &toks, read.as_ref().map(|r| &r.0.manifest), &mut out);
    out.sort_by_key(|r| r.line.unwrap_or(0));
    Report {
        schema: "leaf.check.v1",
        digest,
        ok: out.is_empty(),
        refusals: out,
        bound,
        values,
        controls,
    }
}

/// Elements a browser keeps in `<head>` (HTML, "in head" insertion mode).
const HEAD_CONTENT: &[&str] = &[
    "base", "basefont", "bgsound", "link", "meta", "title", "noscript", "noframes", "style",
    "script", "template",
];

/// Whether token `i` sits where a browser still reads `<head>`: only the
/// doctype, comments, white space and head elements come before it.
pub(crate) fn in_head(src: &str, toks: &[Tok], i: usize) -> bool {
    toks[..i].iter().all(|t| match t {
        Tok::Start { name, .. } => {
            name == "html" || name == "head" || HEAD_CONTENT.contains(&name.as_str())
        }
        Tok::End { name, .. } => HEAD_CONTENT.contains(&name.as_str()),
        Tok::Text { start, end, raw } => {
            let text = src[*start..*end].trim();
            *raw || text.is_empty() || text.starts_with("<!")
        }
    })
}

/// Scripts, external references, credential fields, the runtime and CSP.
#[allow(clippy::too_many_lines)] // one pass over every tag and attribute
fn resources(src: &str, toks: &[Tok], m: Option<&Manifest>, out: &mut Vec<Refusal>) {
    let line_index = html::Lines::new(src);
    let links: Vec<String> = m.map_or_else(Vec::new, |m| {
        m.links.iter().filter_map(|l| url_origin(l)).collect()
    });
    let mut runtime = None;
    let mut csp = None;
    for (i, t) in toks.iter().enumerate() {
        let Tok::Start {
            name, attrs, start, ..
        } = t
        else {
            continue;
        };
        let line = line_index.of(*start);
        if name == "script" {
            let id = t.attr("id");
            let ty = t.attr("type");
            if id == Some("leaf-runtime") && ty.is_none() && t.attr("src").is_none() {
                if runtime.is_some() {
                    out.push(Refusal::new(
                        "LEAF-032",
                        Some(line),
                        "a second runtime script",
                    ));
                }
                runtime = Some((script_text(src, toks, i), line));
            } else if ty != Some(MANIFEST_TYPE) && ty != Some(DATA_TYPE) {
                out.push(Refusal::new(
                    "LEAF-032",
                    Some(line),
                    "a script other than the runtime",
                ));
            }
        }
        if name == "style" {
            css_refusals(script_text(src, toks, i), line, out);
        }
        if FRAMES.contains(&name.as_str()) {
            out.push(Refusal::new(
                "LEAF-031",
                Some(line),
                format!("<{name}> loads or embeds from outside the page"),
            ));
        }
        if name == "meta" {
            let equiv = t.attr("http-equiv").map(str::to_ascii_lowercase);
            match equiv.as_deref() {
                Some("refresh") => out.push(Refusal::new(
                    "LEAF-031",
                    Some(line),
                    "a meta refresh leaves the page",
                )),
                Some("content-security-policy") => {
                    if !in_head(src, toks, i) {
                        out.push(Refusal::new(
                            "LEAF-034",
                            Some(line),
                            "the content security policy is not in <head>, where a browser applies it",
                        ));
                    }
                    if csp.is_some() {
                        out.push(Refusal::new(
                            "LEAF-034",
                            Some(line),
                            "a second content security policy",
                        ));
                    }
                    csp = Some((t.attr("content").unwrap_or("").to_owned(), line));
                }
                _ => {}
            }
        }
        if name == "input"
            && t.attr("type")
                .is_some_and(|x| x.eq_ignore_ascii_case("password"))
        {
            out.push(Refusal::new("LEAF-033", Some(line), "a password field"));
        }
        for a in attrs {
            let v = a.value.trim();
            let low = v.to_ascii_lowercase();
            if a.name.starts_with("on") {
                out.push(Refusal::new(
                    "LEAF-032",
                    Some(line),
                    format!("an event attribute, {}", a.name),
                ));
            } else if low.starts_with("javascript:") {
                out.push(Refusal::new(
                    "LEAF-032",
                    Some(line),
                    format!("a javascript: URL in {}", a.name),
                ));
            } else if a.name == "style" {
                css_refusals(v, line, out);
            } else if a.name == "autocomplete"
                && low.split_whitespace().any(|w| CREDENTIALS.contains(&w))
            {
                out.push(Refusal::new(
                    "LEAF-033",
                    Some(line),
                    format!("autocomplete=\"{v}\" asks for credentials"),
                ));
            } else if URL_ATTRS.contains(&a.name.as_str()) && !v.is_empty() {
                let local = low.starts_with("data:") || v.starts_with('#');
                let linked = matches!(name.as_str(), "a" | "area")
                    && a.name == "href"
                    && url_origin(v).is_some_and(|o| links.contains(&o));
                if !local && !linked {
                    out.push(Refusal::new(
                        "LEAF-031",
                        Some(line),
                        format!("{}=\"{v}\" refers to something outside the page", a.name),
                    ));
                }
            }
        }
    }
    match runtime {
        None => out.push(
            Refusal::new("LEAF-030", None, "script#leaf-runtime is missing")
                .fix("foremain leaf build <page.html>"),
        ),
        Some((text, line)) => match crate::RUNTIMES.iter().find(|(_, r)| *r == text) {
            None => out.push(
                Refusal::new(
                    "LEAF-030",
                    Some(line),
                    "script#leaf-runtime is not a released runtime, byte for byte",
                )
                .fix("foremain leaf build <page.html>"),
            ),
            Some((_, r)) => {
                let want = crate::csp(r);
                match csp {
                    None => out.push(Refusal::new(
                        "LEAF-034",
                        None,
                        "the content security policy is missing",
                    )),
                    Some((have, l)) if have != want => out.push(
                        Refusal::new(
                            "LEAF-034",
                            Some(l),
                            "the content security policy is not the standard one",
                        )
                        .detail(format!("page: {have}\nwant: {want}")),
                    ),
                    Some(_) => {}
                }
            }
        },
    }
}
