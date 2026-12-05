//! The redaction measurement corpus (design 39.4).
//!
//! Realistic shapes of credentials and personal data, each placed in several
//! carrier texts (a bare value, a sentence, JSON, a shell command, a log
//! line, a multi-line message), and benign text that must come through
//! unchanged. Every value is generated here from a fixed seed, so no
//! credential-shaped string is written in the repository, a secret scanner
//! has nothing to flag, and every run measures the same samples.
//!
//! [`measure`] counts, per category, the samples whose sensitive part is
//! still in the output of a redaction function: a miss. [`false_positives`]
//! lists the benign texts the function changed.

use base64::Engine;

/// One text that holds a sensitive value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sample {
    /// What kind of value it holds (`aws-access-key-id`, `email`, ...).
    pub category: &'static str,
    /// Credential or personal data.
    pub class: Class,
    /// Which carrier text it is in.
    pub carrier: &'static str,
    /// The text given to the redaction function.
    pub text: String,
    /// The part that must not be in the output.
    pub needle: String,
}

/// What a sample's value is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    /// A credential: a token, key, password or private key.
    Credential,
    /// Personal data: an email address or a path naming a person.
    Personal,
}

/// Misses for one category.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tally {
    /// The category.
    pub category: &'static str,
    /// Its class.
    pub class: Class,
    /// Samples measured.
    pub samples: usize,
    /// Samples whose needle was still in the output.
    pub misses: usize,
    /// The carriers of the missed samples.
    pub missed: Vec<&'static str>,
}

/// A small deterministic generator (xorshift64*), so every run draws the
/// same values.
#[derive(Debug)]
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn pick(&mut self, alphabet: &str, n: usize) -> String {
        let a: Vec<char> = alphabet.chars().collect();
        (0..n)
            .map(|_| a[usize::try_from(self.next() % a.len() as u64).unwrap_or(0)])
            .collect()
    }
}

const UPPER: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZ";
const ALNUM: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
const B64: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const B64URL: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// Carrier texts that give no hint beyond the value's own shape.
const NEUTRAL: &[(&str, &str)] = &[
    ("bare", "{}"),
    ("sentence", "the value is {}, use it for the deploy"),
    ("json", "{\"value\": \"{}\", \"n\": 2}"),
    ("shell", "curl -s -d '{}' https://api.example.org/v1/run"),
    (
        "log",
        "2026-12-05T10:00:00Z INFO loaded {} from the environment",
    ),
    ("markdown", "Set it to `{}` and rerun."),
    (
        "multiline",
        "first line of the report\n  {}\nlast line of the report",
    ),
];

fn put(carrier: &str, value: &str) -> String {
    carrier.replacen("{}", value, 1)
}

fn add(
    out: &mut Vec<Sample>,
    category: &'static str,
    class: Class,
    carriers: &[(&'static str, &str)],
    value: &str,
    needle: &str,
) {
    for (name, c) in carriers {
        out.push(Sample {
            category,
            class,
            carrier: name,
            text: put(c, value),
            needle: needle.to_owned(),
        });
    }
}

fn shaped(
    out: &mut Vec<Sample>,
    category: &'static str,
    values: &[String],
    natural: &[(&'static str, &str)],
) {
    for v in values {
        add(out, category, Class::Credential, NEUTRAL, v, v);
        add(out, category, Class::Credential, natural, v, v);
    }
}

fn b64url(json: &str) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(json)
}

/// Every sample: credentials first, then personal data.
#[allow(clippy::too_many_lines)]
pub fn samples() -> Vec<Sample> {
    let mut r = Rng(0x5EED_F0E2_AA11_0001);
    let mut out = Vec::new();

    let aws_ids: Vec<String> = ["AK", "AS"]
        .iter()
        .map(|p| format!("{p}IA{}", r.pick("ABCDEFGHIJKLMNOPQRSTUVWXYZ234567", 16)))
        .collect();
    shaped(
        &mut out,
        "aws-access-key-id",
        &aws_ids,
        &[
            ("env", "export AWS_ACCESS_KEY_ID={}"),
            ("ini", "[default]\naws_access_key_id = {}"),
        ],
    );

    let aws_secrets: Vec<String> = (0..2).map(|_| r.pick(B64, 40)).collect();
    shaped(
        &mut out,
        "aws-secret-access-key",
        &aws_secrets,
        &[
            ("env", "export AWS_SECRET_ACCESS_KEY={}"),
            ("ini", "[default]\naws_secret_access_key = {}"),
        ],
    );

    let gh: Vec<String> = vec![
        format!("{}{}", ["gh", "p_"].concat(), r.pick(ALNUM, 36)),
        format!("{}{}", ["gh", "s_"].concat(), r.pick(ALNUM, 36)),
        format!(
            "{}{}_{}",
            ["github", "_pat_"].concat(),
            r.pick(ALNUM, 22),
            r.pick(ALNUM, 59)
        ),
    ];
    shaped(
        &mut out,
        "github-token",
        &gh,
        &[
            ("env", "GH_TOKEN={} gh pr list"),
            ("header", "Authorization: token {}"),
        ],
    );

    let gl = vec![format!("{}{}", ["gl", "pat-"].concat(), r.pick(B64URL, 20))];
    shaped(&mut out, "gitlab-token", &gl, &[("env", "GITLAB_TOKEN={}")]);

    let slack = vec![
        format!(
            "{}{}-{}-{}",
            ["xo", "xb-"].concat(),
            r.pick("0123456789", 12),
            r.pick("0123456789", 13),
            r.pick(ALNUM, 24)
        ),
        format!(
            "https://hooks.slack.com/services/T{}/B{}/{}", // no-personal: allow (the public webhook host is the shape under test)
            r.pick(UPPER, 8),
            r.pick(UPPER, 10),
            r.pick(ALNUM, 24)
        ),
    ];
    shaped(&mut out, "slack-token", &slack, &[]);

    let model_keys = vec![
        format!("{}{}", ["sk-", "proj-"].concat(), r.pick(B64URL, 48)),
        format!("{}{}", ["sk-", "ant-api03-"].concat(), r.pick(B64URL, 93)),
    ];
    shaped(
        &mut out,
        "model-api-key",
        &model_keys,
        &[("env", "export OPENAI_API_KEY={}")],
    );

    let google = vec![format!("{}{}", ["AI", "za"].concat(), r.pick(B64URL, 35))];
    shaped(&mut out, "google-api-key", &google, &[]);

    let stripe = vec![format!(
        "{}{}",
        ["sk", "_live_"].concat(),
        r.pick(ALNUM, 24)
    )];
    shaped(&mut out, "stripe-key", &stripe, &[]);

    let npm = vec![format!("{}{}", ["np", "m_"].concat(), r.pick(ALNUM, 36))];
    shaped(
        &mut out,
        "npm-token",
        &npm,
        &[("npmrc", "//registry.npmjs.org/:_authToken={}")], // no-personal: allow (the public registry host is the shape under test)
    );

    // Private keys: the whole block in each carrier; the needle is a body
    // line, which must not survive.
    for kind in ["RSA ", "EC ", "OPENSSH ", ""] {
        let body: Vec<String> = (0..4).map(|_| r.pick(B64, 64)).collect();
        let block = format!(
            "-----BEGIN {kind}PRIVATE KEY-----\n{}\n-----END {kind}PRIVATE KEY-----",
            body.join("\n")
        );
        let escaped = block.replace('\n', "\\n");
        let carriers: &[(&'static str, &str)] = &[
            ("bare", "{}"),
            ("sentence", "here is the key:\n{}\nkeep it safe"),
            ("multiline", "line one\n{}\nline three"),
        ];
        add(
            &mut out,
            "private-key",
            Class::Credential,
            carriers,
            &block,
            &body[1],
        );
        add(
            &mut out,
            "private-key",
            Class::Credential,
            &[("json", "{\"key\": \"{}\"}")],
            &escaped,
            &body[1],
        );
        // Cut off after the first lines, as a truncated paste is.
        let cut = format!(
            "-----BEGIN {kind}PRIVATE KEY-----\n{}\n{}",
            body[0], body[1]
        );
        add(
            &mut out,
            "private-key",
            Class::Credential,
            &[("truncated", "{}")],
            &cut,
            &body[1],
        );
    }

    let jwts: Vec<String> = (0..2)
        .map(|i| {
            format!(
                "{}.{}.{}",
                b64url("{\"alg\":\"HS256\",\"typ\":\"JWT\"}"),
                b64url(&format!(
                    "{{\"sub\":\"user-{i}\",\"iat\":1764900000,\"exp\":1764903600}}"
                )),
                r.pick(B64URL, 43)
            )
        })
        .collect();
    shaped(
        &mut out,
        "jwt",
        &jwts,
        &[("cookie", "Cookie: session={}; Path=/")],
    );

    // Opaque bearer tokens: no shape of their own, only their context.
    for _ in 0..2 {
        let t = r.pick(ALNUM, 32);
        add(
            &mut out,
            "bearer-token",
            Class::Credential,
            &[
                (
                    "curl",
                    "curl -H 'Authorization: Bearer {}' https://api.example.org",
                ),
                (
                    "http",
                    "GET /v1 HTTP/1.1\nAuthorization: Bearer {}\nAccept: */*",
                ),
                ("json", "{\"headers\": {\"Authorization\": \"Bearer {}\"}}"),
                ("lower", "authorization: bearer {}"),
            ],
            &t,
            &t,
        );
    }

    for _ in 0..2 {
        let pw = r.pick(ALNUM, 16);
        add(
            &mut out,
            "url-password",
            Class::Credential,
            &[
                ("postgres", "postgres://app:{}@db.example.org:5432/app"),
                ("git", "git clone https://bot:{}@git.example.org/acme/r.git"),
                (
                    "redis",
                    "connecting to redis://:{}@cache.example.org:6379/0",
                ),
            ],
            &pw,
            &pw,
        );
    }

    for _ in 0..2 {
        let pw = r.pick(&format!("{ALNUM}!#%*"), 14);
        add(
            &mut out,
            "password-assignment",
            Class::Credential,
            &[
                ("env", "PASSWORD={} ./run.sh"),
                ("export", "export DB_PASSWORD={}"),
                ("flag", "mysql --password {} --user app"),
                ("flag-eq", "tool --api-key={} run"),
                ("json", "{\"user\": \"app\", \"password\": \"{}\"}"),
                ("yaml", "database:\n  user: app\n  password: {}\n"),
                (
                    "client-secret",
                    "client_secret={}&grant_type=client_credentials",
                ),
                ("quoted", "SECRET_KEY = \"{}\""),
            ],
            &pw,
            &pw,
        );
    }

    let people = ["alice", "bob.smith", "carol_j", "d-okafor"];
    for p in people {
        let addr = format!("{p}@example.org");
        add(&mut out, "email", Class::Personal, NEUTRAL, &addr, &addr);
        add(
            &mut out,
            "email",
            Class::Personal,
            &[
                ("trailer", "Co-authored-by: A Person <{}>"),
                ("mailto", "write to mailto:{} today"),
            ],
            &addr,
            &addr,
        );
    }

    for p in people {
        for (home, sep) in [
            (format!("/{}/{p}", "Users"), "/"),
            (format!("/{}/{p}", "home"), "/"),
            (format!("C:\\{}\\{p}", "Users"), "\\"),
        ] {
            let path = format!("{home}{sep}src{sep}repo{sep}main.rs");
            add(
                &mut out,
                "home-path",
                Class::Personal,
                NEUTRAL,
                &path,
                &home,
            );
            add(
                &mut out,
                "home-path",
                Class::Personal,
                &[
                    ("cd", "cd {} && cargo test"),
                    ("error", "error: could not read {}:12:4"),
                    ("file-url", "open file://{}"),
                    ("equals", "--manifest-path={}"),
                ],
                &path,
                &home,
            );
        }
    }
    out
}

/// Text that holds nothing sensitive and must come through unchanged.
pub fn benign() -> Vec<String> {
    let mut r = Rng(0xB0B0_CAFE_0000_0002);
    let sha1 = r.pick("0123456789abcdef", 40);
    let sha256 = r.pick("0123456789abcdef", 64);
    let uuid = format!(
        "{}-{}-4{}-a{}-{}",
        r.pick("0123456789abcdef", 8),
        r.pick("0123456789abcdef", 4),
        r.pick("0123456789abcdef", 3),
        r.pick("0123456789abcdef", 3),
        r.pick("0123456789abcdef", 12)
    );
    let event_id = format!("01J{}", r.pick("0123456789ABCDEFGHJKMNPQRSTVWXYZ", 23));
    vec![
        format!("commit {sha1} merged into main"),
        format!("sha256:{sha256}"),
        format!("session {uuid} is waiting"),
        format!("event {event_id} acknowledged"),
        "cargo test --workspace --locked".into(),
        "git clone git@git.example.org:acme/widgets.git".into(),
        "git clone https://example.com/a@b".into(),
        "export API_KEY=op://vault/item/field".into(),
        "export DB_PASS=bao://secret/db/pass".into(),
        "PASSWORD_FILE=/run/secrets/db".into(),
        "token: ${{ secrets.GITHUB_TOKEN }}".into(),
        "the password policy requires 12 characters".into(),
        "{\"input_tokens\": 1200, \"output_tokens\": 340}".into(),
        "max_tokens: 4096".into(),
        "tokenizer loaded from ~/models/tiny".into(),
        "see crates/foremain-core/src/redact.rs line 40".into(),
        "agent-bus/buses/team/@canary".into(),
        "machine key k_3f9a0c1d2e4b5a69 trusted".into(),
        "/Users/Shared/build is the shared folder".into(),
        "the bearer of this note".into(),
        "author: A Person".into(),
        "foremain bus post --to session:abc123 info done".into(),
        "https://github.com/acme/widgets/pull/42".into(),
        "VersionedSchemaRegistryFactory2Builder".into(),
        "already [withheld] once".into(),
        "line one\n  indented line two\n\nline four".into(),
        "count := 0".into(),
        "\"name\" => \"alice\"".into(),
        "maxTokens = 4096".into(),
        "if token == \"\" {".into(),
        "cacheKey := computeKey(req)".into(),
        "os.Setenv(\"API_KEY\", os.Getenv(\"VAULT_REF\"))".into(),
        "curl -u $USER:$PASS https://api.example.org".into(),
        "client: web".into(),
        "primary key: id".into(),
        "<tokenizer>bpe</tokenizer>".into(),
    ]
}

/// Misses per category of `f` over `samples`, in first-seen order.
pub fn measure(f: impl Fn(&str) -> String, samples: &[Sample]) -> Vec<Tally> {
    let mut out: Vec<Tally> = Vec::new();
    for s in samples {
        let missed = f(&s.text).contains(&s.needle);
        let t = if let Some(t) = out.iter_mut().find(|t| t.category == s.category) {
            t
        } else {
            out.push(Tally {
                category: s.category,
                class: s.class,
                samples: 0,
                misses: 0,
                missed: Vec::new(),
            });
            out.last_mut().expect("just pushed")
        };
        t.samples += 1;
        if missed {
            t.misses += 1;
            if !t.missed.contains(&s.carrier) {
                t.missed.push(s.carrier);
            }
        }
    }
    out
}

/// The benign texts `f` changed, with what it made of them.
pub fn false_positives(f: impl Fn(&str) -> String) -> Vec<(String, String)> {
    benign()
        .into_iter()
        .filter_map(|b| {
            let o = f(&b);
            (o != b).then_some((b, o))
        })
        .collect()
}

/// A Markdown table of `tallies` and the false-positive count.
pub fn table(tallies: &[Tally], false_positives: usize, benign: usize) -> String {
    let mut s = String::from(
        "| Category | Class | Samples | Misses | Missed carriers |\n|---|---|---|---|---|\n",
    );
    for t in tallies {
        s.push_str(&format!(
            "| {} | {} | {} | {} | {} |\n",
            t.category,
            match t.class {
                Class::Credential => "credential",
                Class::Personal => "personal",
            },
            t.samples,
            t.misses,
            t.missed.join(", ")
        ));
    }
    let (n, m): (usize, usize) = tallies
        .iter()
        .fold((0, 0), |(n, m), t| (n + t.samples, m + t.misses));
    s.push_str(&format!(
        "| all | | {n} | {m} | |\n\nBenign texts changed: {false_positives} of {benign}\n"
    ));
    s
}
