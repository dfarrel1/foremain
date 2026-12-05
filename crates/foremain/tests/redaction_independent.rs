//! Design 39.6 and 39.5 C1: redaction measured on two corpora foremAIn did
//! not write, beside its own (`crates/foremain-core/tests/redaction_corpus.rs`).
//!
//! - `fixtures/gitleaks/true-positives.json.gz`: 1017 true positives from
//!   214 rules of gitleaks (MIT License, copyright Zachary Rice;
//!   `fixtures/gitleaks/LICENSE-MIT`), at most five per rule, with the part
//!   each rule calls the secret, taken from gitleaks commit
//!   5f6ec56cfa6f8c67648d863582c7ae2f206d5c1c by running its rule
//!   generator (`go run ./cmd/generate/config <out>`) with `utils.Validate`
//!   writing each true positive and the secret its rule found. foremAIn's
//!   rules were tuned against this set.
//! - `fixtures/noseyparker/examples.json.gz`: 355 examples of the 163
//!   rules in the `secret` category of Nosey Parker (Apache License 2.0,
//!   `fixtures/noseyparker/LICENSE-APACHE` and `NOTICE.txt`), commit
//!   2e6e7f36ce36619852532bbe698d8cb7a26d2da7, each with every part its
//!   rule's capture groups find (a rule for a connection string captures
//!   the user, the password and the host). Examples whose captured parts
//!   are all references (`$VAR`, `%VAR%`, `#{...}`) are left out: they are
//!   not credentials, and foremAIn keeps references by design. foremAIn's
//!   rules were not tuned against this set.
//!
//! Samples whose secret is under 8 characters are left out of both. The
//! files are gzipped so the samples, made-up keys of real shapes, do not
//! sit in the tree as text. A miss is a sample whose secret is still in
//! the output of `redact::text`; for a sample with several captured parts,
//! one whose every part is still there (the user name and host of a
//! connection string are kept by design; the password is not). Each test holds its count at or below the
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
        let parts: Vec<&str> = match s["secrets"].as_array() {
            Some(a) => a.iter().map(|p| p.as_str().unwrap()).collect(),
            None => vec![s["secret"].as_str().unwrap()],
        };
        let e = by_rule.entry(rule).or_default();
        e.0 += 1;
        let out = foremain_core::redact::text(text);
        if parts.iter().all(|p| out.contains(p)) {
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
        3,
    );
}

#[test]
fn the_nosey_parker_corpus_is_measured_and_does_not_regress() {
    measure(
        "noseyparker/examples.json.gz",
        "Nosey Parker examples (not tuned against)",
        355,
        46,
    );
}
