//! The advisory prose scan behind `foremain prose scan` and the `unschmuckify`
//! skill: phrases from the skill's word list, acronyms a text never spells out,
//! and short codes (`a5`, `F-199`) a reader may not know.
//!
//! The word lists are the skill's own files, compiled in, so the skill and the
//! command never disagree. Pure: text in, findings out.

use std::collections::{BTreeMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;

const WORDS_TSV: &str = include_str!("../../../skills/unschmuckify/references/words.tsv");
const KNOWN_TSV: &str = include_str!("../../../skills/unschmuckify/references/known-terms.tsv");

/// One phrase of the word list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Phrase {
    /// Lowercase phrase, without the trailing `*`.
    pub phrase: String,
    /// A trailing `*` in the list: any word ending matches.
    pub prefix: bool,
    /// The plain replacement.
    pub plain: String,
    /// The class (idiom, care, clever, closing, filler, hedge, shorthand, slop).
    pub class: String,
}

/// One finding: the 1-based line and the message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    /// 1-based line number.
    pub line: usize,
    /// What to look at.
    pub message: String,
}

/// The compiled-in word list.
pub fn phrases() -> &'static [Phrase] {
    static P: LazyLock<Vec<Phrase>> = LazyLock::new(|| parse_words(WORDS_TSV));
    &P
}

fn known() -> &'static HashSet<String> {
    static K: LazyLock<HashSet<String>> = LazyLock::new(|| {
        KNOWN_TSV
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .map(str::to_owned)
            .collect()
    });
    &K
}

/// Parse a word list: `phrase<TAB>plain<TAB>class`, `#` comments.
pub fn parse_words(tsv: &str) -> Vec<Phrase> {
    tsv.lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .filter_map(|l| {
            let mut it = l.split('\t');
            let (p, plain, class) = (it.next()?, it.next()?, it.next()?);
            let p = p.to_lowercase();
            let prefix = p.ends_with('*');
            Some(Phrase {
                phrase: p.trim_end_matches('*').to_owned(),
                prefix,
                plain: plain.to_owned(),
                class: class.trim_end().to_owned(),
            })
        })
        .collect()
}

static LIST_MARK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^([-*+>]|\d+\.)\s+").unwrap());
static EMPH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\*\*|^_").unwrap());
static INLINE_CODE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"`[^`]*`").unwrap());
static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^>]*>").unwrap());
static TOKEN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[A-Za-z0-9][A-Za-z0-9-]*[A-Za-z0-9]|[A-Za-z0-9]").unwrap());
static CODE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z]{1,2}-?[0-9]{1,4}$").unwrap());
static DEF_PAREN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\(([A-Z][A-Z0-9]{1,5})s?\)").unwrap());
static DEF_BEFORE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b([A-Z][A-Z0-9]{1,5})s? \(").unwrap());

/// Lines of prose: code fences, inline code, tags and `Bad:` example lines removed.
fn prose_lines(text: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    let mut fence: Option<&str> = None;
    for (i, raw) in text.lines().enumerate() {
        let s = raw.trim();
        let marker = s.get(..3).unwrap_or("");
        if marker == "```" || marker == "~~~" {
            match fence {
                None => fence = Some(if marker == "```" { "```" } else { "~~~" }),
                Some(f) if f == marker => fence = None,
                Some(_) => {}
            }
            continue;
        }
        if fence.is_some() {
            continue;
        }
        let body = LIST_MARK.replace(s, "");
        let body = EMPH.replace(&body, "");
        if body.starts_with("Bad:") {
            continue;
        }
        let line = INLINE_CODE.replace_all(raw, " ");
        let line = TAG.replace_all(&line, " ");
        out.push((i + 1, line.into_owned()));
    }
    out
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Phrase hits in one line: (class, matched text, plain replacement).
fn phrase_hits<'a>(line: &str, words: &'a [Phrase]) -> Vec<(&'a str, String, &'a str)> {
    // Lowercase per char so byte offsets line up with `line` for ASCII; for
    // non-ASCII text whose lowercase changes length, fall back to the lowercase.
    let low = line.to_lowercase();
    let same_len = low.len() == line.len();
    let mut hits = Vec::new();
    for w in words {
        let mut start = 0;
        while let Some(off) = low[start..].find(&w.phrase) {
            let i = start + off;
            start = i + w.phrase.len().max(1);
            if low[..i].chars().next_back().is_some_and(is_word_char) {
                continue;
            }
            let mut j = i + w.phrase.len();
            let next = low[j..].chars().next();
            if !w.prefix && next.is_some_and(is_word_char) {
                continue;
            }
            if w.prefix {
                for c in low[j..].chars() {
                    if !is_word_char(c) {
                        break;
                    }
                    j += c.len_utf8();
                }
            }
            let shown = if same_len { &line[i..j] } else { &low[i..j] };
            hits.push((w.class.as_str(), shown.to_owned(), w.plain.as_str()));
        }
    }
    hits
}

fn is_acronym(t: &str) -> bool {
    let n = t.chars().count();
    if !(2..=6).contains(&n) || !t.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
        return false;
    }
    if !t
        .chars()
        .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
    {
        return false;
    }
    t.chars().filter(char::is_ascii_uppercase).count() >= 2
}

fn is_code(t: &str) -> bool {
    if !CODE.is_match(t) {
        return false;
    }
    let mut cs = t.chars();
    let first = cs.next().unwrap_or(' ');
    let rest = cs.as_str();
    // A version such as v2 is not a code.
    !((first == 'v' || first == 'V')
        && !rest.is_empty()
        && rest.chars().all(|c| c.is_ascii_digit()))
}

/// Scan a text. Findings are sorted by line; phrase hits in list order within a line.
pub fn scan(text: &str) -> Vec<Finding> {
    scan_with(text, phrases(), known())
}

/// Scan with an explicit word list and known-term set.
pub fn scan_with<S: std::hash::BuildHasher>(
    text: &str,
    words: &[Phrase],
    known: &HashSet<String, S>,
) -> Vec<Finding> {
    let mut findings: Vec<Finding> = Vec::new();
    let mut acronyms: BTreeMap<String, (usize, usize, usize)> = BTreeMap::new();
    let mut codes: BTreeMap<String, (usize, usize, usize)> = BTreeMap::new();
    let mut defined: HashSet<String> = HashSet::new();
    let mut order = 0usize;
    for (n, line) in prose_lines(text) {
        for (class, m, plain) in phrase_hits(&line, words) {
            findings.push(Finding {
                line: n,
                message: format!("[{class}] \"{m}\" -> {plain}"),
            });
        }
        for c in DEF_PAREN.captures_iter(&line) {
            defined.insert(c[1].to_owned());
        }
        for c in DEF_BEFORE.captures_iter(&line) {
            defined.insert(c[1].to_owned());
        }
        for tok in TOKEN.find_iter(&line).map(|m| m.as_str()) {
            if is_code(tok) && !known.contains(tok) {
                order += 1;
                let e = codes.entry(tok.to_owned()).or_insert((n, 0, order));
                e.1 += 1;
                continue;
            }
            for part in tok.split('-') {
                if is_acronym(part) && !known.contains(part) {
                    order += 1;
                    let e = acronyms.entry(part.to_owned()).or_insert((n, 0, order));
                    e.1 += 1;
                }
            }
        }
    }
    let mut once: Vec<(usize, usize, String)> = Vec::new();
    for (tok, (first, count, ord)) in &acronyms {
        if !defined.contains(tok) && !defined.contains(tok.trim_end_matches('s')) {
            once.push((
                *first,
                *ord,
                format!("[undefined] \"{tok}\" used {count}x, never spelled out"),
            ));
        }
    }
    for (tok, (first, count, ord)) in &codes {
        once.push((
            *first,
            *ord,
            format!("[code] \"{tok}\" used {count}x: does the reader know what it names?"),
        ));
    }
    once.sort();
    findings.extend(
        once.into_iter()
            .map(|(line, _, message)| Finding { line, message }),
    );
    findings.sort_by_key(|f| f.line);
    findings
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn word_list_parses_and_is_not_empty() {
        let p = phrases();
        assert!(p.len() > 100);
        assert!(p.iter().any(|w| w.phrase == "assay" && w.prefix));
        assert!(p.iter().all(|w| !w.class.is_empty()));
    }

    #[test]
    fn flags_phrases_codes_and_undefined_acronyms() {
        let text = "To be clear, this is a footgun.\n\
                    The lane moved; see a5. MTTR improved.\n\
                    We use Time To Recovery (TTR) and the API.\n\
                    Sanity-checked the assays. Utilizing v2 and F-199.\n";
        let msgs: Vec<String> = scan(text)
            .into_iter()
            .map(|f| format!("{}: {}", f.line, f.message))
            .collect();
        let joined = msgs.join("\n");
        assert!(joined.contains("1: [idiom] \"footgun\""), "{joined}");
        assert!(joined.contains("1: [care] \"To be clear\""), "{joined}");
        assert!(joined.contains("2: [shorthand] \"The lane\""), "{joined}");
        assert!(joined.contains("2: [undefined] \"MTTR\""), "{joined}");
        assert!(joined.contains("2: [code] \"a5\""), "{joined}");
        assert!(joined.contains("4: [idiom] \"assays\""), "{joined}");
        assert!(joined.contains("4: [idiom] \"Sanity-checked\""), "{joined}");
        assert!(joined.contains("4: [code] \"F-199\""), "{joined}");
        assert!(
            !joined.contains("\"TTR\""),
            "defined acronym flagged: {joined}"
        );
        assert!(!joined.contains("\"API\""), "known term flagged: {joined}");
        assert!(!joined.contains("\"v2\""), "version flagged: {joined}");
    }

    #[test]
    fn skips_code_and_examples() {
        let text = "- Bad: honestly this is load-bearing\n\
                    `footgun` in code.\n\
                    ```\nfootgun\n```\n\
                    <code>x</code> plain text\n";
        assert!(scan(text).is_empty(), "{:?}", scan(text));
    }

    #[test]
    fn word_boundaries_hold() {
        // "smelly" is not "smell"; "punted" matches its own entry, "puntastic" nothing.
        let msgs: Vec<String> = scan("smelly puntastic\n")
            .into_iter()
            .map(|f| f.message)
            .collect();
        assert!(msgs.is_empty(), "{msgs:?}");
    }

    #[test]
    fn non_ascii_text_does_not_panic() {
        let _ = scan("İstanbul footgun ÄÖÜ blast radius\n");
    }

    #[test]
    fn the_skill_passes_its_own_scan() {
        for (name, text) in [
            (
                "SKILL.md",
                include_str!("../../../skills/unschmuckify/SKILL.md"),
            ),
            (
                "chat.md",
                include_str!("../../../skills/unschmuckify/references/chat.md"),
            ),
            (
                "writing.md",
                include_str!("../../../skills/unschmuckify/references/writing.md"),
            ),
            (
                "documents.md",
                include_str!("../../../skills/unschmuckify/references/documents.md"),
            ),
            (
                "messages.md",
                include_str!("../../../skills/unschmuckify/references/messages.md"),
            ),
            (
                "commits-and-prs.md",
                include_str!("../../../skills/unschmuckify/references/commits-and-prs.md"),
            ),
            (
                "code.md",
                include_str!("../../../skills/unschmuckify/references/code.md"),
            ),
            (
                "illustrations.md",
                include_str!("../../../skills/unschmuckify/references/illustrations.md"),
            ),
            (
                "data.md",
                include_str!("../../../skills/unschmuckify/references/data.md"),
            ),
            (
                "ui.md",
                include_str!("../../../skills/unschmuckify/references/ui.md"),
            ),
            (
                "terminal.md",
                include_str!("../../../skills/unschmuckify/references/terminal.md"),
            ),
            (
                "briefs.md",
                include_str!("../../../skills/unschmuckify/references/briefs.md"),
            ),
            (
                "sound.md",
                include_str!("../../../skills/unschmuckify/references/sound.md"),
            ),
        ] {
            let f = scan(text);
            assert!(f.is_empty(), "{name}: {f:?}");
        }
    }
}
