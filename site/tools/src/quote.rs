//! Quotes stay verbatim: a `<blockquote data-src="<repo path>">` on a page must
//! hold, paragraph by paragraph and table cell by table cell, text that is in
//! that file now. Markdown emphasis and code marks and HTML tags are ignored;
//! whitespace is compared as single spaces.

use std::fs;
use std::path::Path;

/// Text with tags dropped, the five entities the pages use decoded, and
/// whitespace collapsed.
fn plain_html(s: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    let out = out
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&");
    squash(&out)
}

/// Markdown with `**` and backticks dropped and whitespace collapsed.
fn plain_md(s: &str) -> String {
    squash(&s.replace("**", "").replace('`', ""))
}

fn squash(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The inner text of every `<tag ...>...</tag>` in `html`, in order.
fn elements<'a>(html: &'a str, tag: &str) -> Vec<&'a str> {
    let (open, close) = (format!("<{tag}"), format!("</{tag}>"));
    let mut out = Vec::new();
    let mut rest = html;
    while let Some(i) = rest.find(&open) {
        let after = &rest[i + open.len()..];
        if !after.starts_with(['>', ' ']) {
            rest = after;
            continue;
        }
        let Some(gt) = after.find('>') else { break };
        let body = &after[gt + 1..];
        let Some(end) = body.find(&close) else { break };
        out.push(&body[..end]);
        rest = &body[end + close.len()..];
    }
    out
}

/// Every quote on `html` that is no longer in its source under `repo`.
pub fn stale(name: &str, html: &str, repo: &Path) -> Vec<String> {
    let mut bad = Vec::new();
    let mut rest = html;
    while let Some(i) = rest.find("<blockquote") {
        let after = &rest[i..];
        let Some(end) = after.find("</blockquote>") else {
            break;
        };
        let block = &after[..end];
        rest = &after[end..];
        let Some(src) = block
            .split("data-src=\"")
            .nth(1)
            .and_then(|s| s.split('"').next())
        else {
            continue;
        };
        let Ok(md) = fs::read_to_string(repo.join(src)) else {
            bad.push(format!(
                "site/{name}: it quotes {src}, which does not exist"
            ));
            continue;
        };
        let md = plain_md(&md);
        for piece in elements(block, "p")
            .into_iter()
            .chain(elements(block, "td"))
        {
            let text = plain_html(piece);
            if !text.is_empty() && !md.contains(&text) {
                bad.push(format!(
                    "site/{name}: the quote \"{}\" is no longer in {src}; copy the current text from it",
                    text.chars().take(60).collect::<String>()
                ));
            }
        }
    }
    bad
}

/// Every stale quote on every page under `site`.
pub fn problems(site: &Path) -> Vec<String> {
    let repo = site.parent().unwrap_or(site);
    let mut bad = Vec::new();
    for e in crate::nav::PAGES {
        let path = e.path.split('#').next().unwrap_or(e.path);
        if let Ok(html) = fs::read_to_string(site.join(path)) {
            bad.extend(stale(path, &html, repo));
        }
    }
    bad.sort();
    bad.dedup();
    bad
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo(name: &str, md: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("site-quote-{name}-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("SKILL.md"), md).unwrap();
        d
    }

    const MD: &str = "## The rule\n\n**Before a slow step, ask.** If you want\nan answer, probe first.\n\n| Instead of | Ask |\n|---|---|\n| A deploy | `curl -o /dev/null` |\n";

    #[test]
    fn a_verbatim_quote_passes() {
        let d = repo("ok", MD);
        let html = "<blockquote data-src=\"SKILL.md\"><h3>The rule</h3><p><b>Before a slow step, ask.</b> If you want\nan answer, probe first.</p><table><tr><td>A deploy</td><td><code>curl -o /dev/null</code></td></tr></table></blockquote>";
        assert!(stale("p.html", html, &d).is_empty());
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_changed_source_fails() {
        let d = repo("changed", &MD.replace("probe first", "run it"));
        let html = "<blockquote data-src=\"SKILL.md\"><p>If you want an answer, probe first.</p></blockquote>";
        let bad = stale("p.html", html, &d);
        assert_eq!(bad.len(), 1, "{bad:?}");
        assert!(bad[0].contains("no longer in SKILL.md"));
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_missing_source_fails() {
        let d = repo("missing", MD);
        let html = "<blockquote data-src=\"gone.md\"><p>x</p></blockquote>";
        assert!(stale("p.html", html, &d)[0].contains("does not exist"));
        fs::remove_dir_all(&d).unwrap();
    }
}
