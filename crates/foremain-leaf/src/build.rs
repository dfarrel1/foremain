//! `foremain leaf build` (docs/foreleaf.md 1, 3): fill a template with data,
//! or stamp a hand-written page with the runtime and its policy. No clock
//! and no random value is written, so the same input gives the same bytes.

use serde_json::Value;

use crate::errors::Refusal;
use crate::html::{self, Attr, Tok};
use crate::model::Manifest;
use crate::page::{self, DATA_TYPE, MANIFEST_TYPE};

/// The built-in templates: name and source.
pub const TEMPLATES: &[(&str, &str)] = &[
    ("approve", include_str!("../templates/approve.html")),
    ("choose", include_str!("../templates/choose.html")),
    ("report", include_str!("../templates/report.html")),
];

/// The built-in template `name`.
pub fn template(name: &str) -> Option<&'static str> {
    TEMPLATES.iter().find(|(n, _)| *n == name).map(|(_, t)| *t)
}

/// JSON for a script data block: pretty, with `<` escaped so the text can
/// never close the element.
pub fn block_json<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_string_pretty(v)
        .expect("JSON serializes")
        .replace('<', "\\u003c")
}

fn absolute(scope: &str, p: &str) -> String {
    if p.starts_with('/') {
        p.to_owned()
    } else if p.is_empty() {
        scope.to_owned()
    } else {
        format!("{scope}/{p}")
    }
}

fn present(v: Option<&Value>) -> bool {
    !matches!(v, None | Some(Value::Null | Value::Bool(false)))
        && !v.is_some_and(|x| x.as_array().is_some_and(Vec::is_empty))
}

/// Expand `data-leaf-if` and `data-leaf-each`, make relative bind pointers
/// absolute, and write every bound text from `data`.
pub fn expand(src: &str, data: &Value, scope: &str) -> Result<String, Refusal> {
    let (toks, line_index) = (html::tokens(src), html::Lines::new(src));
    let mut out = String::with_capacity(src.len());
    let mut i = 0;
    let mut copied = 0;
    while i < toks.len() {
        let t = &toks[i];
        let Tok::Start {
            name,
            attrs,
            start,
            end,
            closed,
        } = t
        else {
            i += 1;
            continue;
        };
        let has = |k: &str| attrs.iter().any(|a| a.name == k);
        if !(has("data-leaf-if") || has("data-leaf-each") || has("data-leaf-bind")) {
            i += 1;
            continue;
        }
        let line = line_index.of(*start);
        let close = html::matching_end(&toks, i).ok_or_else(|| {
            Refusal::new(
                "LEAF-010",
                Some(line),
                format!("<{name}> with a binding is never closed"),
            )
        })?;
        out.push_str(&src[copied..*start]);
        let (inner_from, inner_to) = (*end, toks[close].span().0);
        let after = toks[close].span().1;
        let mut attrs: Vec<Attr> = attrs.clone();
        if let Some(k) = attrs.iter().position(|a| a.name == "data-leaf-if") {
            let p = absolute(scope, &attrs[k].value);
            attrs.remove(k);
            if !present(data.pointer(&p)) {
                copied = if *closed { *end } else { after };
                i = close + 1;
                continue;
            }
        }
        let tail = if *closed { "" } else { &src[inner_to..after] };
        if let Some(a) = attrs.iter_mut().find(|a| a.name == "data-leaf-each") {
            let p = absolute(scope, &a.value);
            a.value.clone_from(&p);
            let Some(Value::Array(items)) = data.pointer(&p) else {
                return Err(Refusal::new(
                    "LEAF-010",
                    Some(line),
                    format!("data-leaf-each=\"{p}\" is not a list in the data"),
                ));
            };
            out.push_str(&html::start_tag(name, &attrs, *closed));
            for k in 0..items.len() {
                out.push_str(&expand(
                    &src[inner_from..inner_to],
                    data,
                    &format!("{p}/{k}"),
                )?);
            }
            out.push_str(tail);
        } else if let Some(a) = attrs.iter_mut().find(|a| a.name == "data-leaf-bind") {
            let p = absolute(scope, &a.value);
            a.value.clone_from(&p);
            let format = attrs
                .iter()
                .find(|a| a.name == "data-leaf-format")
                .map_or("text", |a| a.value.as_str());
            let Some(v) = data.pointer(&p) else {
                return Err(Refusal::new(
                    "LEAF-010",
                    Some(line),
                    format!("data-leaf-bind=\"{p}\" resolves to nothing in the data"),
                ));
            };
            let text = page::format_value(v, format).map_err(|e| {
                Refusal::new(
                    "LEAF-011",
                    Some(line),
                    format!("data-leaf-bind=\"{p}\": {e}"),
                )
            })?;
            out.push_str(&html::start_tag(name, &attrs, false));
            out.push_str(&html::escape_text(&text));
            out.push_str(if tail.is_empty() { "" } else { tail });
            if *closed {
                out.push_str(&format!("</{name}>"));
            }
        } else {
            out.push_str(&html::start_tag(name, &attrs, *closed));
            out.push_str(&expand(&src[inner_from..inner_to], data, scope)?);
            out.push_str(tail);
        }
        copied = if *closed { *end } else { after };
        i = close + 1;
    }
    out.push_str(&src[copied..]);
    Ok(out)
}

/// Replace the byte range of every token for which `f` returns new text.
fn rewrite(src: &str, f: impl Fn(&[Tok], usize) -> Option<(usize, usize, String)>) -> String {
    let toks = html::tokens(src);
    let mut edits: Vec<(usize, usize, String)> =
        (0..toks.len()).filter_map(|i| f(&toks, i)).collect();
    edits.sort_by_key(|e| e.0);
    let mut out = String::with_capacity(src.len());
    let mut at = 0;
    for (a, z, text) in edits {
        if a < at {
            continue;
        }
        out.push_str(&src[at..a]);
        out.push_str(&text);
        at = z;
    }
    out.push_str(&src[at..]);
    out
}

/// Set the content of the raw element (script or title) the predicate
/// picks.
fn set_raw(src: &str, pick: impl Fn(&Tok) -> bool, text: &str) -> String {
    rewrite(src, |toks, i| match (&toks[i], toks.get(i + 1)) {
        (
            t @ Tok::Start { .. },
            Some(Tok::Text {
                start,
                end,
                raw: true,
            }),
        ) if pick(t) => Some((*start, *end, text.to_owned())),
        _ => None,
    })
}

/// Stamp a page: `data-leaf="1"`, the standard policy and the current
/// runtime, replacing any earlier ones.
pub fn stamp(src: &str) -> String {
    let runtime = crate::runtime();
    let meta = format!(
        "<meta http-equiv=\"Content-Security-Policy\" content=\"{}\">",
        html::escape_attr(&crate::csp(runtime))
    );
    let script = format!("<script id=\"leaf-runtime\">{runtime}</script>");
    let toks = html::tokens(src);
    let is_csp = |t: &Tok| {
        t.start_name() == Some("meta")
            && t.attr("http-equiv")
                .is_some_and(|v| v.eq_ignore_ascii_case("content-security-policy"))
    };
    let is_runtime =
        |t: &Tok| t.start_name() == Some("script") && t.attr("id") == Some("leaf-runtime");
    // A policy outside <head> is removed and a new one put where it applies.
    let first_csp = toks
        .iter()
        .position(is_csp)
        .filter(|&i| page::in_head(src, &toks, i));
    let has_csp = first_csp.is_some();
    let has_runtime = toks.iter().any(is_runtime);
    let has_charset = toks
        .iter()
        .any(|t| t.start_name() == Some("meta") && t.attr("charset").is_some());
    let has_head = toks.iter().any(|t| t.start_name() == Some("head"));
    let first_html = toks.iter().position(|t| t.start_name() == Some("html"));
    let has_body_end = toks
        .iter()
        .any(|t| matches!(t, Tok::End { name, .. } if name == "body"));
    let mut out = rewrite(src, |toks, i| {
        let t = &toks[i];
        let (a, z) = t.span();
        match t {
            Tok::Start {
                name,
                attrs,
                closed,
                ..
            } if name == "html" => {
                let mut attrs = attrs.clone();
                attrs.retain(|x| x.name != "data-leaf");
                attrs.push(Attr {
                    name: "data-leaf".into(),
                    value: "1".into(),
                });
                let mut tag = html::start_tag(name, &attrs, *closed);
                if !has_csp && !has_charset && !has_head && first_html == Some(i) {
                    tag = format!("{tag}\n{meta}");
                }
                Some((a, z, tag))
            }
            // One policy: the first is replaced, any other removed.
            _ if is_csp(t) && first_csp == Some(i) => Some((a, z, meta.clone())),
            _ if is_csp(t) => Some((a, z, String::new())),
            Tok::Start { name, .. }
                if !has_csp
                    && ((name == "meta" && t.attr("charset").is_some())
                        || (name == "head" && !has_charset)) =>
            {
                Some((a, z, format!("{}\n{meta}", &src[a..z])))
            }
            _ if is_runtime(t) => {
                let close = html::matching_end(toks, i).map_or(z, |e| toks[e].span().1);
                Some((a, close, script.clone()))
            }
            Tok::End { name, .. } if name == "body" && !has_runtime => {
                Some((a, z, format!("{script}\n</body>")))
            }
            _ => None,
        }
    });
    // A page with no </body> still gets the runtime, at its end.
    if !has_runtime && !has_body_end {
        if !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(&script);
        out.push('\n');
    }
    out
}

/// Fill a template with data: resolve `options_from`, check the data,
/// expand and bind, write the manifest and data blocks and the title, and
/// stamp.
pub fn from_template(template: &str, data: &Value) -> Result<String, Refusal> {
    let read = page::read(template)?;
    let mut m: Manifest = read.manifest;
    if let Some(s) = &m.data_schema {
        let gaps = crate::schema::unsupported(s);
        if let Some(g) = gaps.first() {
            return Err(Refusal::new(
                "LEAF-002",
                None,
                format!("data_schema{g}: a keyword the kernel does not check"),
            ));
        }
        let e = crate::schema::validate(s, data);
        if !e.is_empty() {
            return Err(Refusal::new("LEAF-003", None, e.join("; ")));
        }
    }
    for c in &mut m.controls {
        if let Some(p) = c.options_from.take() {
            let Some(Value::Array(items)) = data.pointer(&p) else {
                return Err(Refusal::new(
                    "LEAF-010",
                    None,
                    format!("control {:?}: options_from {p} is not a list", c.id),
                ));
            };
            c.options = items
                .iter()
                .filter_map(|x| x.as_str().or_else(|| x.get("id").and_then(Value::as_str)))
                .map(str::to_owned)
                .collect();
        }
    }
    if let Some(t) = data.get("title").and_then(Value::as_str) {
        t.clone_into(&mut m.title);
    }
    let src = set_raw(
        template,
        |t| t.attr("type") == Some(MANIFEST_TYPE),
        &format!("\n{}\n", block_json(&m)),
    );
    let src = set_raw(
        &src,
        |t| t.attr("type") == Some(DATA_TYPE),
        &format!("\n{}\n", block_json(data)),
    );
    let src = set_raw(
        &src,
        |t| t.start_name() == Some("title"),
        &html::escape_text(&m.title),
    );
    stamped(&expand(&src, data, "")?)
}

/// Stamp a hand-written page; with `rebind`, rewrite every bound text from
/// its data block first.
pub fn hand_written(src: &str, rebind: bool) -> Result<String, Refusal> {
    let read = page_or_unstamped(src)?;
    let body = if rebind {
        expand(src, &read.data, "")?
    } else {
        src.to_owned()
    };
    stamped(&body)
}

/// Stamp `src`, and refuse when markup before the runtime or the policy
/// (a tag never closed, an end tag running into the next) swallows what was
/// inserted, so that a page `build` writes always carries both.
fn stamped(src: &str) -> Result<String, Refusal> {
    let out = stamp(src);
    let report = page::check(&out);
    let Some(refused) = report
        .refusals
        .iter()
        .find(|f| f.code == "LEAF-030" || f.code == "LEAF-034")
    else {
        return Ok(out);
    };
    let toks = html::tokens(&out);
    let (what, marker) = if refused.code == "LEAF-034" {
        ("policy", "<meta http-equiv=\"Content-Security-Policy\"")
    } else {
        ("runtime", "<script id=\"leaf-runtime\">")
    };
    let at = out.rfind(marker).unwrap_or(0);
    let swallower = toks
        .iter()
        .find(|t| t.span().0 < at && at < t.span().1)
        .map_or_else(String::new, |t| {
            let (a, z) = t.span();
            let s = html::collapse(&out[a..z]);
            format!(": `{}` ", s.chars().take(24).collect::<String>())
        });
    Err(Refusal::new(
        "LEAF-001",
        None,
        format!("a tag before the {what} is not closed{swallower}takes in the {what} build inserted"),
    )
    .fix("Close every tag with > and every <script>, <style>, <title> and <textarea> with its end tag, then build again."))
}

/// Read a page that may not carry `data-leaf="1"` yet.
fn page_or_unstamped(src: &str) -> Result<page::Read, Refusal> {
    match page::read(src) {
        Err(r) if r.code == "LEAF-004" => page::read(&stamp(src)),
        other => other,
    }
}
