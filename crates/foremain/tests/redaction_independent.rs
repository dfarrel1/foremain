//! Design 39.6 and 39.5 C1: redaction measured on ten corpora foremAIn
//! did not write, beside its own (`crates/foremain-core/tests/redaction_corpus.rs`).
//!
//! - `fixtures/gitleaks/true-positives.json.gz`: 1017 true positives from
//!   214 rules of gitleaks (MIT License, copyright Zachary Rice;
//!   `fixtures/gitleaks/LICENSE-MIT`), at most five per rule, with the part
//!   each rule calls the secret, taken from gitleaks commit
//!   5f6ec56cfa6f8c67648d863582c7ae2f206d5c1c by running its rule
//!   generator (`go run ./cmd/generate/config <out>`) with `utils.Validate`
//!   writing each true positive and the secret its rule found. foremAIn's
//!   rules were tuned against this set.
//! - `fixtures/noseyparker/examples.json.gz`: 356 examples of the 163
//!   rules in the `secret` category of Nosey Parker (Apache License 2.0,
//!   `fixtures/noseyparker/LICENSE-APACHE` and `NOTICE.txt`), commit
//!   2e6e7f36ce36619852532bbe698d8cb7a26d2da7. Each sample lists what its
//!   rule's capture groups find, split by role: `secrets` (passwords, keys,
//!   tokens, client secrets) and `identifiers` (user names, hosts, account
//!   names, key and client ids, which redaction keeps by design). The role
//!   of each group of the 23 rules with more than one group was assigned
//!   by hand from the rule; a reader can check it against `first_group` and
//!   `all_groups`, which hold what the rule captured. Examples whose secret
//!   parts are all references (`$VAR`, `%VAR%`, `#{...}`) are left out:
//!   references are kept by design. foremAIn's rules were measured on
//!   this set untuned (75 missed by the rules of #4, 52 by those of #75)
//!   and then tuned against it.
//!
//! - `fixtures/detect-secrets/test-cases.json.gz`: 128 positive test cases
//!   of detect-secrets (Apache License 2.0, `fixtures/detect-secrets/LICENSE-APACHE`),
//!   commit 5e141933554a0b74e7341841f318be21e895339c: the keyword plugin's
//!   `*_TEST_CASES` lists, each with the secret its test expects, and the
//!   `parametrize` cases of the other plugins marked as secrets, each with
//!   the value detect-secrets itself reports for the line, trimmed of the
//!   separators its patterns include (for Artifactory, the token after the
//!   header name; for basic auth, the password in the URL). Measured
//!   untuned at 42 missed (the rules of #80), then tuned against.
//! - `fixtures/secretlint/snapshots.json.gz`: 186 secrets from the positive
//!   snapshot tests of 32 secretlint rules (MIT License, copyright azu;
//!   `fixtures/secretlint/LICENSE-MIT`), commit
//!   1ef7689b9fbe1c2e4a13081ef7345332b9eae21a: each snapshot's input with
//!   each secret its expected output reports (the message's PASSWORD, KEY,
//!   SECRET, TOKEN or CREDENTIAL value, else its range read as UTF-16
//!   offsets, as JavaScript writes them). Left out: messages that report an
//!   ID (account and tenant ids, kept by design), the comment-filter tests,
//!   the user-pattern rule's tests (file-path globs over patterns the test
//!   supplies) and the binary PKCS#12 inputs. Measured untuned at 77 missed
//!   (the rules of #81), then tuned against.
//! - `fixtures/veles/detector-tests.json.gz`: 694 inputs from the tests of
//!   the Veles secret detectors of OSV-SCALIBR (Apache License 2.0,
//!   `fixtures/veles/LICENSE-APACHE`), commit
//!   367ac685cebc9460712b1b969f36b3fe89af0931: every input on which the
//!   detectors found a secret while their tests ran, with the secret parts
//!   they reported (keys, tokens, passwords, client secrets, private keys;
//!   ids, user names, service accounts, URLs and public keys are kept by
//!   design and not counted). Of the 1,165 such inputs, 471 hold a secret
//!   glued to letters or digits on either side (`aaaa...npm_x...`, the
//!   detectors' buffer-boundary tests) and are left out; that rule was set
//!   after the first measurement, which missed 240 of all 1,165. Measured
//!   untuned at 39 missed (the rules of #89), then tuned against.
//! - `fixtures/titus/examples.json.gz`: 222 examples of 77 rules of Titus
//!   (Apache License 2.0, `fixtures/titus/LICENSE-APACHE` and
//!   `NOTICE.txt`), commit 98fe664eddd401832190f1333ffee193b4bea176, whose
//!   text is not in the Nosey Parker set (Titus's rules derive from Nosey
//!   Parker's). The secret is the rule's capture group; multi-group rules
//!   use the roles assigned for the Nosey Parker set and are left out where
//!   none were assigned; a capture with spaces, quotes or brackets inside
//!   is a whole command or call, not a secret, and is left out. Measured
//!   untuned at 28 missed (the rules of #89), then tuned against.
//! - `fixtures/whispers/fixtures.json.gz`: 196 secrets whispers (BSD
//!   3-Clause License, `fixtures/whispers/LICENSE-BSD-3-CLAUSE`), commit
//!   24ee0f03490c0a6607e4d6fd960a791d1a7ff50f, reports in its own test
//!   fixtures under its credential rules, each with its whole fixture file
//!   as the text (a miss is that value still in the file's output).
//!   Identifier rules (AWS account and key ids), file names, comments,
//!   credit cards and its low-confidence `apikey-maybe` rule are not used;
//!   a value whispers decodes, and so is not in the file as written, is
//!   left out. Measured once part-way through the rules of #91 (48
//!   missed; 52 by the rules of #81), then tuned against.
//! - `fixtures/betterleaks/rule-tests.json.gz`: 513 true-positive tests of
//!   237 betterleaks rules (MIT License, `fixtures/betterleaks/LICENSE-MIT`),
//!   commit 641211421c9808df44769a74a96f8f854f771a81, from rules gitleaks'
//!   set does not have (its id, without a `.N` suffix, is not a gitleaks
//!   id), with the secrets each test expects. Component rules that only
//!   identify (ids, user names, domains, URLs) and rules marked
//!   `skipReport` are left out, and so is any input in the gitleaks set.
//!   Measured untuned at 11 missed (the rules of #91), then tuned against.
//! - `fixtures/trivy/secret-testdata.json.gz`: 47 secrets trivy's built-in
//!   secret rules find in its own test data (Apache License 2.0,
//!   `fixtures/trivy/LICENSE-APACHE` and `NOTICE.txt`), commit
//!   4670659fafa2770aa1b3d27e06b10cd4b3f175e9: each whole test file with
//!   one secret, read from where trivy's censored line differs from the
//!   file's. Not tuned against.
//! - `fixtures/security-utilities/examples.json.gz`: 380 true-positive
//!   examples that Microsoft's security-utilities (MIT License,
//!   `fixtures/security-utilities/LICENSE-MIT`), commit
//!   72d0f960e74c9ac2c5f4e5e802b9f3e292a5b8ab, generates for 84 of its
//!   patterns, at most five each, the secret being the pattern's `refine`
//!   group. They are bare keys with no name beside them, most with
//!   repeated-character bodies and a checksum. Measured untuned at 349
//!   missed (the rules of #93); its patterns were then adopted whole.
//!
//! Samples whose secret is under 8 characters are left out of each. The
//! files are gzipped so the samples, made-up keys of real shapes, do not
//! sit in the tree as text. A miss is a sample with any secret part still
//! in the output of `redact::text`. Each test holds its count at or below the
//! measured baseline, so a change that misses more fails, and prints the
//! rules with misses.

use std::io::Read;

fn measure(file: &str, name: &str, samples: usize, baseline: usize) {
    let gz = std::fs::read(format!(
        "{}/tests/fixtures/{file}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    let mut json = String::new();
    flate2::read::GzDecoder::new(&gz[..])
        .read_to_string(&mut json)
        .unwrap();
    let all: Vec<serde_json::Value> = serde_json::from_str(&json).unwrap();
    assert_eq!(all.len(), samples);
    let mut by_rule: std::collections::BTreeMap<&str, (usize, usize)> =
        std::collections::BTreeMap::new();
    let mut missed = 0;
    for s in &all {
        let (rule, text) = (s["rule"].as_str().unwrap(), s["text"].as_str().unwrap());
        let secrets: Vec<&str> = match s["secrets"].as_array() {
            Some(a) => a.iter().map(|p| p.as_str().unwrap()).collect(),
            None => vec![s["secret"].as_str().unwrap()],
        };
        let e = by_rule.entry(rule).or_default();
        e.0 += 1;
        let out = foremain_core::redact::text(text);
        if secrets.iter().any(|p| out.contains(p)) {
            e.1 += 1;
            missed += 1;
        }
    }
    let rules_missing = by_rule.values().filter(|(_, m)| *m > 0).count();
    let mut table = format!(
        "{name}: {missed} of {} samples missed; {rules_missing} of {} rules with a miss\n",
        all.len(),
        by_rule.len()
    );
    for (rule, (n, m)) in by_rule.iter().filter(|(_, (_, m))| *m > 0) {
        table.push_str(&format!("  {rule}: {m} of {n}\n"));
    }
    println!("{table}");
    if let Ok(path) = std::env::var("FOREMAIN_REDACTION_SUMMARY") {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .unwrap();
        writeln!(f, "### {name}\n\n```\n{table}```").unwrap();
    }
    assert!(
        missed <= baseline,
        "{missed} misses, more than the baseline {baseline}\n{table}"
    );
}

#[test]
fn the_gitleaks_corpus_is_measured_and_does_not_regress() {
    measure(
        "gitleaks/true-positives.json.gz",
        "gitleaks true positives (tuned against)",
        1017,
        1,
    );
}

#[test]
fn the_secretlint_corpus_is_measured_and_does_not_regress() {
    measure(
        "secretlint/snapshots.json.gz",
        "secretlint snapshots (tuned against)",
        186,
        0,
    );
}

#[test]
fn the_detect_secrets_corpus_is_measured_and_does_not_regress() {
    measure(
        "detect-secrets/test-cases.json.gz",
        "detect-secrets test cases (tuned against)",
        128,
        2,
    );
}

#[test]
fn the_nosey_parker_corpus_is_measured_and_does_not_regress() {
    measure(
        "noseyparker/examples.json.gz",
        "Nosey Parker examples (tuned against)",
        356,
        13,
    );
}

#[test]
fn the_veles_corpus_is_measured_and_does_not_regress() {
    measure(
        "veles/detector-tests.json.gz",
        "Veles detector tests (tuned against)",
        694,
        14,
    );
}

#[test]
fn the_titus_corpus_is_measured_and_does_not_regress() {
    measure(
        "titus/examples.json.gz",
        "Titus examples (tuned against)",
        222,
        6,
    );
}

#[test]
fn the_whispers_corpus_is_measured_and_does_not_regress() {
    measure(
        "whispers/fixtures.json.gz",
        "whispers fixtures (tuned against)",
        196,
        10,
    );
}

#[test]
fn the_betterleaks_corpus_is_measured_and_does_not_regress() {
    measure(
        "betterleaks/rule-tests.json.gz",
        "betterleaks rule tests new to gitleaks (tuned against)",
        513,
        2,
    );
}

#[test]
fn the_trivy_corpus_is_measured_and_does_not_regress() {
    measure(
        "trivy/secret-testdata.json.gz",
        "trivy secret test data (not tuned against)",
        47,
        6,
    );
}

#[test]
fn the_security_utilities_corpus_is_measured_and_does_not_regress() {
    measure(
        "security-utilities/examples.json.gz",
        "security-utilities examples (its patterns adopted)",
        380,
        2,
    );
}

/// The held-out half of trufflehog's detector pattern tests (design 39.6).
/// The data is fetched at test time by `tests/trufflehog-dump.sh`, which
/// clones trufflehog at a pinned commit and records what its detectors
/// report while their own tests run; it is used under trufflehog's own
/// licence (AGPL-3.0) and never committed or redistributed with foremAIn.
/// The test is ignored unless run with `--ignored`, so CI lists it as
/// skipped. Without `FOREMAIN_TRUFFLEHOG_DUMP` naming that record, it prints
/// that it was skipped and why; with it, a record that is missing, empty or
/// short of samples fails the test.
///
/// Each input with a result is a sample; its secrets are each result's
/// `Raw` of 8 or more characters found in the input. Not counted: `RawV2`
/// (it joins ids to secrets), a `Raw` that is a URL with no user part, and
/// a `Raw` that is the value of an identifying name (user, id, ikey, host,
/// account, email, domain, url, tenant, org). The split is by the SHA-256
/// of the input: first byte odd, held out; even, tuning. The rules were
/// tuned on the tuning half only (24 of 809 missed at the end; the rules
/// of #81 missed 140) and the held-out half was measured once, with the
/// rules frozen: 17 of 744 (the rules of #81: 115).
#[test]
#[ignore = "needs the trufflehog record: run tests/trufflehog-dump.sh, set FOREMAIN_TRUFFLEHOG_DUMP, and pass --ignored"]
fn the_trufflehog_held_out_half_is_measured() {
    use sha2::{Digest, Sha256};
    let Ok(path) = std::env::var("FOREMAIN_TRUFFLEHOG_DUMP") else {
        println!(
            "trufflehog: FOREMAIN_TRUFFLEHOG_DUMP is not set; run tests/trufflehog-dump.sh first"
        );
        return;
    };
    let ident = regex::Regex::new(
        r#"(?i)\b[\w.-]*(?:user|username|login|email|account|_id|id|ikey|host|domain|url|tenant|org)["']?\s*(?:=|:|=>)\s*["']?$"#,
    )
    .unwrap();
    let identifies = |text: &str, raw: &str| {
        text.match_indices(raw).all(|(i, _)| {
            let mut from = i.saturating_sub(60);
            while !text.is_char_boundary(from) {
                from += 1;
            }
            ident.is_match(&text[from..i])
        })
    };
    let mut samples: Vec<(String, Vec<String>)> = Vec::new();
    for line in std::fs::read_to_string(&path).unwrap().lines() {
        let v: serde_json::Value = serde_json::from_str(line).unwrap();
        let text = v["input"].as_str().unwrap().to_owned();
        let secrets: Vec<String> = v["raws"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|r| r.as_str())
            .filter(|r| !r.starts_with("V2:") && r.len() >= 8 && text.contains(r))
            .filter(|r| {
                !((r.starts_with("http://") || r.starts_with("https://")) && !r.contains('@'))
            })
            .filter(|r| !identifies(&text, r))
            .map(str::to_owned)
            .collect();
        if secrets.is_empty() {
            continue;
        }
        match samples.iter_mut().find(|(t, _)| *t == text) {
            Some((_, s)) => {
                for x in secrets {
                    if !s.contains(&x) {
                        s.push(x);
                    }
                }
            }
            None => samples.push((text, secrets)),
        }
    }
    let (mut held, mut tuning) = ((0, 0), (0, 0));
    for (text, secrets) in &samples {
        let out = foremain_core::redact::text(text);
        let missed = secrets.iter().any(|s| out.contains(s.as_str()));
        let half = if Sha256::digest(text.as_bytes())[0] % 2 == 1 {
            &mut held
        } else {
            &mut tuning
        };
        half.0 += 1;
        half.1 += usize::from(missed);
    }
    // A record that is empty or failed to fetch fails here, never passes
    // with nothing measured.
    assert!(
        held.0 >= 700 && tuning.0 >= 700,
        "the record at {path} holds {held:?} held-out and {tuning:?} tuning samples; \
         rerun tests/trufflehog-dump.sh"
    );
    println!(
        "trufflehog: held out {} of {} missed; tuning {} of {} missed",
        held.1, held.0, tuning.1, tuning.0
    );
    assert!(held.1 <= 17 && tuning.1 <= 24, "{held:?} {tuning:?}");
}

/// Same rule lineage: betterleaks' true-positive tests for the rules
/// gitleaks' set also has (MIT, `fixtures/betterleaks/LICENSE-MIT`, commit
/// 641211421c9808df44769a74a96f8f854f771a81), in
/// `fixtures/betterleaks/same-lineage-tests.json.gz`. Identifier and
/// `skipReport` rules are left out, and any input already in the gitleaks
/// or betterleaks sets. foremAIn's rules adopt gitleaks' set, which shares
/// these rules' lineage, so a low count here is weaker evidence than on an
/// independent set. Each sample is in a half by the SHA-256 of its input
/// (first byte odd, held out), assigned before any measurement. The
/// tuning half was measured first (0 of 294 missed, nothing tuned), then
/// the held-out half once: 2 of 293 (the rules of #81: 15 and 14).
#[test]
fn the_same_lineage_betterleaks_tests_are_measured() {
    let gz = std::fs::read(format!(
        "{}/tests/fixtures/betterleaks/same-lineage-tests.json.gz",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    let mut json = String::new();
    flate2::read::GzDecoder::new(&gz[..])
        .read_to_string(&mut json)
        .unwrap();
    let all: Vec<serde_json::Value> = serde_json::from_str(&json).unwrap();
    let (mut held, mut tuning) = ((0, 0), (0, 0));
    for s in &all {
        let text = s["text"].as_str().unwrap();
        let out = foremain_core::redact::text(text);
        let missed = s["secrets"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| out.contains(p.as_str().unwrap()));
        let half = if s["half"] == "held-out" {
            &mut held
        } else {
            &mut tuning
        };
        half.0 += 1;
        half.1 += usize::from(missed);
    }
    println!(
        "betterleaks same lineage: held out {} of {} missed; tuning {} of {} missed",
        held.1, held.0, tuning.1, tuning.0
    );
    assert_eq!((held.0, tuning.0), (293, 294));
    assert!(held.1 <= 2 && tuning.1 == 0, "{held:?} {tuning:?}");
}
