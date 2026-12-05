//! Redaction of credentials and personal data (design 14.3 `redact`, 39.4).
//!
//! [`secrets`] withholds credentials: private-key blocks, JWTs, passwords in
//! URLs, `Authorization` values, tokens with a known shape, values assigned
//! to credential-named keys and options, and long high-entropy strings.
//! [`text`] does that and also withholds personal data: email addresses and
//! the user name in home-directory paths. Both keep the text's layout
//! (spacing, lines, JSON quoting); neither shortens it.
//!
//! A value that is a reference to a secret (`op://`, `bao://`, `bw://`,
//! `vault://`, a `$VARIABLE`, a file path) is kept: it is not the secret.
//!
//! [`corpus`] is the measurement corpus; the test
//! `crates/foremain-core/tests/redaction_corpus.rs` requires zero misses and
//! zero changed benign texts.

pub mod corpus;

use std::sync::LazyLock;

use regex::{Captures, Regex};
use serde_json::Value;

/// What a withheld value is replaced with.
pub const WITHHELD: &str = "[withheld]";

/// What a withheld private-key block is replaced with.
pub const WITHHELD_KEY: &str = "[withheld: private key]";

/// What a withheld email address is replaced with.
pub const WITHHELD_EMAIL: &str = "[email]";

fn re(s: &str) -> Regex {
    Regex::new(s).expect("valid regex")
}

static PRIVATE_KEY: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?s)-----BEGIN [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----.*?(?:-----END [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----|\z)",
    )
});

static JWT: LazyLock<Regex> =
    LazyLock::new(|| re(r"\beyJ[A-Za-z0-9_-]{5,}\.eyJ[A-Za-z0-9_-]{5,}\.[A-Za-z0-9_-]{10,}"));

static URL_PASSWORD: LazyLock<Regex> =
    LazyLock::new(|| re(r#"(?i)\b([a-z][a-z0-9+.-]*://[^\s/:@'"]*):([^\s/@'"]+)@"#));

static AUTHORIZATION: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r#"(?i)(\bauthorization["']?\s*[:=]\s*["']?(?:(?:bearer|basic|token|digest)\s+)?|\bbearer\s+)([^\s"',;]{8,})"#,
    )
});

/// Tokens whose shape alone says what they are.
static KNOWN_TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    re(concat!(
        r"\b(?:AKIA|ASIA|AGPA|AIDA|AROA|ANPA|ANVA|AIPA|ABIA|ACCA)[A-Z0-9]{16}\b",
        r"|\bgh[pousr]_[A-Za-z0-9]{30,}",
        r"|\bgithub_pat_[A-Za-z0-9_]{30,}",
        r"|\bglpat-[A-Za-z0-9_-]{20,}",
        r"|\bxox[abposre]-[A-Za-z0-9-]{10,}",
        r"|https://hooks\.slack\.com/services/[A-Za-z0-9/_-]+",
        r"|\bsk-[A-Za-z0-9_-]{20,}",
        r"|\bAIza[0-9A-Za-z_-]{30,}",
        r"|\b[rs]k_(?:live|test)_[0-9A-Za-z]{16,}",
        r"|\bnpm_[A-Za-z0-9]{30,}",
        r"|\bhf_[A-Za-z0-9]{30,}",
        r"|\bops_[A-Za-z0-9_-]{20,}",
        r"|\bya29\.[0-9A-Za-z_-]{20,}",
        r"|\bpypi-[A-Za-z0-9_-]{40,}",
    ))
});

/// Parts of a key or option name that say its value is a credential.
const SECRET_NAME: &str = r"(?:token|secret|passwd|password|passphrase|api[_-]?key|apikey|private[_-]?key|access[_-]?key|accountkey|session[_-]?key|signing[_-]?key)";

/// `name=value` with a credential-named key (also `"name" = "value"`).
static ASSIGN: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r#"(?i)([A-Za-z0-9_.-]*{SECRET_NAME}[A-Za-z0-9_.-]*["']?\s*=\s*["']?)([^\s"',;&]+)"#
    ))
});

/// `"name": "value"` (JSON) or `name: value` at the start of a line (YAML).
static COLON: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r#"(?im)((?:^[ \t]*-?[ \t]*|["'])[A-Za-z0-9_.-]*{SECRET_NAME}[A-Za-z0-9_.-]*["']?[ \t]*:[ \t]*["']?)([^\s"',;}}]+)"#
    ))
});

/// `--password value`: an option naming a credential, then its value.
static FLAG: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r"(?i)(--[a-z0-9-]*{SECRET_NAME}[a-z0-9-]*[ \t]+)([^\s-][^\s]*)"
    ))
});

/// Candidates for the high-entropy rule.
static LONG_TOKEN: LazyLock<Regex> = LazyLock::new(|| re(r"[A-Za-z0-9+/_-]{32,}={0,2}"));

static EMAIL: LazyLock<Regex> =
    LazyLock::new(|| re(r"[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)*\.[A-Za-z]{2,}"));

/// A home directory and the user name in it. The character before it may
/// not continue a path, except the `//` of a URL (`file:///Users/...`).
static HOME_PATH: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(^|[^A-Za-z0-9_./\\-]|//)((?:/(?:Users|home)/|[A-Za-z]:[\\/]Users[\\/])([A-Za-z0-9_][A-Za-z0-9._-]*))",
    )
});

/// A value that points at a secret rather than being one.
fn is_reference(v: &str) -> bool {
    let v = v.trim_matches(|c| c == '"' || c == '\'');
    v.is_empty()
        || [
            "op://",
            "bao://",
            "bw://",
            "vault://",
            "vault:",
            "keychain:",
            "$",
            "<",
            "/",
            "~",
            "./",
            "***",
        ]
        .iter()
        .any(|p| v.starts_with(p))
        || v.starts_with(WITHHELD)
        || v.starts_with('[')
}

/// A value that is a number, boolean or null: a count named `tokens`, not a
/// credential.
fn is_scalar(v: &str) -> bool {
    v.parse::<f64>().is_ok() || matches!(v, "true" | "false" | "null" | "~")
}

fn keep_or_withhold(c: &Captures<'_>) -> String {
    let v = &c[2];
    if is_reference(v) || is_scalar(v) {
        c[0].to_owned()
    } else {
        format!("{}{WITHHELD}", &c[1])
    }
}

/// Shannon entropy in bits per character.
fn entropy(s: &str) -> f64 {
    let mut counts = [0u32; 128];
    let mut n = 0u32;
    for b in s.bytes() {
        if let Some(c) = counts.get_mut(usize::from(b)) {
            *c += 1;
            n += 1;
        }
    }
    if n == 0 {
        return 0.0;
    }
    let n = f64::from(n);
    counts
        .iter()
        .filter(|&&c| c > 0)
        .map(|&c| {
            let p = f64::from(c) / n;
            -p * p.log2()
        })
        .sum()
}

/// A random-looking credential with no known shape: 32 or more characters
/// of the base64 alphabets, with upper case, lower case and digits mixed,
/// and close to random in its character distribution.
fn looks_random(s: &str) -> bool {
    let upper = s.bytes().filter(u8::is_ascii_uppercase).count();
    let lower = s.bytes().filter(u8::is_ascii_lowercase).count();
    let digit = s.bytes().filter(u8::is_ascii_digit).count();
    upper >= 2 && lower >= 2 && digit >= 2 && entropy(s) >= 4.3
}

/// Withhold credentials in `input`, keeping its layout.
pub fn secrets(input: &str) -> String {
    let s = PRIVATE_KEY.replace_all(input, WITHHELD_KEY);
    let s = JWT.replace_all(&s, WITHHELD);
    let s = URL_PASSWORD.replace_all(&s, format!("${{1}}:{WITHHELD}@").as_str());
    let s = AUTHORIZATION.replace_all(&s, format!("${{1}}{WITHHELD}").as_str());
    let s = KNOWN_TOKEN.replace_all(&s, WITHHELD);
    let s = ASSIGN.replace_all(&s, keep_or_withhold);
    let s = COLON.replace_all(&s, keep_or_withhold);
    let s = FLAG.replace_all(&s, keep_or_withhold);
    let s = LONG_TOKEN.replace_all(&s, |c: &Captures<'_>| {
        if looks_random(&c[0]) {
            WITHHELD.to_owned()
        } else {
            c[0].to_owned()
        }
    });
    s.into_owned()
}

/// Withhold personal data in `input`: email addresses, and the user name in
/// home-directory paths (`/Users/<name>/x` becomes `~/x`). An address
/// directly followed by `:` and a path is a git remote (`git@host:org/r`)
/// and is kept.
pub fn personal(input: &str) -> String {
    let s = EMAIL.replace_all(input, |c: &Captures<'_>| {
        let m = c.get(0).expect("match");
        let rest = &input[m.end()..];
        let scp = rest.starts_with(':') && rest[1..].starts_with(|ch: char| !ch.is_whitespace());
        if scp {
            m.as_str().to_owned()
        } else {
            WITHHELD_EMAIL.to_owned()
        }
    });
    let s = HOME_PATH.replace_all(&s, |c: &Captures<'_>| {
        if &c[3] == "Shared" {
            c[0].to_owned()
        } else {
            format!("{}~", &c[1])
        }
    });
    s.into_owned()
}

/// Withhold credentials and personal data in `input`.
pub fn text(input: &str) -> String {
    personal(&secrets(input))
}

/// A whole key that names a credential (`password`, `api_key`, `token`).
static SECRET_KEY: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r"(?i)^[A-Za-z0-9_.-]*{SECRET_NAME}[A-Za-z0-9_.-]*$"
    ))
});

/// Apply `f` to every string in `v`, object keys excepted. A string under a
/// credential-named key is withheld whole unless it is a reference
/// (`{"password": "x"}` loses `x`, which `f` alone cannot know).
pub fn json_strings(v: &mut Value, f: &dyn Fn(&str) -> String) {
    match v {
        Value::String(s) => {
            let r = f(s);
            if r != *s {
                *s = r;
            }
        }
        Value::Array(a) => a.iter_mut().for_each(|x| json_strings(x, f)),
        Value::Object(o) => {
            for (k, x) in o.iter_mut() {
                match x {
                    Value::String(s) if SECRET_KEY.is_match(k) && !is_reference(s) => {
                        WITHHELD.clone_into(s);
                    }
                    _ => json_strings(x, f),
                }
            }
        }
        _ => {}
    }
}

/// [`text`] over a message that may be one JSON object: a structured
/// message has each string redacted and stays valid JSON; any other message
/// is redacted as text. With `personal_data` false only credentials are
/// withheld ([`secrets`]).
pub fn message(msg: &str, personal_data: bool) -> String {
    let f: &dyn Fn(&str) -> String = if personal_data { &text } else { &secrets };
    if msg.trim_start().starts_with('{')
        && let Ok(mut v) = serde_json::from_str::<Value>(msg)
    {
        let before = v.clone();
        json_strings(&mut v, f);
        return if v == before {
            msg.to_owned()
        } else {
            v.to_string()
        };
    }
    f(msg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn references_counts_and_layout_are_kept() {
        for s in [
            "export API_KEY=op://vault/item/field",
            "{\"input_tokens\": 1200}",
            "a\n  b\n\nc",
            "git clone git@git.example.org:acme/widgets.git",
        ] {
            assert_eq!(text(s), s);
        }
    }

    #[test]
    fn structured_messages_stay_json() {
        let m = "{\"title\": \"mail alice@example.org\", \"n\": 1}";
        let v: Value = serde_json::from_str(&message(m, true)).unwrap();
        assert_eq!(v["title"], "mail [email]");
        assert_eq!(message(m, false), m);
    }

    #[test]
    fn home_paths_lose_the_user_name() {
        let p = format!("cd /{}/alice/src", "home");
        assert_eq!(text(&p), "cd ~/src");
    }
}
