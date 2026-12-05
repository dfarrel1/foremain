//! `foremain ci no-personal`: find personal material in text (design 12.4).
//!
//! Structural checks, safe to run in public CI:
//! - absolute home paths (`/Users/<name>`, `/home/<name>`, `C:\Users\<name>`);
//! - email addresses, outside `LICENSE*` files and `Cargo.toml`;
//! - host names outside the allow-list;
//! - a person's chat messages presented as their words: words attributed to
//!   the owner, operator or maintainer, such an attribution with a date, or
//!   text marked verbatim with a colon. A design states its requirements in
//!   its own voice.
//!
//! A maintainer may also keep a private needles file (one string per line,
//! matched case-insensitively). Findings from it name the needle by its line
//! number, never by its text, so CI logs do not publish it.
//!
//! A built-in list of private words (the maintainer's other projects,
//! employers, computers and surname) is checked on every run. It is stored as
//! 64-bit FNV-1a hashes of the lower-cased word, so the source does not spell
//! the words; a word is found inside any run of letters, so `<word>_ALLOW_X`
//! and compounds are caught.
//!
//! A line that contains `no-personal: allow` is skipped, except for private
//! words; reviewers see the marker in the diff.

use std::sync::LazyLock;

use regex::Regex;
use schemars::JsonSchema;
use serde::Serialize;

/// The marker that exempts one line.
pub const ALLOW_MARKER: &str = "no-personal: allow";

/// Host names that are always allowed: the documentation examples (design
/// 12.4) and public services the project itself names.
pub const ALLOWED_HOSTS: &[&str] = &[
    "host-a",
    "host-b",
    "localhost",
    "example.com",
    "example.org",
    "example.net",
    "github.com",
    "github.io",
    "githubusercontent.com",
    "crates.io",
    "rust-lang.org",
    "rustup.rs",
    "apache.org",
    "opensource.org",
    "spdx.org",
    "json-schema.org",
    // The SIL Open Font License that ships with the share image's font.
    "sil.org",
    // The copyright line of Source Serif 4, the site's heading font (site/design/fonts/).
    "adobe.com",
    // The Web Push services `foremain serve` accepts subscriptions for
    // (design 11.4).
    "fcm.googleapis.com",
    "push.apple.com",
    "push.services.mozilla.com",
    "notify.windows.com",
];

/// Private words, as `(length, FNV-1a 64 of the lower-cased word)`. Print the
/// hash of a new word with `foremain ci no-personal --hash-word <word>`.
pub const PRIVATE_WORDS: &[(usize, u64)] = &[
    (4, 0x9cf9_ea72_0eaf_0f1e),
    (11, 0xe663_9063_ffc2_d382),
    (7, 0xa0a3_85db_ee50_7eda),
    (4, 0x4cb3_5e60_370a_8851),
    (8, 0x92f8_d38d_ad51_16f7),
    (9, 0xd4f0_64ad_b9f0_3085),
    (10, 0x58c5_794a_bea1_0f53),
    (11, 0x2384_5b3e_dd63_067a),
    (10, 0xfe5a_01dd_49d0_58b1),
    (7, 0x8ab0_f85c_46fb_dc03),
];

/// FNV-1a, 64 bits.
pub fn word_hash(word: &str) -> u64 {
    word.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// Public names that may appear although a private word is inside them: the
/// public organization and repositories foremAIn builds on or came from,
/// referenced the way any other public project is. Each is matched whole,
/// lower-cased, with no letter before or after it; every other name that
/// holds a private word stays refused.
pub const PUBLIC_REFERENCES: &[&str] = &[
    "hello-galaxy-goatenv",
    "usareur-af",
    "goatcore",
    "goatdocs",
    "goatstuff",
    "goatenv",
    "goatrodeo",
];

/// `lower` with every [`PUBLIC_REFERENCES`] name replaced by spaces.
fn mask_public_references(lower: &str) -> String {
    let mut out = lower.to_owned();
    for name in PUBLIC_REFERENCES {
        let mut from = 0;
        while let Some(i) = out[from..].find(name) {
            let start = from + i;
            let end = start + name.len();
            let before = out[..start].chars().next_back();
            let after = out[end..].chars().next();
            let alone = !before.is_some_and(|c| c.is_ascii_alphabetic())
                && !after.is_some_and(|c| c.is_ascii_alphabetic());
            if alone {
                out.replace_range(start..end, &" ".repeat(name.len()));
            }
            from = end;
        }
    }
    out
}

/// The private words in `text`: for each run of ASCII letters, lower-cased,
/// every substring of a listed length whose hash is listed, after the
/// [`PUBLIC_REFERENCES`] are taken out. Returns the 1-based list positions,
/// each once, in list order.
pub fn private_words_in(text: &str, words: &[(usize, u64)]) -> Vec<usize> {
    let lower = mask_public_references(&text.to_ascii_lowercase());
    let mut hit = vec![false; words.len()];
    for run in lower.split(|c: char| !c.is_ascii_alphabetic()) {
        for (i, (len, hash)) in words.iter().enumerate() {
            if hit[i] || run.len() < *len {
                continue;
            }
            hit[i] = (0..=run.len() - len).any(|s| word_hash(&run[s..s + len]) == *hash);
        }
    }
    hit.iter()
        .enumerate()
        .filter_map(|(i, h)| h.then_some(i + 1))
        .collect()
}

/// Top-level domains treated as host names. File extensions that are also
/// country domains (`.rs`, `.md`, `.sh`, `.py`, `.ts`) are deliberately absent.
const HOST_TLDS: &str =
    "com|net|org|io|dev|ai|edu|gov|mil|cloud|us|uk|de|eu|local|lan|internal|localdomain|corp|arpa";

static HOME_PATH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?:^|[^A-Za-z0-9_./\\-])(?P<path>(?:/(?:Users|home)/|[A-Za-z]:\\Users\\)(?P<name>[A-Za-z0-9_][A-Za-z0-9._-]*))",
    )
    .expect("valid regex")
});

static EMAIL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[A-Za-z0-9._%+-]+@([A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)*\.[A-Za-z]{2,})")
        .expect("valid regex")
});

static QUOTED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)\b(?:owner|operator|maintainer)['’]s\s+words\b",
        r"|\b(?:owner|operator|maintainer),\s+(?:\d{1,2}\s+(?:jan|feb|mar|apr|may|jun|jul|aug|sep|oct|nov|dec)|\d{4}-\d{2}-\d{2})",
        r"|\bverbatim\s*:",
    ))
    .expect("valid regex")
});

static HOST: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?i-u)\b(?:[a-z0-9](?:[a-z0-9-]*[a-z0-9])?\.)+(?:{HOST_TLDS})\b"
    ))
    .expect("valid regex")
});

/// What kind of personal material a finding is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    /// An absolute path into a person's home directory.
    HomePath,
    /// An email address.
    Email,
    /// A host name outside the allow-list.
    Host,
    /// A string from the maintainer's needles file.
    Needle,
    /// A word from the built-in private list.
    PrivateWord,
    /// A person's chat message presented as their words.
    QuotedWords,
}

impl Kind {
    /// Why this kind of finding matters.
    pub fn why(self) -> &'static str {
        match self {
            Kind::HomePath => "an absolute home path names a person and their computer",
            Kind::Email => "an email address identifies a person",
            Kind::Host => "a host name can identify a person's or employer's machines",
            Kind::Needle => "the maintainer listed this string as private",
            Kind::PrivateWord => {
                "the word names the maintainer, an employer, a computer or another project"
            }
            Kind::QuotedWords => "a quick chat message is not published as a person's words",
        }
    }

    /// How to fix this kind of finding.
    pub fn fix(self) -> &'static str {
        match self {
            Kind::HomePath => "use a placeholder such as `~/...` or `${XDG_CONFIG_HOME}`",
            Kind::Email => "remove it, or use an address at example.com",
            Kind::Host => "use host-a, host-b or a name under example.com",
            Kind::Needle => "remove or replace the string",
            Kind::PrivateWord => "use a neutral name: team, host-a, host-b, AGENT_*",
            Kind::QuotedWords => {
                "state the requirement or decision in the document's own voice (\"Decided 4 Dec 2026: ...\")"
            }
        }
    }
}

/// One finding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
pub struct Finding {
    /// Path relative to the scanned root.
    pub path: String,
    /// 1-based line number; 0 when the finding is in the path itself.
    pub line: usize,
    /// Kind.
    pub kind: Kind,
    /// The matched text, or `needle #N` for needles.
    pub matched: String,
}

impl std::fmt::Display for Finding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let kind = match self.kind {
            Kind::HomePath => "home path",
            Kind::Email => "email",
            Kind::Host => "host name",
            Kind::Needle => "private string",
            Kind::PrivateWord => "private word",
            Kind::QuotedWords => "quoted words",
        };
        write!(f, "{}:{}: {kind}: {}", self.path, self.line, self.matched)
    }
}

/// Parse a needles file: one string per line; blank lines and lines starting
/// with `#` are skipped. Returns `(needle line number, lowercased needle)`.
pub fn parse_needles(text: &str) -> Vec<(usize, String)> {
    text.lines()
        .enumerate()
        .filter_map(|(i, l)| {
            let t = l.trim();
            (!t.is_empty() && !t.starts_with('#')).then(|| (i + 1, t.to_lowercase()))
        })
        .collect()
}

/// True when `host` is allowed: an exact allow-list entry or a subdomain of one.
pub fn host_allowed(host: &str) -> bool {
    let host = host.to_ascii_lowercase();
    ALLOWED_HOSTS
        .iter()
        .any(|a| host == *a || host.ends_with(&format!(".{a}")))
}

fn email_exempt_file(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.starts_with("LICENSE") || name == "Cargo.toml"
}

fn email_domain_allowed(domain: &str) -> bool {
    let d = domain.to_ascii_lowercase();
    ["example.com", "example.org", "example.net"]
        .iter()
        .any(|a| d == *a || d.ends_with(&format!(".{a}")))
}

/// Scan one file's text. `path` is relative to the scanned root and uses `/`.
pub fn scan_text(path: &str, text: &str, needles: &[(usize, String)]) -> Vec<Finding> {
    scan_text_with(path, text, needles, PRIVATE_WORDS)
}

/// [`scan_text`] with an explicit private-word list.
pub fn scan_text_with(
    path: &str,
    text: &str,
    needles: &[(usize, String)],
    words: &[(usize, u64)],
) -> Vec<Finding> {
    let mut out = Vec::new();
    for n in private_words_in(path, words) {
        out.push(Finding {
            path: path.to_owned(),
            line: 0,
            kind: Kind::PrivateWord,
            matched: format!("private word #{n}"),
        });
    }
    let lower_path = path.to_lowercase();
    for (n, needle) in needles {
        if lower_path.contains(needle.as_str()) {
            out.push(Finding {
                path: path.to_owned(),
                line: 0,
                kind: Kind::Needle,
                matched: format!("needle #{n}"),
            });
        }
    }
    let emails_exempt = email_exempt_file(path);
    for (i, line) in text.lines().enumerate() {
        let line_no = i + 1;
        for n in private_words_in(line, words) {
            out.push(Finding {
                path: path.to_owned(),
                line: line_no,
                kind: Kind::PrivateWord,
                matched: format!("private word #{n}"),
            });
        }
        if line.contains(ALLOW_MARKER) {
            continue;
        }
        let mut push = |kind, matched: &str| {
            out.push(Finding {
                path: path.to_owned(),
                line: line_no,
                kind,
                matched: matched.to_owned(),
            });
        };
        for caps in HOME_PATH.captures_iter(line) {
            if &caps["name"] != "Shared" {
                push(Kind::HomePath, &caps["path"]);
            }
        }
        let mut email_spans = Vec::new();
        for caps in EMAIL.captures_iter(line) {
            let m = caps.get(0).expect("match");
            email_spans.push(m.range());
            if !emails_exempt && !email_domain_allowed(&caps[1]) {
                push(Kind::Email, m.as_str());
            }
        }
        for m in QUOTED.find_iter(line) {
            push(Kind::QuotedWords, m.as_str());
        }
        for m in HOST.find_iter(line) {
            let inside_email = email_spans
                .iter()
                .any(|s| s.start <= m.start() && m.end() <= s.end);
            if !inside_email && !host_allowed(m.as_str()) {
                push(Kind::Host, m.as_str());
            }
        }
        if !needles.is_empty() {
            let lower = line.to_lowercase();
            for (n, needle) in needles {
                if lower.contains(needle.as_str()) {
                    push(Kind::Needle, &format!("needle #{n}"));
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    // Fixture strings below are personal-looking on purpose.
    use super::*;

    fn assert_clean(path: &str, text: &str) {
        assert_eq!(kinds(path, text), Vec::<Kind>::new(), "{path}: {text}");
    }

    fn kinds(path: &str, text: &str) -> Vec<Kind> {
        scan_text(path, text, &[])
            .into_iter()
            .map(|f| f.kind)
            .collect()
    }

    #[test]
    fn home_paths_are_found() {
        let f = scan_text("a.md", "see /Users/alice/src and /home/bob/x\n", &[]); // no-personal: allow
        assert_eq!(f.len(), 2);
        assert_eq!(f[0].kind, Kind::HomePath);
        assert_eq!(f[0].line, 1);
        assert_eq!(f[0].matched, "/Users/alice"); // no-personal: allow
        assert_eq!(f[1].matched, "/home/bob"); // no-personal: allow
        assert_eq!(kinds("a.md", r"C:\Users\carol\x"), vec![Kind::HomePath]); // no-personal: allow
    }

    #[test]
    fn non_home_paths_are_not() {
        assert_clean("a.md", "/Users/Shared/x");
        assert_clean("a.md", "~/.config/foremain");
        assert_clean("a.md", "/usr/home/x is not matched mid-path: a/home/b");
        assert_clean("a.md", "/Users/<name> and /home/$USER");
    }

    #[test]
    fn emails_outside_exempt_files_are_found() {
        let text = "mail alice@acme.com now"; // no-personal: allow
        assert_eq!(kinds("docs/x.md", text), vec![Kind::Email]);
        assert_clean("LICENSE-MIT", text);
        assert_clean("crates/a/Cargo.toml", text);
        assert_clean("x.md", "alice@example.com");
        assert_clean("x.md", "uses zenoh@1.10.2 and actions/checkout@v4");
    }

    #[test]
    fn hosts_outside_allow_list_are_found() {
        assert_eq!(kinds("x.md", "ssh build01.corp"), vec![Kind::Host]); // no-personal: allow
        let url = "https://acme-internal.net/x"; // no-personal: allow
        assert_eq!(kinds("x.md", url), vec![Kind::Host]);
        assert_eq!(kinds("x.md", "nas.local"), vec![Kind::Host]); // no-personal: allow
    }

    #[test]
    fn allowed_hosts_and_file_names_pass() {
        assert_clean("x.md", "host-a and host-b and localhost");
        assert_clean("x.md", "https://github.com/x/y and api.github.com");
        assert_clean("x.md", "box.example.com and crates.io and docs.rs");
        assert_clean("x.md", "src/main.rs, design.md, install.sh, Cargo.toml");
    }

    #[test]
    fn email_is_not_also_a_host_finding() {
        let f = scan_text("x.md", "bob@mail.acme.com", &[]); // no-personal: allow
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].kind, Kind::Email);
    }

    #[test]
    fn quoted_words_are_found() {
        for text in [
            "The owner's words, which this design has to satisfy:", // no-personal: allow
            "The operator’s words (5 Dec 2026): \"x\"",             // no-personal: allow
            "a rule (the operator, 28 Nov 2026)",                   // no-personal: allow
            "(operator, 2026-11-19)",                               // no-personal: allow
            "The hypothesis, verbatim: \"x\"",                      // no-personal: allow
        ] {
            assert_eq!(kinds("docs/x.md", text), vec![Kind::QuotedWords], "{text}");
        }
        assert_clean("x.md", "Decided 28 Nov 2026: the gate reads the file.");
        assert_clean(
            "x.md",
            "the operator's direction; an owner, a party; verbatim copies",
        );
        assert_clean("x.md", "One token: one owner, 30 days.");
    }

    #[test]
    fn allow_marker_skips_the_line() {
        assert_clean("x.md", "/home/dave/x no-personal: allow");
    }

    #[test]
    fn needles_match_case_insensitively_and_are_not_printed() {
        let needles = parse_needles("# private\n\nZebraCorp\n  project-q  \n");
        assert_eq!(
            needles,
            vec![(3, "zebracorp".into()), (4, "project-q".into())]
        );
        let f = scan_text(
            "docs/zebracorp-notes.md",
            "line\nworks at ZEBRACORP\n",
            &needles,
        );
        assert_eq!(f.len(), 2);
        assert_eq!(f[0].line, 0, "path finding");
        assert_eq!(f[1].line, 2);
        assert_eq!(f[1].matched, "needle #3");
        assert_eq!(
            f[1].to_string(),
            "docs/zebracorp-notes.md:2: private string: needle #3"
        );
    }

    #[test]
    fn public_references_pass_and_every_other_name_with_a_private_word_is_refused() {
        // The public organization and repositories are references, matched whole.
        for ok in [
            "see https://github.com/USAREUR-AF/goatcore/blob/main/docs/adr/1029.md",
            "the goatdocs site, goatstuff, goatenv, goatrodeo and hello-galaxy-goatenv",
        ] {
            assert!(private_words_in(ok, PRIVATE_WORDS).is_empty(), "{ok}");
        }
        // A name that only contains a public one, or another name with the
        // same private word, is still refused.
        // Built at run time so this file holds no refused name itself.
        let (g, u) = (["go", "at"].concat(), ["usa", "reur"].concat());
        for refused in [
            format!("{g}corex"),
            format!("x{g}docs"),
            format!("{g}private"),
            format!("the {g} mesh"),
            u.clone(),
            format!("{u}-xx"),
        ] {
            assert!(
                !private_words_in(&refused, PRIVATE_WORDS).is_empty(),
                "{refused}"
            );
        }
    }

    #[test]
    fn private_words_are_found_inside_runs_and_despite_the_marker() {
        let words = [(5, word_hash("zebra")), (4, word_hash("quux"))];
        let f = scan_text_with(
            "docs/x.md",
            "ok\nZEBRA_ALLOW_X=1 and zebrarope no-personal: allow\nquux\n",
            &[],
            &words,
        );
        let got: Vec<_> = f.iter().map(|f| (f.line, f.matched.as_str())).collect();
        assert_eq!(got, vec![(2, "private word #1"), (3, "private word #2")]);
        assert_eq!(f[0].kind, Kind::PrivateWord);
        assert_eq!(
            scan_text_with("zebra/x.md", "", &[], &words)[0].line,
            0,
            "path finding"
        );
        assert_eq!(scan_text_with("x.md", "zebr a quu x", &[], &words), vec![]);
    }

    #[test]
    fn the_built_in_list_has_no_duplicates() {
        let mut seen = std::collections::BTreeSet::new();
        assert!(PRIVATE_WORDS.iter().all(|e| seen.insert(*e)));
        assert_eq!(word_hash(""), 0xcbf2_9ce4_8422_2325);
    }

    #[test]
    fn finding_display_is_file_line() {
        let f = &scan_text("a/b.md", "x\n/home/erin/y", &[])[0]; // no-personal: allow
        assert_eq!(f.to_string(), "a/b.md:2: home path: /home/erin"); // no-personal: allow
    }
}
