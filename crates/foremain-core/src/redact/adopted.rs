//! gitleaks' default rule set, adopted whole (design 39.6): the 221 rules
//! of `config/gitleaks.toml` at gitleaks commit
//! 5f6ec56cfa6f8c67648d863582c7ae2f206d5c1c (MIT License, copyright
//! Zachary Rice; `gitleaks/LICENSE-MIT`), kept byte for byte as
//! `gitleaks/gitleaks.toml` and read here: each rule's regex, secret group,
//! entropy floor, keywords and allowlists. Updating is replacing the file. Each rule runs as gitleaks runs it: only
//! when one of its keywords is in the text, its secret is the rule's secret
//! group (else the first non-empty group, else the whole match), a secret
//! under the rule's entropy floor is kept, and a secret an allowlist names
//! is kept. Only the secret is withheld; the rest of the match stays.

use std::sync::LazyLock;

use regex::Regex;

static GITLEAKS_TOML: &str = include_str!("gitleaks/gitleaks.toml");

/// One value of the subset of TOML `gitleaks.toml` uses.
#[derive(Debug, Clone, PartialEq)]
enum Value {
    Str(String),
    Num(f64),
    List(Vec<String>),
}

/// A table: its keys and values in file order.
type Table = Vec<(String, Value)>;

/// The tables of `gitleaks.toml`: the global `[allowlist]`, and each
/// `[[rules]]` with its `[[rules.allowlists]]`.
#[derive(Default)]
struct Toml {
    global: Table,
    rules: Vec<(Table, Vec<Table>)>,
}

/// A string literal at the start of `s` (`'''x'''`, `'x'` or `"x"`) and
/// the rest of the line after it.
fn string(s: &str) -> Option<(String, &str)> {
    if let Some(r) = s.strip_prefix("'''") {
        let end = r.find("'''")?;
        return Some((r[..end].to_owned(), &r[end + 3..]));
    }
    if let Some(r) = s.strip_prefix('\'') {
        let end = r.find('\'')?;
        return Some((r[..end].to_owned(), &r[end + 1..]));
    }
    let r = s.strip_prefix('"')?;
    let mut out = String::new();
    let mut it = r.char_indices();
    while let Some((i, c)) = it.next() {
        match c {
            '"' => return Some((out, &r[i + 1..])),
            '\\' => match it.next()?.1 {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                e => out.push(e),
            },
            c => out.push(c),
        }
    }
    None
}

/// The items of a list whose text is `s` (without the brackets).
fn items(mut s: &str, out: &mut Vec<String>) -> Option<()> {
    loop {
        s = s.trim_start_matches([' ', '\t', ',']);
        if s.is_empty() || s.starts_with('#') {
            return Some(());
        }
        // An inline table (`{ id = "x" }`) is kept out of the list.
        if let Some(r) = s.strip_prefix('{') {
            s = &r[r.find('}')? + 1..];
            continue;
        }
        let (v, rest) = string(s)?;
        out.push(v);
        s = rest;
    }
}

/// Read `text`; `None` for a form outside the subset.
fn parse(text: &str) -> Option<Toml> {
    let mut t = Toml::default();
    let mut lines = text.lines();
    // Where `key = value` lines go: 0 global, 1 the last rule, 2 its last
    // allowlist, 3 ignored (the file's title and version).
    let mut at = 3;
    while let Some(raw) = lines.next() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        match line {
            "[allowlist]" => at = 0,
            "[[rules]]" => {
                t.rules.push((Vec::new(), Vec::new()));
                at = 1;
            }
            "[[rules.allowlists]]" => {
                t.rules.last_mut()?.1.push(Vec::new());
                at = 2;
            }
            _ => {
                let (key, v) = line.split_once('=')?;
                let (key, v) = (key.trim().to_owned(), v.trim());
                let value = if let Some(list) = v.strip_prefix('[') {
                    let mut out = Vec::new();
                    if let Some(inline) = list.strip_suffix(']') {
                        items(inline, &mut out)?;
                    } else {
                        items(list, &mut out)?;
                        loop {
                            let l = lines.next()?.trim();
                            if l == "]" {
                                break;
                            }
                            items(l, &mut out)?;
                        }
                    }
                    Value::List(out)
                } else if let Some(first) =
                    v.strip_prefix("\'\'\'").filter(|r| !r.contains("\'\'\'"))
                {
                    // A multi-line literal string, to the line that closes it.
                    let mut text = first.to_owned();
                    loop {
                        let l = lines.next()?;
                        if let Some(end) = l.find("\'\'\'") {
                            text.push('\n');
                            text.push_str(&l[..end]);
                            break;
                        }
                        text.push('\n');
                        text.push_str(l);
                    }
                    Value::Str(text.trim_start_matches('\n').to_owned())
                } else if let Some((s, _)) = string(v) {
                    Value::Str(s)
                } else if v == "true" || v == "false" {
                    Value::Num(if v == "true" { 1.0 } else { 0.0 })
                } else {
                    Value::Num(v.parse().ok()?)
                };
                let table = match at {
                    0 => &mut t.global,
                    1 => &mut t.rules.last_mut()?.0,
                    2 => t.rules.last_mut()?.1.last_mut()?,
                    _ => continue,
                };
                table.push((key, value));
            }
        }
    }
    Some(t)
}

fn get<'a>(t: &'a Table, key: &str) -> Option<&'a Value> {
    t.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

fn get_str<'a>(t: &'a Table, key: &str) -> Option<&'a str> {
    match get(t, key) {
        Some(Value::Str(s)) => Some(s),
        _ => None,
    }
}

fn get_list(t: &Table, key: &str) -> Vec<String> {
    match get(t, key) {
        Some(Value::List(l)) => l.clone(),
        _ => Vec::new(),
    }
}

fn get_num(t: &Table, key: &str) -> Option<f64> {
    match get(t, key) {
        Some(Value::Num(n)) => Some(*n),
        _ => None,
    }
}

/// What an allowlist's regexes are tested against.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Target {
    Secret,
    Match,
    Line,
}

struct Allow {
    target: Target,
    and: bool,
    regexes: Vec<Regex>,
    stopwords: Vec<String>,
}

/// One rule. Its regex compiles the first time one of its keywords is in
/// a text, so a process that redacts a few short texts compiles only the
/// rules those texts can match.
struct Rule {
    pattern: String,
    /// Go's syntax (gitleaks, betterleaks), read through [`ascii`]; or
    /// Microsoft's, used as written.
    go_syntax: bool,
    compiled: std::sync::OnceLock<Option<Regex>>,
    /// Microsoft's patterns name their secret `refine`; without it the
    /// secret is the whole match less the boundary characters around it.
    ms: bool,
    secret_group: usize,
    entropy: Option<f64>,
    keywords: Vec<String>,
    allows: Vec<Allow>,
}

impl Rule {
    fn new(pattern: &str, go_syntax: bool, ms: bool, secret_group: usize) -> Self {
        Rule {
            pattern: pattern.to_owned(),
            go_syntax,
            compiled: std::sync::OnceLock::new(),
            ms,
            secret_group,
            entropy: None,
            keywords: Vec::new(),
            allows: Vec::new(),
        }
    }

    fn regex(&self) -> Option<&Regex> {
        self.compiled
            .get_or_init(|| {
                if self.go_syntax {
                    compile(&self.pattern)
                } else {
                    Regex::new(&self.pattern).ok()
                }
            })
            .as_ref()
    }
}

/// The rules, and the ids of any whose regex the engine could not compile.
struct Set {
    rules: Vec<Rule>,
    global: Option<Allow>,
    #[cfg_attr(not(test), allow(dead_code))]
    skipped: Vec<String>,
}

/// A gitleaks regex in this engine's syntax. gitleaks runs on Go's RE2,
/// where `\w`, `\d`, `\s` and `\b` are ASCII; here they are Unicode
/// unless spelled out, so each is written as its ASCII class. Everything
/// else is the same syntax.
fn ascii(go: &str) -> String {
    let mut out = String::with_capacity(go.len() + 64);
    let mut it = go.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('w') => out.push_str("[0-9A-Za-z_]"),
            Some('d') => out.push_str("[0-9]"),
            Some('s') => out.push_str("[\\t\\n\\f\\r ]"),
            Some('b') => out.push_str("(?-u:\\b)"),
            Some(n) => {
                out.push('\\');
                out.push(n);
            }
            None => out.push('\\'),
        }
    }
    out
}

fn compile(go: &str) -> Option<Regex> {
    Regex::new(&ascii(go)).ok()
}

fn allow(t: &Table) -> Option<Allow> {
    let regexes: Vec<Regex> = get_list(t, "regexes")
        .iter()
        .filter_map(|r| compile(r))
        .collect();
    let stopwords: Vec<String> = get_list(t, "stopwords")
        .iter()
        .map(|w| w.to_lowercase())
        .collect();
    if regexes.is_empty() && stopwords.is_empty() {
        return None;
    }
    let target = match get_str(t, "regexTarget") {
        Some("match") => Target::Match,
        Some("line") => Target::Line,
        _ => Target::Secret,
    };
    Some(Allow {
        target,
        and: get_str(t, "condition") == Some("AND"),
        regexes,
        stopwords,
    })
}

static SET: LazyLock<Set> = LazyLock::new(|| {
    let doc = parse(GITLEAKS_TOML).expect("gitleaks/gitleaks.toml in the TOML subset read here");
    let mut rules = Vec::new();
    let skipped = Vec::new();
    for (r, allows) in &doc.rules {
        let id = get_str(r, "id").unwrap_or("").to_owned();
        // A rule with no regex matches file paths only.
        let Some(pattern) = get_str(r, "regex") else {
            continue;
        };
        let _ = &id;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let group = get_num(r, "secretGroup").map_or(0, |g| g as usize);
        rules.push(Rule {
            entropy: get_num(r, "entropy"),
            keywords: get_list(r, "keywords")
                .iter()
                .map(|k| k.to_lowercase())
                .collect(),
            allows: allows.iter().filter_map(allow).collect(),
            ..Rule::new(pattern, true, false, group)
        });
    }
    Set {
        rules,
        global: allow(&doc.global),
        skipped,
    }
});

/// Microsoft's security-utilities patterns (MIT License; copyright
/// Microsoft Corporation; `security-utilities/LICENSE-MIT`), commit
/// 72d0f960e74c9ac2c5f4e5e802b9f3e292a5b8ab, its `GeneratedRegexPatterns`
/// files of the high- and medium-confidence models and the precisely
/// classified keys, kept byte for byte. Its low-confidence and unclassified
/// files are not used: they match any 32-character hexadecimal or base64
/// string. Each pattern runs only when one of its signatures is in the text.
static MS_FILES: [&str; 3] = [
    include_str!("security-utilities/HighConfidenceSecurityModels.json"),
    include_str!("security-utilities/MediumConfidenceSecurityModels.json"),
    include_str!("security-utilities/PreciselyClassifiedSecurityKeys.json"),
];

static MS: LazyLock<(Vec<Rule>, Vec<String>)> = LazyLock::new(|| {
    let mut rules = Vec::new();
    let skipped = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for file in MS_FILES {
        let doc: serde_json::Value =
            serde_json::from_str(file).expect("security-utilities pattern file");
        for p in doc.as_array().expect("a list of patterns") {
            let id = p["Id"].as_str().unwrap_or("").to_owned();
            let pattern = p["Pattern"].as_str().unwrap_or("");
            if !seen.insert(pattern.to_owned()) {
                continue;
            }
            let _ = &id;
            let keywords = p["Signatures"].as_array().map_or_default(|a| {
                a.iter()
                    .filter_map(|k| k.as_str().map(str::to_lowercase))
                    .collect()
            });
            rules.push(Rule {
                keywords,
                ..Rule::new(pattern, false, true, 0)
            });
        }
    }
    (rules, skipped)
});

/// betterleaks' rule set (MIT License, copyright Zachary Rice;
/// `betterleaks/LICENSE-MIT`), its `config/betterleaks.toml` byte for byte
/// at commit 641211421c9808df44769a74a96f8f854f771a81, for the rules
/// gitleaks' set does not have (an id that, without a `.N` suffix, is not a
/// gitleaks id). A rule's filter is kept when it is an entropy floor
/// (`entropy(finding["secret"]) < N`, `<= N`, with or without
/// `|| tokenRatio(...) >= N`, the token-ratio part not applied); a rule
/// with any other filter is left out, and so is a rule that only marks an
/// identifier for another (`skipReport`).
static BETTERLEAKS_TOML: &str = include_str!("betterleaks/betterleaks.toml");

static BETTERLEAKS: LazyLock<(Vec<Rule>, Vec<String>)> = LazyLock::new(|| {
    let doc =
        parse(BETTERLEAKS_TOML).expect("betterleaks/betterleaks.toml in the TOML subset read here");
    let gitleaks: std::collections::HashSet<&str> = parse(GITLEAKS_TOML)
        .map_or_default(|g| {
            g.rules
                .iter()
                .filter_map(|(r, _)| get_str(r, "id").map(ToOwned::to_owned))
                .collect::<Vec<_>>()
        })
        .leak()
        .iter()
        .map(String::as_str)
        .collect();
    let floor = Regex::new(
        r#"^entropy\(finding\["secret"\]\) (<|<=) ([0-9.]+)(?: \|\| tokenRatio\(finding\["secret"\]\) >= [0-9.]+)?$"#,
    )
    .expect("filter pattern");
    let mut rules = Vec::new();
    let mut skipped = Vec::new();
    for (r, _) in &doc.rules {
        let id = get_str(r, "id").unwrap_or("");
        let base = id
            .rsplit_once('.')
            .filter(|(_, n)| n.parse::<u32>().is_ok())
            .map_or(id, |(b, _)| b);
        if gitleaks.contains(base) || gitleaks.contains(id) {
            continue;
        }
        if get_num(r, "skipReport").is_some_and(|v| v > 0.0) {
            continue;
        }
        let filter = get_str(r, "filter").unwrap_or("").trim();
        let entropy = if filter.is_empty() {
            None
        } else if let Some(c) = floor.captures(filter) {
            c[2].parse::<f64>()
                .ok()
                .map(|n| if &c[1] == "<=" { n + 1e-9 } else { n })
        } else {
            skipped.push(format!("{id}: filter"));
            continue;
        };
        let Some(pattern) = get_str(r, "regex") else {
            skipped.push(format!("{id}: regex"));
            continue;
        };
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let group = get_num(r, "valueGroup").map_or(0, |g| g as usize);
        rules.push(Rule {
            entropy,
            keywords: get_list(r, "keywords")
                .iter()
                .map(|k| k.to_lowercase())
                .collect(),
            ..Rule::new(pattern, true, false, group)
        });
    }
    (rules, skipped)
});

/// Shannon entropy of `s` in bits per byte, as gitleaks computes it.
pub(super) fn entropy(s: &str) -> f64 {
    if s.is_empty() {
        return 0.0;
    }
    let mut counts = [0u32; 256];
    for b in s.bytes() {
        counts[usize::from(b)] += 1;
    }
    #[allow(clippy::cast_precision_loss)]
    let n = s.len() as f64;
    counts
        .iter()
        .filter(|c| **c > 0)
        .map(|c| {
            let p = f64::from(*c) / n;
            -p * p.log2()
        })
        .sum()
}

impl Allow {
    fn allows(&self, secret: &str, whole: &str, line: &str) -> bool {
        let target = match self.target {
            Target::Secret => secret,
            Target::Match => whole,
            Target::Line => line,
        };
        let by_regex = !self.regexes.is_empty() && self.regexes.iter().any(|r| r.is_match(target));
        let lower = secret.to_lowercase();
        let by_word =
            !self.stopwords.is_empty() && self.stopwords.iter().any(|w| lower.contains(w.as_str()));
        if self.and {
            (self.regexes.is_empty() || by_regex) && (self.stopwords.is_empty() || by_word)
        } else {
            by_regex || by_word
        }
    }
}

fn line_of(text: &str, start: usize, end: usize) -> &str {
    let a = text[..start].rfind('\n').map_or(0, |i| i + 1);
    let b = text[end..].find('\n').map_or(text.len(), |i| end + i);
    &text[a..b]
}

/// The byte ranges of every secret the adopted rules find in `text`, each
/// with where its rule's whole match starts.
fn spans(text: &str) -> Vec<(usize, usize, usize)> {
    let set = &*SET;
    let lower = text.to_lowercase();
    let mut out = Vec::new();
    for rule in set
        .rules
        .iter()
        .chain(MS.0.iter())
        .chain(BETTERLEAKS.0.iter())
    {
        if !rule.keywords.is_empty() && !rule.keywords.iter().any(|k| lower.contains(k.as_str())) {
            continue;
        }
        let Some(regex) = rule.regex() else {
            continue;
        };
        // Microsoft's secret is its `refine` group, else the trimmed match.
        let group = if rule.ms {
            regex
                .capture_names()
                .position(|n| n == Some("refine"))
                .unwrap_or(0)
        } else {
            rule.secret_group
        };
        for c in regex.captures_iter(text) {
            let whole = c.get(0).expect("match");
            let (start, end) = if rule.ms && group == 0 {
                let token = |ch: char| ch.is_ascii_alphanumeric() || "+/=_-.~".contains(ch);
                let w = whole.as_str();
                let a = w.len() - w.trim_start_matches(|ch: char| !token(ch)).len();
                let b = w.trim_end_matches(|ch: char| !token(ch)).len();
                (whole.start() + a, whole.start() + b.max(a))
            } else {
                let m = if group > 0 {
                    c.get(group)
                } else {
                    (1..c.len()).find_map(|i| c.get(i).filter(|g| !g.is_empty()))
                }
                .unwrap_or(whole);
                (m.start(), m.end())
            };
            let secret = &text[start..end];
            if secret.is_empty() || rule.entropy.is_some_and(|e| entropy(secret) < e) {
                continue;
            }
            let line = line_of(text, whole.start(), whole.end());
            if rule
                .allows
                .iter()
                .any(|a| a.allows(secret, whole.as_str(), line))
                || set
                    .global
                    .as_ref()
                    .is_some_and(|a| a.allows(secret, whole.as_str(), line))
            {
                continue;
            }
            out.push((start, end, whole.start()));
        }
    }
    out
}

/// `text` with every secret the adopted rules find replaced by `with`,
/// except one `keep` says to keep, given the text its rule matched before
/// it and the secret (references such as `$VAR`, identifying UUIDs).
pub fn withhold(text: &str, with: &str, keep: &dyn Fn(&str, &str) -> bool) -> String {
    // A span that an earlier rule already withheld part of is cut into
    // the parts still visible, each judged on its own, so a second secret
    // in the span is withheld and the marker is left as it is.
    let mut pieces: Vec<(usize, usize, usize)> = Vec::new();
    for (a, b, w) in spans(text) {
        let span = &text[a..b];
        if !span.contains(with) {
            pieces.push((a, b, w));
            continue;
        }
        let mut at = a;
        for part in span.split(with) {
            let lead = part.len() - part.trim_start_matches([':', '@', '/', ' ']).len();
            let body = part.trim_matches([':', '@', '/', ' ']);
            if !body.is_empty() {
                pieces.push((at + lead, at + lead + body.len(), w));
            }
            at += part.len() + with.len();
        }
    }
    let mut spans: Vec<(usize, usize)> = pieces
        .into_iter()
        .filter(|&(a, b, w)| !keep(&text[w..a], &text[a..b]))
        .map(|(a, b, _)| (a, b))
        .collect();
    if spans.is_empty() {
        return text.to_owned();
    }
    spans.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (a, b) in spans {
        match merged.last_mut() {
            Some(last) if a <= last.1 => last.1 = last.1.max(b),
            _ => merged.push((a, b)),
        }
    }
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for (a, b) in merged {
        out.push_str(&text[at..a]);
        out.push_str(with);
        at = b;
    }
    out.push_str(&text[at..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn betterleaks_rules_new_to_gitleaks_are_adopted() {
        let (rules, skipped) = &*BETTERLEAKS;
        println!(
            "betterleaks: {} rules adopted; left out: {skipped:?}",
            rules.len()
        );
        assert!(
            skipped.iter().all(|s| s.ends_with(": filter")),
            "{skipped:?}"
        );
        assert!(rules.len() > 200, "{}", rules.len());
    }

    #[test]
    fn every_security_utilities_pattern_compiles() {
        let bad: Vec<&str> =
            MS.0.iter()
                .filter(|r| r.regex().is_none())
                .map(|r| r.pattern.as_str())
                .collect();
        assert!(
            MS.1.is_empty() && bad.is_empty(),
            "patterns not compiled: {bad:?}"
        );
        assert_eq!(MS.0.len(), 77);
    }

    #[test]
    fn every_adopted_rule_compiles() {
        let bad: Vec<&str> = SET
            .rules
            .iter()
            .chain(BETTERLEAKS.0.iter())
            .filter(|r| r.regex().is_none())
            .map(|r| r.pattern.as_str())
            .collect();
        assert!(
            SET.skipped.is_empty() && bad.is_empty(),
            "rules not compiled: {bad:?}"
        );
        assert_eq!(SET.rules.len(), 221);
    }

    #[test]
    fn the_toml_reader_reads_every_form_the_file_uses() {
        let t = parse(GITLEAKS_TOML).unwrap();
        assert_eq!(t.rules.len(), 222);
        let generic = t
            .rules
            .iter()
            .find(|(r, _)| get_str(r, "id") == Some("generic-api-key"))
            .unwrap();
        assert_eq!(get_num(&generic.0, "entropy"), Some(3.5));
        assert_eq!(get_list(&generic.0, "keywords").len(), 10);
        assert_eq!(generic.1.len(), 4);
        assert!(
            generic
                .1
                .iter()
                .any(|a| get_str(a, "regexTarget") == Some("match"))
        );
        assert!(
            get_str(&generic.0, "regex")
                .unwrap()
                .starts_with("(?i)[\\w.-]{0,50}?")
        );
        assert_ne!(get_list(&t.global, "regexes").len(), 0);
        assert_eq!(t.rules.iter().map(|(_, a)| a.len()).sum::<usize>(), 13);
    }

    #[test]
    fn go_classes_are_ascii() {
        assert_eq!(
            ascii(r"\w+\d\\w[\s.]"),
            r"[0-9A-Za-z_]+[0-9]\\w[[\t\n\f\r ].]"
        );
        assert_eq!(ascii(r"\bx\.y"), r"(?-u:\b)x\.y");
    }

    #[test]
    fn entropy_matches_gitleaks() {
        assert!((entropy("aaaa") - 0.0).abs() < 1e-9);
        assert!((entropy("abcd") - 2.0).abs() < 1e-9);
    }
}
