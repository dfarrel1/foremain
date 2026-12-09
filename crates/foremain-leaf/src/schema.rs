//! The JSON Schema keywords a `data_schema` may use, and the check of data
//! against it. A keyword outside this set is refused (`LEAF-002`), so a
//! schema never passes because a rule was skipped.

use serde_json::Value;

/// Keywords that carry no rule.
const ANNOTATIONS: &[&str] = &[
    "$schema",
    "$id",
    "$comment",
    "title",
    "description",
    "default",
    "examples",
    "format",
    "readOnly",
    "deprecated",
];

/// Keywords that are checked.
const CHECKED: &[&str] = &[
    "type",
    "enum",
    "const",
    "required",
    "properties",
    "additionalProperties",
    "items",
    "minItems",
    "maxItems",
    "minLength",
    "maxLength",
    "minimum",
    "maximum",
    "exclusiveMinimum",
    "exclusiveMaximum",
    "allOf",
    "anyOf",
    "oneOf",
    "not",
    "$ref",
    "$defs",
];

/// Every keyword in `schema` the checker does not know, as JSON pointers.
pub fn unsupported(schema: &Value) -> Vec<String> {
    let mut out = Vec::new();
    walk(schema, "", &mut out);
    out
}

fn walk(s: &Value, at: &str, out: &mut Vec<String>) {
    let Value::Object(m) = s else {
        if !s.is_boolean() {
            out.push(format!("{at} (a schema is an object or a boolean)"));
        }
        return;
    };
    for (k, v) in m {
        let here = format!("{at}/{k}");
        if ANNOTATIONS.contains(&k.as_str()) {
            continue;
        }
        if !CHECKED.contains(&k.as_str()) {
            out.push(here);
            continue;
        }
        match (k.as_str(), v) {
            ("properties" | "$defs", Value::Object(p)) => {
                for (n, sub) in p {
                    walk(sub, &format!("{here}/{n}"), out);
                }
            }
            ("allOf" | "anyOf" | "oneOf", Value::Array(a)) => {
                for (i, sub) in a.iter().enumerate() {
                    walk(sub, &format!("{here}/{i}"), out);
                }
            }
            ("items" | "not" | "additionalProperties", sub) => walk(sub, &here, out),
            ("$ref", Value::String(r)) if !r.starts_with("#/$defs/") => {
                out.push(format!("{here} (only #/$defs/ references)"));
            }
            _ => {}
        }
    }
}

/// Check `data` against `schema`; each failure as `pointer: reason`.
pub fn validate(schema: &Value, data: &Value) -> Vec<String> {
    let mut out = Vec::new();
    check(schema, schema, data, "", &mut out);
    out
}

fn type_ok(t: &str, v: &Value) -> bool {
    match t {
        "object" => v.is_object(),
        "array" => v.is_array(),
        "string" => v.is_string(),
        "number" => v.is_number(),
        "integer" => v.as_f64().is_some_and(|n| n.fract() == 0.0),
        "boolean" => v.is_boolean(),
        "null" => v.is_null(),
        _ => false,
    }
}

#[allow(clippy::too_many_lines, clippy::cast_precision_loss)] // one keyword after another; lengths far below 2^52
fn check(root: &Value, s: &Value, v: &Value, at: &str, out: &mut Vec<String>) {
    let here = if at.is_empty() { "/" } else { at };
    let m = match s {
        Value::Bool(false) => {
            out.push(format!("{here}: no value is allowed here"));
            return;
        }
        Value::Object(m) => m,
        _ => return,
    };
    if let Some(r) = m.get("$ref").and_then(Value::as_str) {
        let target = r
            .strip_prefix('#')
            .and_then(|p| root.pointer(p))
            .unwrap_or(&Value::Bool(false));
        check(root, target, v, at, out);
    }
    if let Some(t) = m.get("type") {
        let names: Vec<&str> = match t {
            Value::String(x) => vec![x],
            Value::Array(a) => a.iter().filter_map(Value::as_str).collect(),
            _ => vec![],
        };
        if !names.iter().any(|n| type_ok(n, v)) {
            out.push(format!("{here}: expected {}", names.join(" or ")));
            return;
        }
    }
    if let Some(Value::Array(e)) = m.get("enum")
        && !e.contains(v)
    {
        out.push(format!("{here}: not one of the allowed values"));
    }
    if let Some(c) = m.get("const")
        && c != v
    {
        out.push(format!("{here}: must be {c}"));
    }
    let num = |k: &str| m.get(k).and_then(Value::as_f64);
    if let Some(n) = v.as_f64() {
        for (k, bad) in [
            ("minimum", num("minimum").is_some_and(|x| n < x)),
            ("maximum", num("maximum").is_some_and(|x| n > x)),
            (
                "exclusiveMinimum",
                num("exclusiveMinimum").is_some_and(|x| n <= x),
            ),
            (
                "exclusiveMaximum",
                num("exclusiveMaximum").is_some_and(|x| n >= x),
            ),
        ] {
            if bad {
                out.push(format!("{here}: {n} fails {k}"));
            }
        }
    }
    if let Some(sv) = v.as_str() {
        let len = sv.chars().count() as f64;
        if num("minLength").is_some_and(|x| len < x) || num("maxLength").is_some_and(|x| len > x) {
            out.push(format!("{here}: length {len} is out of range"));
        }
    }
    if let Some(a) = v.as_array() {
        let len = a.len() as f64;
        if num("minItems").is_some_and(|x| len < x) || num("maxItems").is_some_and(|x| len > x) {
            out.push(format!("{here}: {len} items is out of range"));
        }
        if let Some(items) = m.get("items") {
            for (i, x) in a.iter().enumerate() {
                check(root, items, x, &format!("{at}/{i}"), out);
            }
        }
    }
    if let Some(o) = v.as_object() {
        if let Some(Value::Array(req)) = m.get("required") {
            for r in req.iter().filter_map(Value::as_str) {
                if !o.contains_key(r) {
                    out.push(format!("{here}: missing required {r:?}"));
                }
            }
        }
        let props = m.get("properties").and_then(Value::as_object);
        for (k, x) in o {
            let p = format!("{at}/{}", k.replace('~', "~0").replace('/', "~1"));
            match props.and_then(|p| p.get(k)) {
                Some(sub) => check(root, sub, x, &p, out),
                None => {
                    if let Some(extra) = m.get("additionalProperties") {
                        check(root, extra, x, &p, out);
                    }
                }
            }
        }
    }
    let passes = |sub: &Value| {
        let mut e = Vec::new();
        check(root, sub, v, at, &mut e);
        e.is_empty()
    };
    let list = |k: &str| m.get(k).and_then(Value::as_array);
    if let Some(all) = list("allOf") {
        for sub in all {
            check(root, sub, v, at, out);
        }
    }
    if let Some(any) = list("anyOf")
        && !any.iter().any(passes)
    {
        out.push(format!("{here}: matches none of anyOf"));
    }
    if let Some(one) = list("oneOf")
        && one.iter().filter(|s| passes(s)).count() != 1
    {
        out.push(format!("{here}: must match exactly one of oneOf"));
    }
    if let Some(not) = m.get("not")
        && passes(not)
    {
        out.push(format!("{here}: matches a schema under not"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_section_one_example_passes_and_a_gap_is_named() {
        let s = json!({"type": "object", "required": ["version", "steps"],
            "properties": {"steps": {"type": "array", "items": {"$ref": "#/$defs/step"}}},
            "$defs": {"step": {"type": "object", "required": ["name"]}}});
        assert_eq!(unsupported(&s), Vec::<String>::new());
        let ok = json!({"version": "0.4", "steps": [{"name": "migrate", "risk": "medium"}]});
        assert_eq!(validate(&s, &ok), Vec::<String>::new());
        let bad = json!({"steps": [{}]});
        let e = validate(&s, &bad);
        assert!(e.iter().any(|x| x.contains("\"version\"")), "{e:?}");
        assert!(e.iter().any(|x| x.starts_with("/steps/0")), "{e:?}");
    }

    #[test]
    fn unknown_keywords_are_named() {
        let s = json!({"type": "object", "properties": {"a": {"pattern": "x"}}, "if": {}});
        assert_eq!(unsupported(&s), vec!["/if", "/properties/a/pattern"]);
    }
}
