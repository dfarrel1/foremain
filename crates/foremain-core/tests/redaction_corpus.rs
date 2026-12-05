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

/// The rules leave foremAIn's own prose alone: over the design document,
/// the README, the team end-to-end guide and the changelog, at most three
/// lines change (the three lines of design 39.6 that list credential
/// forms as examples).
#[test]
fn foremains_own_documents_are_left_alone() {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let (mut lines, mut changed) = (0, Vec::new());
    for f in [
        "docs/design.md",
        "README.md",
        "docs/team-e2e.md",
        "CHANGELOG.md",
    ] {
        let text = std::fs::read_to_string(format!("{root}/{f}")).unwrap();
        for l in text.lines() {
            lines += 1;
            if redact::secrets(l) != l {
                changed.push(format!("{f}: {l}"));
            }
        }
    }
    report(
        "foremAIn's own documents",
        &format!("{} of {lines} lines changed\n", changed.len()),
    );
    assert!(lines > 1000, "the documents were not read");
    assert!(changed.len() <= 3, "lines changed: {changed:#?}");
}

/// Most UUIDs are identifiers. `fixtures/uuid-logs.txt` is 400 entries of
/// ordinary log and config output (request, trace, session, user, client,
/// token, key, order and job ids, `X-Request-ID`, Kubernetes uids), made by
/// a seeded generator; redaction changes none of them. A UUID after a
/// credential name or a vendor whose UUIDs are credentials is withheld.
#[test]
fn uuids_that_identify_are_kept_and_uuid_credentials_are_withheld() {
    let logs = include_str!("fixtures/uuid-logs.txt");
    let changed: Vec<&str> = logs.lines().filter(|l| redact::secrets(l) != *l).collect();
    println!(
        "UUID log lines changed: {} of {}",
        changed.len(),
        logs.lines().count()
    );
    assert!(changed.is_empty(), "{changed:#?}");
    let u = "824fef2e-8faa-16ab-381c-ebf454d288ac";
    for line in [
        format!("HEROKU_API_KEY={u}"),
        format!("cypress = \"{u}\""),
        format!("postmark: \"{u}\""),
        format!("api_key: {u}"),
        format!("SNYK_TOKEN={u}"),
    ] {
        assert!(!redact::secrets(&line).contains(u), "{line}");
    }
}
