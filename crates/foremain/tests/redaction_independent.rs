//! Design 39.6 and 39.5 C1: redaction measured on a corpus foremAIn did not
//! write. `fixtures/gitleaks/true-positives.json.gz` holds 1017 true
//! positives from 214 rules of gitleaks (MIT License, copyright Zachary
//! Rice; `fixtures/gitleaks/LICENSE-MIT`), at most five per rule, with the part
//! each rule calls the secret. They were taken from gitleaks commit
//! 5f6ec56cfa6f8c67648d863582c7ae2f206d5c1c: its rule generator
//! (`go run ./cmd/generate/config <out>`) was run with `utils.Validate`
//! writing each true positive and the secret its rule found; samples
//! whose secret is under 8 characters were left out. The file is gzipped
//! so the samples, which are made-up keys of real shapes, do not sit in
//! the tree as text.
//!
//! A miss is a sample whose secret is still in the output of
//! `redact::text`. foremAIn's rules were not tuned to this corpus; the test
//! holds the count at or below the measured baseline, so a change that
//! misses more fails, and prints the rules with misses.

use std::io::Read;

const BASELINE_MISSES: usize = 318;

#[test]
fn an_independent_corpus_is_measured_and_does_not_regress() {
    let gz = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/gitleaks/true-positives.json.gz"
    ))
    .unwrap();
    let mut json = String::new();
    flate2::read::GzDecoder::new(&gz[..])
        .read_to_string(&mut json)
        .unwrap();
    let samples: Vec<serde_json::Value> = serde_json::from_str(&json).unwrap();
    assert_eq!(samples.len(), 1017);
    let mut by_rule: std::collections::BTreeMap<&str, (usize, usize)> =
        std::collections::BTreeMap::new();
    let mut missed = 0;
    for s in &samples {
        let (rule, text, secret) = (
            s["rule"].as_str().unwrap(),
            s["text"].as_str().unwrap(),
            s["secret"].as_str().unwrap(),
        );
        let e = by_rule.entry(rule).or_default();
        e.0 += 1;
        if foremain_core::redact::text(text).contains(secret) {
            e.1 += 1;
            missed += 1;
        }
    }
    let rules_missing = by_rule.values().filter(|(_, m)| *m > 0).count();
    let mut table = format!(
        "independent corpus (gitleaks true positives): {missed} of {} samples missed; {rules_missing} of {} rules with a miss\n",
        samples.len(),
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
        writeln!(f, "### Independent corpus\n\n```\n{table}```").unwrap();
    }
    assert!(
        missed <= BASELINE_MISSES,
        "{missed} misses, more than the baseline {BASELINE_MISSES}\n{table}"
    );
}
