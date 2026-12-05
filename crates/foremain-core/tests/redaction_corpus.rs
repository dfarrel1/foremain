//! The redaction corpus (design 39.4): every credential and personal-data
//! sample is withheld, and no benign text is changed.
//!
//! The table of misses per category is printed; with
//! `FOREMAIN_REDACTION_SUMMARY=<file>` set it is also appended to that file
//! (CI appends it to the job summary).

use foremain_core::redact::{self, corpus};

fn report(name: &str, table: &str) {
    println!("{name}\n{table}");
    if let Ok(path) = std::env::var("FOREMAIN_REDACTION_SUMMARY") {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .unwrap();
        writeln!(f, "### {name}\n\n{table}").unwrap();
    }
}

#[test]
fn every_sample_is_withheld_and_no_benign_text_changes() {
    let samples = corpus::samples();
    let tallies = corpus::measure(redact::text, &samples);
    let fp = corpus::false_positives(redact::text);
    let benign = corpus::benign().len();
    report(
        "redact::text over the corpus",
        &corpus::table(&tallies, fp.len(), benign),
    );
    let missed: Vec<_> = tallies.iter().filter(|t| t.misses > 0).collect();
    assert!(missed.is_empty(), "misses: {missed:#?}");
    assert!(fp.is_empty(), "benign texts changed: {fp:#?}");
}

/// Bus messages go through [`redact::message`], which reads a message that
/// is one JSON object string by string: the corpus must hold there too.
#[test]
fn messages_withhold_every_sample_as_text_does() {
    let samples = corpus::samples();
    let tallies = corpus::measure(|s| redact::message(s, true), &samples);
    let missed: Vec<_> = tallies.iter().filter(|t| t.misses > 0).collect();
    assert!(missed.is_empty(), "misses: {missed:#?}");
    let fp = corpus::false_positives(|s| redact::message(s, true));
    assert!(fp.is_empty(), "benign texts changed: {fp:#?}");
}

#[test]
fn secrets_alone_withholds_every_credential_and_keeps_personal_text() {
    let samples = corpus::samples();
    let creds: Vec<_> = samples
        .iter()
        .filter(|s| s.class == corpus::Class::Credential)
        .cloned()
        .collect();
    let tallies = corpus::measure(redact::secrets, &creds);
    let missed: Vec<_> = tallies.iter().filter(|t| t.misses > 0).collect();
    assert!(missed.is_empty(), "misses: {missed:#?}");
    assert_eq!(corpus::false_positives(redact::secrets), Vec::new());
}

#[test]
fn the_corpus_is_the_same_every_run_and_covers_every_category() {
    assert_eq!(corpus::samples(), corpus::samples());
    let tallies = corpus::measure(ToOwned::to_owned, &corpus::samples());
    // The identity function misses everything: the needles are in the texts.
    assert!(tallies.iter().all(|t| t.misses == t.samples));
    let cats: Vec<_> = tallies.iter().map(|t| t.category).collect();
    for c in [
        "aws-access-key-id",
        "aws-secret-access-key",
        "github-token",
        "gitlab-token",
        "slack-token",
        "model-api-key",
        "google-api-key",
        "stripe-key",
        "npm-token",
        "private-key",
        "jwt",
        "bearer-token",
        "url-password",
        "password-assignment",
        "email",
        "home-path",
    ] {
        assert!(cats.contains(&c), "{c} has no samples");
    }
}
