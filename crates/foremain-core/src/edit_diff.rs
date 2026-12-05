//! Edit diffs and real snippet lines for lens, ported from today's
//! `register.tsx` (phase 7). The file's text comes in as an argument; reading
//! it stays with the caller.

use std::sync::LazyLock;

use regex::Regex;

use crate::js::{self, Json};

/// A unified diff of one edit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditDiff {
    /// `@@ -a,b +c,d @@` and at most 60 body lines.
    pub diff: String,
    /// Lines added.
    pub added: usize,
    /// Lines removed.
    pub removed: usize,
}

/// lens's `editDiff`: one hunk for an Edit call, shared leading and trailing
/// lines trimmed to two lines of context, numbered from where the new text
/// sits in the file after the edit (line 1 when the file is unreadable or the
/// text is not found).
pub fn edit_diff(file_text: Option<&str>, old: &str, new: &str) -> EditDiff {
    let at = file_text
        .and_then(|t| t.find(new).map(|i| t[..i].split('\n').count()))
        .unwrap_or(1);
    let o: Vec<&str> = old.split('\n').collect();
    let n: Vec<&str> = new.split('\n').collect();
    let mut pre = 0;
    while pre < o.len() - 1 && pre < n.len() - 1 && o[pre] == n[pre] {
        pre += 1;
    }
    let mut suf = 0;
    while suf < o.len() - pre - 1
        && suf < n.len() - pre - 1
        && o[o.len() - 1 - suf] == n[n.len() - 1 - suf]
    {
        suf += 1;
    }
    let (ctx_pre, ctx_suf) = (pre.min(2), suf.min(2));
    let o_mid = &o[pre..o.len() - suf];
    let n_mid = &n[pre..n.len() - suf];
    let head = &o[pre - ctx_pre..pre];
    let tail = &o[o.len() - suf..o.len() - suf + ctx_suf];
    let start = at + pre - ctx_pre;
    let body: Vec<String> = head
        .iter()
        .map(|l| format!(" {l}"))
        .chain(o_mid.iter().map(|l| format!("-{l}")))
        .chain(n_mid.iter().map(|l| format!("+{l}")))
        .chain(tail.iter().map(|l| format!(" {l}")))
        .collect();
    let hdr = format!(
        "@@ -{start},{} +{start},{} @@",
        head.len() + o_mid.len() + tail.len(),
        head.len() + n_mid.len() + tail.len()
    );
    let mut lines = vec![hdr];
    lines.extend(body.into_iter().take(60));
    EditDiff {
        diff: lines.join("\n"),
        added: n_mid.len(),
        removed: o_mid.len(),
    }
}

/// lens's `langOf`: the highlighter id for a path's extension, or empty.
pub fn lang_of(path: &str) -> &'static str {
    let ext = path.rsplit('.').next().unwrap_or("").to_lowercase();
    match ext.as_str() {
        "ts" => "ts",
        "tsx" => "tsx",
        "js" => "js",
        "py" => "python",
        "rs" => "rust",
        "go" => "go",
        "sh" => "bash",
        "yml" | "yaml" => "yaml",
        "json" => "json",
        "md" => "markdown",
        "sql" => "sql",
        "toml" => "toml",
        "html" => "html",
        "css" => "css",
        "tf" => "hcl",
        _ => "",
    }
}

static REF: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(\S+?\.[A-Za-z0-9]+):([0-9]+)(?:\s*[-–]\s*([0-9]+))?").expect("snippet ref")
});

fn with(sn: &Json, add: Vec<(&str, Json)>) -> Json {
    let mut es = match sn {
        Json::Obj(es) => es.clone(),
        _ => Vec::new(),
    };
    es.extend(add.into_iter().map(|(k, v)| (k.to_owned(), v)));
    Json::object(es)
}

/// lens's `realLines`: when the snippet's `ref` names `path:start[-end]`,
/// replace its code with the file's true lines (two lines of context, at most
/// 24) and its language with the path's; when the file cannot be read, keep
/// the code and record the path and start line.
pub fn real_lines(sn: &Json, read_file: &dyn Fn(&str) -> Option<String>) -> Json {
    let rf = js::string(sn.get("ref"));
    let Some(m) = REF.captures(&rf) else {
        return sn.clone();
    };
    let path = m.get(1).map_or("", |x| x.as_str());
    let a = js::number(Some(&Json::from(m.get(2).map_or("1", |x| x.as_str()))));
    #[allow(clippy::cast_precision_loss)]
    let b = if let Some(x) = m.get(3) {
        js::number(Some(&Json::from(x.as_str())))
    } else {
        let code = js::string(sn.get("code"));
        a + (code.split('\n').count().saturating_sub(1)) as f64
    };
    let Some(text) = read_file(path) else {
        return with(
            sn,
            vec![("path", Json::from(path)), ("startLine", Json::Num(a))],
        );
    };
    let lines: Vec<&str> = text.split('\n').collect();
    #[allow(clippy::cast_precision_loss)]
    let count = lines.len() as f64;
    let start = (a.min(b) - 2.0).max(1.0);
    let end = count.min(a.max(b) + 2.0).min(start + 24.0);
    if start > count {
        return sn.clone();
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let code = if end >= start {
        lines[(start - 1.0) as usize..end as usize].join("\n")
    } else {
        String::new()
    };
    let lang = match lang_of(path) {
        "" => sn.get("language").cloned().unwrap_or(Json::Null),
        l => Json::from(l),
    };
    with(
        sn,
        vec![
            ("path", Json::from(path)),
            ("startLine", Json::Num(start)),
            ("code", Json::from(code)),
            ("language", lang),
            (
                "ref",
                Json::from(format!(
                    "{path}:{}-{}",
                    js::number_to_string(start),
                    js::number_to_string(end)
                )),
            ),
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diff_trims_shared_lines_to_two_of_context() {
        let old = "a\nb\nc\nd\ne\nf";
        let new = "a\nb\nc\nX\ne\nf";
        let file = "top\na\nb\nc\nX\ne\nf\n";
        let d = edit_diff(Some(file), old, new);
        assert_eq!(d.diff, "@@ -3,5 +3,5 @@\n b\n c\n-d\n+X\n e\n f");
        assert_eq!((d.added, d.removed), (1, 1));
        assert!(
            edit_diff(None, "x", "y")
                .diff
                .starts_with("@@ -1,1 +1,1 @@")
        );
    }

    #[test]
    fn real_lines_reads_the_named_range() {
        let text = (1..=40)
            .map(|i| format!("l{i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let sn: Json =
            serde_json::from_str(r#"{"language":"text","code":"x","ref":"src/a.rs:10-12"}"#)
                .unwrap();
        let out = real_lines(&sn, &|_| Some(text.clone()));
        assert_eq!(out.get("ref").unwrap().as_str(), Some("src/a.rs:8-14"));
        assert_eq!(out.get("language").unwrap().as_str(), Some("rust"));
        assert_eq!(
            out.get("code").unwrap().as_str(),
            Some("l8\nl9\nl10\nl11\nl12\nl13\nl14")
        );
        let missing = real_lines(&sn, &|_| None);
        assert_eq!(missing.get("startLine"), Some(&Json::Num(10.0)));
    }
}
