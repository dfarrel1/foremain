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

mod adopted;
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
        r"\b(?:AKIA|ASIA|AGPA|AIDA|AROA|ANPA|ANVA|AIPA|ABIA|ACCA|A3T[A-Z0-9])[A-Z0-9]{16}\b",
        r"|\bgh[pousr]_[A-Za-z0-9]{30,}",
        r"|\bgithub_pat_[A-Za-z0-9_]{30,}",
        r"|\bgl(?:pat|oas|soat|ptt|rt|cbt|imt|agent|ft|dt|ffct|sat|ddt)-[A-Za-z0-9_-]{16,}",
        r"|\bGR1348941[A-Za-z0-9_-]{20,}",
        r"|\bxox[abposre]-[A-Za-z0-9-]{10,}",
        r"|\bxapp-\d-[A-Za-z0-9-]{20,}",
        r"|hooks\.slack\.com/(?:services|workflows|triggers)/[A-Za-z0-9/_-]+",
        r"|\bsk-[A-Za-z0-9_-]{20,}",
        r"|\bAIza[0-9A-Za-z_-]{30,}",
        r"|\b[rsp]k_(?:live|test)_[0-9A-Za-z]{16,}",
        r"|\bwhsec_[0-9A-Za-z]{24,}",
        r"|\bnpm_[A-Za-z0-9]{30,}",
        r"|\bhf_[A-Za-z0-9]{30,}",
        r"|\bops_[A-Za-z0-9_-]{20,}",
        r"|\bya29\.[0-9A-Za-z_-]{20,}",
        r"|\bpypi-[A-Za-z0-9_-]{40,}",
        r"|\bAGE-SECRET-KEY-1[0-9A-Z]{50,}",
        r"|\bdapi[0-9a-f]{32}(?:-\d)?\b",
        r"|\bLTAI[0-9A-Za-z]{12,}",
        r"|\bpat[0-9A-Za-z]{14}\.[0-9a-f]{64}",
        r"|\bx(?:keysib|smtpsib)-[0-9a-f]{64}-[0-9A-Za-z]{16}",
        r"|\bpul-[0-9a-f]{40}",
        r"|\bpnu_[0-9A-Za-z]{36}",
        r"|\bpscale_(?:oauth|pw|tkn)_[0-9A-Za-z_.=-]{30,}",
        r"|\brubygems_[0-9a-f]{48}",
        r"|\bsgp_(?:[0-9a-fA-F]{16}_)?[0-9a-fA-F]{40}",
        r"|\bs-s4t2(?:ud|af)-[0-9a-f]{64}",
        r"|\bSK[0-9a-fA-F]{32}\b",
        r"|\bshp(?:at|ca|pa|ss)_[0-9a-fA-F]{32}",
        r"|\bdo[opr]_v1_[0-9a-f]{64}",
        r"|\bglc_[A-Za-z0-9+/]{32,}={0,2}",
        r"|\bglsa_[A-Za-z0-9]{32}_[0-9a-fA-F]{8}",
        r"|\bhv[sb]\.[A-Za-z0-9_-]{24,}",
        r"|\b[a-z0-9]{14}\.atlasv1\.[a-z0-9_=-]{60,}",
        r"|\blin_(?:api|oauth)_[0-9A-Za-z]{40}",
        r"|\bATATT3[A-Za-z0-9_=-]{50,}",
        r"|\bdckr_pat_[A-Za-z0-9_-]{27,}",
        r"|\bfigd_[A-Za-z0-9_-]{40,}",
        r"|\bsntry[su]_[A-Za-z0-9+/=_-]{40,}",
        r"|\b(?:EAA[A-Za-z0-9]{20,}|\d{15,16}\|[0-9A-Za-z_-]{20,})",
        r"|\bABSK[A-Za-z0-9+/]{100,}={0,2}",
        r"|\bAccountKey=[A-Za-z0-9+/]{40,}={0,2}",
        r"|\bNR(?:AK|AA|II|JS|RA)-[0-9A-Za-z]{27}",
        r"|\b[0-9A-Za-z]{36}NRAL\b",
        r"|\b[0-9a-f]{32}-us\d{1,2}\b",
        r"|\bkey-[0-9a-f]{32}\b",
        r"|\bsq0(?:atp|csp)-[0-9A-Za-z_-]{22,}",
        r"|\bPMAK-[0-9a-f]{24}-[0-9a-f]{34}",
        r"|tskey-[a-z]+-[A-Za-z0-9]{8,}-[A-Za-z0-9]{16,}",
        r"|\bSG\.[\w-]{22}\.[\w-]{43}\b",
        r"|\bA3-[A-Z0-9]{6}-[A-Z0-9]{5,6}(?:-[A-Z0-9]{5}){3}\b",
        r"|\bPMAT-[0-9A-Z]{26}\b",
        r"|\b[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}:[0-9a-f]{32}\b",
        r"|/hooks/[A-Za-z0-9]{20,}",
        r"|\b00D[0-9A-Za-z]{9,15}![0-9A-Za-z._]{40,}",
        r"|\b[a-z]{2,10}_(?:live|test|prod|sandbox)_[A-Za-z0-9]{10,}",
        r"|\d{5,16}:[A-Za-z0-9_-]{35}\b",
        r"|\b[MNO][A-Za-z\d]{23,27}\.[\w-]{6}\.[\w-]{27,40}",
        r"|\b(?:AC|SK)[0-9a-fA-Fx]{32}\b",
        r"|\b(?:AKC[A-Za-z0-9]{10,}|AP[0-9A-F][A-Za-z0-9]{8,})\b",
    ))
});

/// Parts of a key or option name that say its value is a credential.
const SECRET_NAME: &str = r"(?:token|secret|passwd|password|passphrase|pwd|[_.-]pass(?:\b|_)|[_.-]pw\b|api[_-]?key|apikey|private[_-]?key|access[_-]?key|accountkey|session[_-]?key|signing[_-]?key|auth[_-]?key)";

/// Parts of a name that often, not always, hold a credential (`key`,
/// `client`, `credential`): their value is withheld only when it looks
/// like one (see [`looks_like_credential`]).
const MAYBE_SECRET_NAME: &str = r"(?:key|client|credential|creds?|auth|license|webhook|dsn)";

/// The operators that assign a value: `=`, `:=`, `::=`, `?=`, `.=`, `+=`,
/// `||=`, `=>`.
const ASSIGN_OP: &str = r"(?:=>|[:?.+|]{0,3}=)";

/// `name = value` with a credential-named key, in the assignment forms of
/// shells, config files and languages: `"name" => "value"`,
/// `name := value`, `$name .= value`, `var name string = "value"`.
static ASSIGN: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r#"(?i)([$@]?[A-Za-z0-9_.-]*{SECRET_NAME}[A-Za-z0-9_.-]*["']?(?:[ \t]+[A-Za-z][A-Za-z0-9_.\[\]]*)?\s*{ASSIGN_OP}\s*["'`]?)([^\s"'`,;&)=<>][^\s"'`,;&]*)"#
    ))
});

/// The same forms with a name that may hold a credential.
static MAYBE_ASSIGN: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r#"(?i)([$@]?[A-Za-z0-9_.-]*{MAYBE_SECRET_NAME}[A-Za-z0-9_.-]*["']?(?:[ \t]+[A-Za-z][A-Za-z0-9_.\[\]]*)?\s*(?:{ASSIGN_OP}|:)\s*["'`]?)([^\s"'`,;&)=<>][^\s"'`,;&]*)"#
    ))
});

/// `"name": "value"` (JSON) or `name: value` at the start of a line (YAML).
static COLON: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r#"(?im)((?:^[ \t]*-?[ \t]*|["'{{(,][ \t]*)[A-Za-z0-9_.-]*{SECRET_NAME}[A-Za-z0-9_.-]*["']?[ \t]*:[ \t]*["'`]?)([^\s"'`,;{{}}\[][^\s"'`,;}}]*)"#
    ))
});

/// `setProperty("NAME_TOKEN", "value")`, `os.Setenv("X_KEY", "value")`:
/// a credential-named string, then its value as the next argument.
static CALL_PAIR: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r#"(?i)(["'][A-Za-z0-9_.-]*(?:{SECRET_NAME}|{MAYBE_SECRET_NAME})[A-Za-z0-9_.-]*["']\s*,\s*["'`]["']?)([^"'`\s]+)"#
    ))
});

/// `<apiToken>value</apiToken>`: an element named for a credential.
static XML_ELEMENT: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r"(?i)(<([A-Za-z0-9_.:-]*{SECRET_NAME}[A-Za-z0-9_.:-]*)[^>]*>\s*)([^<\s]+)"
    ))
});

/// `--password value`: an option naming a credential, then its value.
static FLAG: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r"(?i)(--[a-z0-9-]*{SECRET_NAME}[a-z0-9-]*[ \t]+)([^\s-][^\s]*)"
    ))
});

/// `curl -u user:password`, `--user 'user:password'`: the password part.
static USER_FLAG: LazyLock<Regex> =
    LazyLock::new(|| re(r#"((?:^|\s)(?:-u|--user)[ \t]+["']?[^\s"':]*:)([^\s"']+)"#));

/// Prose that states a password: `the password is 'x'`,
/// `the default password for the user "u" is "x"`.
static PROSE_PASSWORD: LazyLock<Regex> = LazyLock::new(|| {
    re(r#"(?i)(\b(?:password|passphrase|passwd|pwd)\b[^\n.!?]{0,60}?\bis\s+["'])([^"'\s]{3,})"#)
});

/// A comparison with a literal: `password == "x"`, `creds.Secret != "x"`.
static COMPARISON: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r#"(?i)([A-Za-z0-9_.-]*{SECRET_NAME}[A-Za-z0-9_.-]*\s*[!=]==?\s*["'`])([^"'`]+)"#
    ))
});

/// A credential name and a quoted value with no operator, as Gradle and
/// Groovy write them: `password 'x'`.
static BARE_PAIR: LazyLock<Regex> = LazyLock::new(|| {
    re(r#"(?im)(^[ \t]*(?:password|passwd|secret|token|api[_-]?key)[ \t]+["'])([^"'\s]+)"#)
});

/// `.netrc`: `machine h login u password p`.
static NETRC: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)(\blogin\s+\S+\s+password\s+)(\S+)"));

/// The password argument of a constructor that takes one:
/// `NetworkCredential("user", "password")`.
static CREDENTIAL_CALL: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r#"(?is)((?:NetworkCredential|DirectoryEntry|PasswordAuthentication|UsernamePasswordCredentials?|PSCredential|BasicAuth)\s*\([^()]*?,\s*["'])([^"']+)(["']\s*\))"#,
    )
});

/// Command options that pass a password: `-u user -p password` (psexec,
/// mysql) and PowerShell's `-Password x`, `-PersonalAPIKey 'x'`.
static SHORT_FLAG: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r#"(?i)((?:\s-u\s+\S+\s+-p|\s-[A-Za-z]*(?:password|passwd|secret|token|apikey))\s+["']?)([^\s"']+)"#,
    )
});

/// `Jenkins-Crumb: x` and other named headers that carry a credential.
static HEADER: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r#"(?i)((?:Jenkins-Crumb|X-Api-Key|X-Auth-Token|Api-Key|X-Access-Token)["']?\s*[:,]\s*["']?)([^\s"']{8,})"#,
    )
});

/// A quoted string next to a credential-named identifier, whatever joins
/// them: `secret("x")`, `char secret[25] = "x"`, `secret.assign("x")`,
/// `secret "x";`, and the literal first: `"x" == password`. The whole
/// quoted string is the value, braces and symbols included.
static QUOTED_NEAR_NAME: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r#"(?i)([A-Za-z0-9_$.-]*{SECRET_NAME}[A-Za-z0-9_.-]*(?:\[\d*\])?[ \t]*(?:=>|[:?.+|!=]{{0,3}}=|:|\(|\.assign\(|[ \t])[ \t]*)("[^"\n]{{3,}}"|'[^'\n]{{3,}}')"#
    ))
});

/// The literal first in a comparison: `"x" == password`.
static QUOTED_BEFORE_NAME: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r#"(?i)("[^"\n]{{3,}}"|'[^'\n]{{3,}}')(\s*[!=]==?\s*[A-Za-z0-9_.-]*{SECRET_NAME})"#
    ))
});

/// A token that starts with a short lower-case vendor prefix, one to three
/// parts joined by `_`, `.` or `-` (`sbp_`, `dp.st.`, `r8_`,
/// `sntrya_`), then a body of 32 or more characters. A body made only of
/// short lower-case words and numbers (`scenario_4_a_removed_teammates`,
/// `top-10-for-agentic-applications`) is an identifier, not a token, and
/// is kept.
static PREFIXED_TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    re(r"\b([a-z][a-z0-9]{1,10}(?:[._-][a-z0-9]{1,8}){0,4}[._-])([A-Za-z0-9_-]{20,})")
});

fn is_word_body(body: &str) -> bool {
    body.split(['_', '-']).all(|w| {
        w.len() <= 15
            && (w
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
                || w.bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()))
    })
}

/// Any name joined to a value (`=`, `:=`, `:`, `=>`, a URL query's
/// `&name=`, a header's `Name: `), whatever the name: the value is
/// withheld when it reads as random, by gitleaks' generic-api-key floor of
/// 3.5 bits of Shannon entropy per character, 16 characters or more, with
/// both letters and digits. Kept: a value made of short lower-case words
/// (`continuity-entry.v1`, `crates/foremain/tests/x.rs`, `RUSTSEC-2025-0134`),
/// and the value of a digest or identifier name (`sha256:`, `commit=`,
/// `"id":`, `gitCommitSha`). The threshold and
/// these exceptions are set on foremAIn's benign texts and documents only.
static GENERIC_ASSIGN: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r#"([A-Za-z_][A-Za-z0-9_.-]{0,40}["']?[ \t]*(?:=>|:=|=|:)[ \t]*["'`]?)([A-Za-z0-9+/_.~=-]{16,200})"#,
    )
});

fn reads_random(v: &str) -> bool {
    let wordish = v.split(['-', '_', '.', '/', '~', '+', '=']).all(|w| {
        w.len() <= 15
            && (!w.bytes().any(|b| b.is_ascii_uppercase())
                || !w.bytes().any(|b| b.is_ascii_lowercase()))
    });
    !wordish
        && v.len() >= 16
        && v.bytes().any(|b| b.is_ascii_digit())
        && v.bytes().any(|b| b.is_ascii_alphabetic())
        && adopted::entropy(v) >= 3.5
}

/// Credentials that sit in a command, a call or a config line by position
/// rather than after a name, each written as (what comes before)(value):
/// Windows `cmdkey /pass:x`, `schtasks /rp x`, `net use ... /user:u x`;
/// network-device lines (`enable secret x`, `username u password 7 x`,
/// `snmp-server community x`, `pac key 0 x`); the third quoted argument of a
/// `*connect*(...)` call and the second of a `*Credential(...)`; `--key x`
/// and other key flags; an `$ANSIBLE_VAULT` block's body; a camel-case
/// password name (`userPass`, `dbPwd`); a `{"name": "Authorization",
/// "value": "x"}` pair; and an XML `<Value>` inside a password or key
/// element.
static POSITIONAL: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        r#"(?i)([ \t]/(?:pass|password|rp)(?::|[ \t]+))([^\s/"']+)"#,
        r#"(?i)(\bnet[ \t]+use\b[^\n]*?/user:\S+[ \t]+)([^\s/"']+)"#,
        r"(?im)^([ \t]*(?:enable[ \t]+(?:password|secret)|username[ \t]+\S+[ \t]+(?:password|secret)|snmp-server[ \t]+community|pac[ \t]+key|key-string|(?:tacacs|radius)-server[ \t]+key|pre-shared-key(?:[ \t]+address[ \t]+\S+)?(?:[ \t]+key)?)(?:[ \t]+level[ \t]+\d+)?(?:[ \t]+[0-9])?[ \t]+)(\S+)",
        r#"(?i)(\b\w*connect\w*(?:->\w+)?[ \t]*\([ \t]*(?:["'][^"'\n]*["'][ \t]*,[ \t]*){2}["'])([^"'\n]+)"#,
        r#"(?i)(credential\]?(?:::new)?[ \t]*\([ \t]*["'][^"'\n]*["'][ \t]*,[ \t]*["'])([^"'\n]+)"#,
        r#"(?i)(--(?:key|record-key|api-?key|secret|auth-token|access-token|token)(?:=|[ \t]+))([^\s"'-][^\s"']*)"#,
        r"(\$ANSIBLE_VAULT;[^\n]*\n)((?:[ \t]*[0-9a-f]{16,}[ \t]*\n?)+)",
        r#"(?-i)(["']?\b[a-z][a-zA-Z0-9]*(?:Pass|Passwd|Pwd|Password|Secret)["']?[ \t]*[:=][ \t]*["']?)([^"'\s,;}]+)"#,
        r#"(?i)("name"[ \t]*:[ \t]*"(?:authorization|proxy-authorization|cookie|[\w-]*(?:token|secret|password|passwd|api[_-]?key|auth)[\w-]*)"[ \t]*,[ \t]*"value"[ \t]*:[ \t]*")((?:Basic |Bearer |Token )?[^"]+)"#,
        r"(?is)(<\w*(?:password|secret|key)\w*>\s*<Value>)([^<]+)",
        // A name-and-value record: {"key": "password", "value": "x"},
        // <name>password</name><value>x</value>, key: password / value: x.
        r#"(?is)((?:"(?:key|name)"[ \t]*:[ \t]*"[\w. -]*(?:pass|secret|token|apikey|api_key)[\w. -]*"[ \t]*,\s*"value"[ \t]*:[ \t]*"))([^"]+)"#,
        r"(?is)(<(?:key|name)>[\w. -]*(?:pass|secret|token|apikey|api_key)[\w. -]*</(?:key|name)>\s*<value>)([^<]+)",
        r#"(?im)((?:key|name):[ \t]*["']?[\w.-]*(?:pass|secret|token|apikey|api_key)[\w.-]*["']?[ \t]*\n[ \t]*-?[ \t]*value:[ \t]*["']?)([^"'\s]+)"#,
        // An element named for credentials, plural too: <static_passwords>x<.
        r"(?i)(<[\w.-]*(?:passwords?|passwd|passphrase|secrets|api[_-]?keys?)>)([^<\s][^<]*)",
        // A list under a credential-named key, JSON or YAML.
        r#"(?i)("[\w.-]*(?:passwords|secrets|tokens|passphrases)"[ \t]*:[ \t]*\[)([^\]]+)"#,
        r"(?im)^([ \t]*[\w.-]*(?:passwords|secrets|tokens|passphrases):[ \t]*\n)((?:[ \t]*-[ \t]*\S[^\n]*\n?)+)",
        // nginx `set $apikey x;` and `proxy_set_header x-apikey x;`.
        r"(?i)(\bset[ \t]+\$\w*(?:key|token|secret|pass)\w*[ \t]+)([^;\s]+)",
        r"(?i)(\b(?:proxy_set_header|add_header|more_set_headers)[ \t]+[\w-]*(?:key|token|secret|auth)[\w-]*[ \t]+)([^;\s]+)",
        // Dockerfile `ENV NAME value`, and a shell default `${TOKEN:-x}`.
        r"(?im)^([ \t]*ENV[ \t]+\w*(?:TOKEN|SECRET|PASS|PASSWORD|PWD|KEY)\w*[ \t]+)(\S+)",
        r"(?i)(\$\{\w*(?:token|secret|pass|password|pwd|key)\w*:?-)([^}\s]+)",
        // htpasswd `user:$apr1$...`, and npm's `_auth` and `_authToken`.
        r"(?m)^([\w.@-]+:)(\$(?:apr1|2[aby]|1|5|6)\$\S+)",
        r"(?i)(\b_auth(?:Token)?[ \t]*=[ \t]*)(\S+)",
        // NuGet's `-k` / `-ApiKey`, and the password argument of a sign-in
        // call (`authenticate(user, "x")`, `log_in(account, 'x')`).
        r"(?i)(\b(?:dotnet[ \t]+)?nuget\b[^\n]*?[ \t](?:-k|-ApiKey|--api-key)[ \t]+)(\S+)",
        r#"(?i)(\b\w*(?:log_?in|sign_?in|authenticate)[ \t]*\([ \t]*[^,()"'\n]+,[ \t]*["'])([^"'\n]+)"#,
        // Basic credentials built in code: "Basic " + btoa("user:x").
        r#"(?i)(Basic[ \t]*["']?[ \t]*\+[ \t]*(?:btoa|base64\.b64encode|Base64\.encode\w*)\([ \t]*b?["'][^:"'\n]+:)([^"'\n]+)"#,
        // `name - 'x'`: a dash as the separator after a credential name.
        r#"(?i)(\b[\w.-]*(?:token|secret|password|passwd|api[_-]?key|apikey|access[_-]?key)\w*[ \t]+-[ \t]+["'])([^"'\n]+)"#,
        // A credential element's whole text: `<secret>{AQAAABAAA x}</secret>`.
        r"(?i)(<(?:[\w.-]*:)?(?:secret|password|passwd|token|apikey|api_key|privatekey|private_key)>)([^<]+)",
        // Docker's `"auth": "<base64>"` in a registry config.
        r#"(?i)(\\?"auth\\?"[ \t]*:[ \t]*\\?")([A-Za-z0-9+/]{8,}={0,2})"#,
        // A query or line-start name ending in pass (`userpass=`, `dbpass:`).
        r#"(?i)([?&;][a-z]*(?:db|user|admin|root|my|app|svc)pass(?:wd|word)?=)([^&\s"']+)"#,
        r#"(?im)^([ \t]*[a-z_]*(?:db|user|admin|root|my|app|svc)pass(?:wd|word)?[ \t]*[:=][ \t]*["']?)([^"'\s]+)"#,
    ]
    .iter()
    .map(|r| re(r))
    .collect()
});

/// A UUID after a name: most UUIDs are identifiers (request, trace and
/// resource ids) and are kept. One is withheld when its name reads as a
/// credential (`secret`, `pass` or `pw` anywhere, as in Vault's
/// `secret_id`; `key`, `token`, `license` or `record` when it does not end
/// in `id`), or when the name holds a
/// vendor whose UUIDs are credentials: the vendors of betterleaks' rules
/// whose secret is a UUID (`cypress`, `heroku`, `postmark`, `snyk`, ...).
static UUID_ASSIGN: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r#"(?i)(\b([A-Za-z_][\w.-]{0,40})["']?[ \t]*(?:=>|:=|=|:)[ \t]*["']?)([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})\b"#,
    )
});

const UUID_VENDORS: &[&str] = &[
    "checkout",
    "cypress",
    "ebay",
    "fal",
    "heroku",
    "kucoin",
    "langfuse",
    "notify",
    "opsgenie",
    "pinecone",
    "plaid",
    "polymarket",
    "postmark",
    "scaleway",
    "snyk",
    "squarespace",
    "upstash",
    "wakatime",
];

fn uuid_is_credential(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    let n = n.trim_end_matches(|c: char| !c.is_ascii_alphanumeric());
    // `secret_id` (Vault AppRole) is a credential; `key_id` and `token_id`
    // name one.
    if ["secret", "pass", "pw"].iter().any(|w| n.contains(w)) {
        return true;
    }
    if n.ends_with("id") || n.ends_with("ids") {
        return false;
    }
    let credential = ["key", "token", "license", "record"]
        .iter()
        .any(|w| n.contains(w));
    credential || UUID_VENDORS.iter().any(|v| n.contains(v))
}

/// A quoted value after a single word, with no operator (`vendor 'x'`),
/// or a further quoted alternative after a value (`= 'x' | 'y'`): withheld
/// when the value reads as random ([`reads_random`]).
static QUOTED_AFTER_WORD: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r#"(\b[A-Za-z][\w.-]{1,40}[ \t]+["']?|["'][ \t]*\|[ \t]*["'])([A-Za-z0-9+/_.~=-]{8,200})(?:["']|\b)"#,
    )
});

/// Prose that states a key: `your API key is x`, `the token is x`, the
/// value unquoted and reading as random.
static PROSE_KEY: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?i)(\b(?:api[ _-]?key|key|token|secret|access[ _-]?key)\b[^\n.!?]{0,40}?\bis[ \t]+)([A-Za-z0-9+/_~=-]{16,})",
    )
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
        // `-password -`: read from standard input.
        || v == "-"
        || [
            "op://",
            "bao://",
            "bw://",
            "vault://",
            "vault:",
            "keychain:",
            "$",
            "<",
            "~",
            "./",
            "***",
        ]
        .iter()
        .any(|p| v.starts_with(p))
        || v.starts_with(WITHHELD)
        || v.starts_with('[')
        // A path; base64 also starts with `/` but carries `=` or `+`.
        || (v.starts_with('/') && !v.contains('=') && !v.contains('+'))
}

/// A value that is a count, boolean or null (`max_tokens: 4096`), not a
/// credential. A long run of digits is not a count: some services issue
/// numeric tokens.
fn is_scalar(v: &str) -> bool {
    let digits = v.bytes().filter(u8::is_ascii_digit).count();
    (v.parse::<f64>().is_ok() && digits <= 10) || matches!(v, "true" | "false" | "null" | "~")
}

/// A value that looks like a credential rather than a word, path or
/// number: 16 or more characters with letters and digits and no spaces.
fn looks_like_credential(v: &str) -> bool {
    let letters = v.bytes().filter(u8::is_ascii_alphabetic).count();
    let digits = v.bytes().filter(u8::is_ascii_digit).count();
    v.len() >= 16 && letters >= 4 && digits >= 2 && !is_reference(v) && entropy(v) >= 3.3
}

fn withhold_if_credential(c: &Captures<'_>) -> String {
    if looks_like_credential(&c[2]) && !uuid_identifier(&c[1], &c[2]) {
        format!("{}{WITHHELD}", &c[1])
    } else {
        c[0].to_owned()
    }
}

/// Whether `value`, found after `prefix`, is a UUID that identifies
/// rather than authenticates: a bare UUID, or `name=UUID`, whose name does
/// not read as a credential ([`uuid_is_credential`]). Request, trace,
/// session and resource ids are kept.
fn uuid_identifier(prefix: &str, value: &str) -> bool {
    static BARE: LazyLock<Regex> = LazyLock::new(|| {
        re(
            r#"^["']?(?:([A-Za-z_][\w.-]*)[:=])?([0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12})["']?$"#,
        )
    });
    let Some(m) = BARE.captures(value) else {
        return false;
    };
    // The name is the last word before the value that is not a type or
    // declaration keyword (`var snykToken string = `, `String key = `).
    let name = m.get(1).map_or_else(
        || {
            prefix
                .rsplit(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-')))
                .find(|w| {
                    !w.is_empty()
                        && !matches!(
                            w.to_ascii_lowercase().as_str(),
                            "string"
                                | "str"
                                | "var"
                                | "let"
                                | "const"
                                | "final"
                                | "val"
                                | "private"
                                | "public"
                                | "static"
                                | "readonly"
                                | "export"
                                | "char"
                                | "auto"
                                | "set"
                                | "-"
                                | "."
                        )
                })
                .unwrap_or("")
        },
        |n| n.as_str(),
    );
    !uuid_is_credential(name)
}

/// A value that is code computing the secret, not the secret:
/// `format!(`, `docker(&[`, `Support::Unavailable(`.
fn is_call(v: &str) -> bool {
    static CALL: LazyLock<Regex> = LazyLock::new(|| re(r"^[A-Za-z_][\w:.]*!?\("));
    CALL.is_match(v)
}

fn keep_or_withhold(c: &Captures<'_>) -> String {
    let v = &c[2];
    if is_reference(v) || is_scalar(v) || is_call(v) || uuid_identifier(&c[1], v) {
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
    let mixed = upper >= 2 && lower >= 2 && digit >= 2 && entropy(s) >= 4.3;
    // One case and digits, as many services issue: 32 or more characters,
    // not hexadecimal (a hash or commit id), with digits throughout.
    let not_hex = s
        .bytes()
        .any(|b| b.is_ascii_alphabetic() && !b.is_ascii_hexdigit());
    // A path, URL or slug has slashes or long runs of letters; a token
    // does not.
    let longest_letters = s
        .split(|c: char| !c.is_ascii_alphabetic())
        .map(str::len)
        .max()
        .unwrap_or(0);
    let one_case = s.len() >= 32
        && digit >= 4
        && (upper + lower) >= 8
        && not_hex
        && !s.contains('/')
        && longest_letters <= 10
        && entropy(s) >= 4.0;
    // A URL or file path made of words (`com/ORG-NAME/repo/blob/main`).
    let path = s.contains('/')
        && s.split(['/', '-', '_']).all(|w| {
            w.len() <= 15
                && (!w.bytes().any(|b| b.is_ascii_uppercase())
                    || !w.bytes().any(|b| b.is_ascii_lowercase()))
        });
    (mixed || one_case) && !path
}

/// Whether a secret an adopted rule found, after `before` in its match, is
/// kept: a reference (`$VAR`), a UUID that identifies, or the user name of
/// a URL (`https://bot:[withheld]@`), which the URL rule keeps by design.
fn keep_adopted(before: &str, v: &str) -> bool {
    let url_user = before.ends_with("://") || before.ends_with("//");
    url_user || is_reference(v) || uuid_identifier(before, v)
}

/// Withhold credentials in `input`, keeping its layout.
pub fn secrets(input: &str) -> String {
    let s = PRIVATE_KEY.replace_all(input, WITHHELD_KEY);
    let mut s = JWT.replace_all(&s, WITHHELD).into_owned();
    for r in POSITIONAL.iter() {
        s = r.replace_all(&s, keep_or_withhold).into_owned();
    }
    let s = UUID_ASSIGN.replace_all(&s, |c: &Captures<'_>| {
        if uuid_is_credential(&c[2]) {
            format!("{}{WITHHELD}", &c[1])
        } else {
            c[0].to_owned()
        }
    });
    let s = URL_PASSWORD.replace_all(&s, format!("${{1}}:{WITHHELD}@").as_str());
    let s = AUTHORIZATION.replace_all(&s, format!("${{1}}{WITHHELD}").as_str());
    let s = KNOWN_TOKEN.replace_all(&s, WITHHELD);
    let s = ASSIGN.replace_all(&s, keep_or_withhold);
    let s = COLON.replace_all(&s, keep_or_withhold);
    let s = FLAG.replace_all(&s, keep_or_withhold);
    let s = CALL_PAIR.replace_all(&s, keep_or_withhold);
    let s = XML_ELEMENT.replace_all(&s, |c: &Captures<'_>| {
        // `<apiToken>` names a credential; `<tokenizer>` does not, so a
        // name that only contains the word needs a value that looks like one.
        let name = c[2].to_ascii_lowercase();
        let names_one = ["token", "secret", "password", "passwd", "key", "pwd"]
            .iter()
            .any(|w| name.ends_with(w));
        let v = &c[3];
        if is_reference(v) || is_scalar(v) || !(names_one || looks_like_credential(v)) {
            c[0].to_owned()
        } else {
            format!("{}{WITHHELD}", &c[1])
        }
    });
    let s = USER_FLAG.replace_all(&s, keep_or_withhold);
    let s = MAYBE_ASSIGN.replace_all(&s, withhold_if_credential);
    let s = quoted_and_shaped(&s);
    let s = PROSE_KEY.replace_all(&s, |c: &Captures<'_>| {
        if reads_random(&c[2]) {
            format!("{}{WITHHELD}", &c[1])
        } else {
            c[0].to_owned()
        }
    });
    let before = s.clone().into_owned();
    let s = QUOTED_AFTER_WORD.replace_all(&s, |c: &Captures<'_>| {
        let whole = c.get(0).expect("match");
        // An alternative after a value already withheld is a credential too.
        let alternative =
            c[1].starts_with(['"', '\'']) && before[..whole.start()].ends_with(WITHHELD);
        let word = c[1]
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        let digest = [
            "commit", "sha", "hash", "digest", "checksum", "version", "id", "uuid",
        ]
        .iter()
        .any(|d| {
            word.trim_end_matches(|ch: char| !ch.is_ascii_alphanumeric())
                .ends_with(d)
        });
        // Unquoted after a bare word, a value needs 20 or more characters
        // and is not a ULID (26 upper-case letters and digits, an event id).
        let quoted = c[1].ends_with(['"', '\'']);
        let ulid = c[2].len() == 26
            && c[2]
                .bytes()
                .all(|b| b.is_ascii_digit() || b.is_ascii_uppercase());
        // Nor a path, nor a SHA-1 or SHA-256 in hexadecimal (a commit, a
        // checksum).
        let path = c[2].contains('/');
        let sha = matches!(c[2].len(), 40 | 64) && c[2].bytes().all(|b| b.is_ascii_hexdigit());
        // `name=value` pairs belong to the name-and-value rules.
        let pair = c[2].trim_end_matches('=').contains('=');
        let random = (reads_random(&c[2])
            && !sha
            && (quoted || (c[2].len() >= 20 && !ulid && !path && !pair)))
            || (alternative && c[2].len() >= 8);
        if random && !digest && (alternative || !uuid_identifier(&c[1], &c[2])) {
            let tail = &c[0][c[1].len() + c[2].len()..];
            format!("{}{WITHHELD}{tail}", &c[1])
        } else {
            c[0].to_owned()
        }
    });
    adopted::withhold(&s, WITHHELD, &keep_adopted)
}

/// The second half of [`secrets`]: quoted values beside a credential name,
/// prose and comparisons, flags and headers, and the shape rules.
fn quoted_and_shaped(s: &str) -> String {
    let s = std::borrow::Cow::Borrowed(s);
    let s = QUOTED_NEAR_NAME.replace_all(&s, |c: &Captures<'_>| {
        let v = &c[2][1..c[2].len() - 1];
        if is_reference(v) || is_scalar(v) {
            c[0].to_owned()
        } else {
            let q = &c[2][..1];
            format!("{}{q}{WITHHELD}{q}", &c[1])
        }
    });
    let s = QUOTED_BEFORE_NAME.replace_all(&s, |c: &Captures<'_>| {
        let v = &c[1][1..c[1].len() - 1];
        if is_reference(v) || is_scalar(v) {
            c[0].to_owned()
        } else {
            let q = &c[1][..1];
            format!("{q}{WITHHELD}{q}{}", &c[2])
        }
    });
    let s = PROSE_PASSWORD.replace_all(&s, keep_or_withhold);
    let s = COMPARISON.replace_all(&s, keep_or_withhold);
    let s = BARE_PAIR.replace_all(&s, keep_or_withhold);
    let s = NETRC.replace_all(&s, keep_or_withhold);
    let s = SHORT_FLAG.replace_all(&s, keep_or_withhold);
    let s = HEADER.replace_all(&s, keep_or_withhold);
    let s = CREDENTIAL_CALL.replace_all(&s, |c: &Captures<'_>| {
        if is_reference(&c[2]) {
            c[0].to_owned()
        } else {
            format!("{}{WITHHELD}{}", &c[1], &c[3])
        }
    });
    // After the name-and-value rules, so a long key name such as
    // `user_<uuid>_token_apiKeyClientSecret` is still a name when they run.
    let s = PREFIXED_TOKEN.replace_all(&s, |c: &Captures<'_>| {
        if is_word_body(&c[2]) {
            c[0].to_owned()
        } else {
            WITHHELD.to_owned()
        }
    });
    let s = LONG_TOKEN.replace_all(&s, |c: &Captures<'_>| {
        if looks_random(&c[0]) {
            WITHHELD.to_owned()
        } else {
            c[0].to_owned()
        }
    });
    let s = GENERIC_ASSIGN.replace_all(&s, |c: &Captures<'_>| {
        let name = c[1].to_ascii_lowercase();
        let digest = [
            "sha1",
            "sha256",
            "sha384",
            "sha512",
            "md5",
            "digest",
            "hash",
            "commit",
            "checksum",
            "integrity",
            "etag",
            "sum",
            "sha",
            "id",
            "uuid",
            "ulid",
            "version",
        ]
        .iter()
        .any(|d| {
            name.trim_end_matches(|ch: char| !ch.is_ascii_alphanumeric())
                .ends_with(d)
        });
        if digest || is_reference(&c[2]) || !reads_random(&c[2]) {
            c[0].to_owned()
        } else {
            format!("{}{WITHHELD}", &c[1])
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

/// `v` with [`text`] applied to every string in it, for a typed value that
/// is rendered afterwards. It goes through JSON, so a field added later is
/// covered without being named here; a value that does not come back is an
/// error, never sent as it was.
pub fn value<T: serde::Serialize + serde::de::DeserializeOwned>(v: &T) -> Result<T, String> {
    let mut j = serde_json::to_value(v).map_err(|e| format!("not redacted: {e}"))?;
    json_strings(&mut j, &text);
    serde_json::from_value(j).map_err(|e| format!("not redacted: {e}"))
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
    fn a_span_partly_withheld_still_withholds_its_other_secret_part() {
        // The URL rule withholds the password; Microsoft's URL-credential
        // pattern then covers `user:[withheld]`: the user name stays.
        assert_eq!(
            secrets("git clone https://bot:s3cr3t@example.com/r.git"),
            "git clone https://bot:[withheld]@example.com/r.git"
        );
        // A span with a marker and a second, still-visible secret: the
        // second part is withheld, the marker left as it is.
        let text = format!(
            "x: ghp_{}:{WITHHELD}",
            "A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6Q7r8"
        );
        let out = adopted::withhold(&text, WITHHELD, &keep_adopted);
        assert!(!out.contains("ghp_A1b2"), "{out}");
        assert!(out.ends_with(WITHHELD), "{out}");
    }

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
