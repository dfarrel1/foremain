//! Parity with the `work` tool's YAML: every case in `fixtures/work-yaml/` was
//! produced by `work`'s own record structs and encoder settings (Go,
//! `gopkg.in/yaml.v3` 3.0.1, two-space indent), and foremAIn must produce the
//! same bytes.
//!
//! - `strings.json`: 1,700 strings (every ASCII character, indicator
//!   combinations, YAML 1.1 and 1.2 type look-alikes, line-break and Unicode
//!   edge cases, and 1,500 seeded random strings) written into a track's
//!   `notes` and `scope` and a completed record's `summary`.
//! - `records.json`: whole records with every field, zero times, zone offsets,
//!   fractional seconds and swept commits.
//! - `normalize.json`: hand-written files `work` reads and rewrites; the
//!   error cases are files `work` refuses to read.

use foremain_core::time::Timestamp;
use foremain_core::track::{Completed, SweepEntry, Track};
use serde_json::Value;

const TRACK_HEADER: &str = "name: t\nowner: alice\npicked_up_at: 2026-05-21T13:00:00Z\nlast_activity_at: 2026-05-21T14:30:05Z\n";
const COMPLETED_HEADER: &str = "name: c\nowner: alice\npicked_up_at: 2026-05-21T13:00:00Z\nreleased_at: 2026-05-21T14:30:05Z\n";

fn fixture(name: &str) -> Value {
    let path = format!(
        "{}/tests/fixtures/work-yaml/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    serde_json::from_str(&std::fs::read_to_string(&path).expect(&path)).expect("fixture is JSON")
}

fn t(s: &str) -> Timestamp {
    Timestamp::parse(s).expect("timestamp")
}

fn s(v: &Value, k: &str) -> String {
    v.get(k)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn list(v: &Value, k: &str) -> Vec<String> {
    v.get(k)
        .and_then(Value::as_array)
        .map_or_else(Vec::new, |a| {
            a.iter().map(|x| x.as_str().unwrap().to_owned()).collect()
        })
}

/// Go's JSON for a zero `time.Time` is `0001-01-01T00:00:00Z`.
fn time(v: &Value, k: &str) -> Timestamp {
    t(v.get(k).and_then(Value::as_str).unwrap())
}

fn sweeps(v: &Value) -> Vec<SweepEntry> {
    v.get("commits_swept")
        .and_then(Value::as_array)
        .map_or_else(Vec::new, |a| {
            a.iter()
                .map(|e| SweepEntry {
                    commit: s(e, "commit"),
                    annotation: s(e, "annotation"),
                    direction: s(e, "direction"),
                    note: s(e, "note"),
                    extra: Vec::new(),
                })
                .collect()
        })
}

fn track_from_json(v: &Value) -> Track {
    Track {
        name: s(v, "name"),
        owner: s(v, "owner"),
        picked_up_at: time(v, "picked_up_at"),
        last_activity_at: time(v, "last_activity_at"),
        scope: list(v, "scope"),
        status: s(v, "status"),
        eta: s(v, "eta"),
        notes: s(v, "notes"),
        cross_refs: list(v, "cross_refs"),
        cluster: s(v, "cluster"),
        commits_swept: sweeps(v),
        mode: s(v, "mode"),
        worktree_path: s(v, "worktree_path"),
        branch: s(v, "branch"),
        host: s(v, "host"),
        // Not in `work`'s records; empty fields are not written.
        party: String::new(),
        paths: Vec::new(),
        done_when: Vec::new(),
        extra: Vec::new(),
    }
}

fn completed_from_json(v: &Value) -> Completed {
    Completed {
        name: s(v, "name"),
        owner: s(v, "owner"),
        picked_up_at: time(v, "picked_up_at"),
        released_at: time(v, "released_at"),
        final_commit: s(v, "final_commit"),
        final_commits: list(v, "final_commits"),
        notes: s(v, "notes"),
        summary: s(v, "summary"),
        cluster: s(v, "cluster"),
        commits_swept: sweeps(v),
        party: String::new(),
        done_when: Vec::new(),
        extra: Vec::new(),
    }
}

#[test]
fn strings_serialize_exactly_as_work_writes_them() {
    let cases = fixture("strings.json");
    let cases = cases.as_array().unwrap();
    assert!(cases.len() >= 1700, "corpus shrank: {}", cases.len());
    let mut failures = Vec::new();
    for c in cases {
        let text = c["s"].as_str().unwrap();
        let track = Track {
            name: "t".into(),
            owner: "alice".into(),
            picked_up_at: t("2026-05-21T13:00:00Z"),
            last_activity_at: t("2026-05-21T14:30:05Z"),
            status: "active".into(),
            notes: text.into(),
            scope: vec![text.into(), "x".into()],
            ..Track::default()
        };
        let want = format!("{TRACK_HEADER}{}", c["track"].as_str().unwrap());
        if track.to_yaml() != want {
            failures.push(format!(
                "track {text:?}\n want {want:?}\n  got {:?}",
                track.to_yaml()
            ));
        }
        let done = Completed {
            name: "c".into(),
            owner: "alice".into(),
            picked_up_at: t("2026-05-21T13:00:00Z"),
            released_at: t("2026-05-21T14:30:05Z"),
            summary: text.into(),
            ..Completed::default()
        };
        let want = format!("{COMPLETED_HEADER}{}", c["completed"].as_str().unwrap());
        if done.to_yaml() != want {
            failures.push(format!(
                "completed {text:?}\n want {want:?}\n  got {:?}",
                done.to_yaml()
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} differ:\n{}",
        failures.len(),
        cases.len() * 2,
        failures
            .iter()
            .take(20)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}

#[test]
fn whole_records_serialize_exactly_as_work_writes_them() {
    for c in fixture("records.json").as_array().unwrap() {
        let want = c["want"].as_str().unwrap();
        let got = match c["kind"].as_str().unwrap() {
            "track" => track_from_json(&c["record"]).to_yaml(),
            _ => completed_from_json(&c["record"]).to_yaml(),
        };
        assert_eq!(got, want, "{}", c["record"]);
    }
}

#[test]
fn hand_written_files_normalize_exactly_as_work_rewrites_them() {
    for c in fixture("normalize.json").as_array().unwrap() {
        let name = c["name"].as_str().unwrap();
        let input = c["input"].as_str().unwrap().as_bytes();
        let got = match c["kind"].as_str().unwrap() {
            "track" => Track::parse(input).map(|r| r.to_yaml()),
            _ => Completed::parse(input).map(|r| r.to_yaml()),
        };
        if c.get("error").and_then(Value::as_bool) == Some(true) {
            assert!(got.is_err(), "{name}: work refuses this file; got {got:?}");
        } else {
            let got = got.unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(got, c["want"].as_str().unwrap(), "{name}");
        }
    }
}

/// The second test the design names for choosing the YAML crate: a record in
/// canonical form parses and serializes back to the same bytes.
#[test]
fn unchanged_records_round_trip_byte_for_byte() {
    let mut n = 0;
    let mut lossy = Vec::new();
    for c in fixture("strings.json").as_array().unwrap() {
        let text = c["s"].as_str().unwrap();
        let track = format!("{TRACK_HEADER}{}", c["track"].as_str().unwrap());
        let parsed = Track::parse(track.as_bytes());
        if parsed.as_ref().map(|p| p.notes.as_str()) != Ok(text) {
            // The Go encoder writes a multi-line value that starts with a
            // line break or a tab as a literal block that YAML readers
            // (Go's included) cannot read back as the same string. Such a
            // record cannot be in canonical form to begin with.
            lossy.push(text.to_owned());
            continue;
        }
        assert_eq!(parsed.unwrap().to_yaml(), track);
        let done = format!("{COMPLETED_HEADER}{}", c["completed"].as_str().unwrap());
        let parsed = Completed::parse(done.as_bytes()).unwrap_or_else(|e| panic!("{done:?}: {e}"));
        assert_eq!(parsed.to_yaml(), done);
        n += 2;
    }
    assert!(
        lossy
            .iter()
            .all(|s| s.starts_with(['\n', '\r', '\u{85}', '\u{2028}', '\u{2029}', '\t'])),
        "only multi-line values that start with a line break or a tab may fail to read back: {lossy:?}"
    );
    for c in fixture("records.json").as_array().unwrap() {
        let want = c["want"].as_str().unwrap();
        let got = match c["kind"].as_str().unwrap() {
            "track" => Track::parse(want.as_bytes()).unwrap().to_yaml(),
            _ => Completed::parse(want.as_bytes()).unwrap().to_yaml(),
        };
        assert_eq!(got, want);
        n += 1;
    }
    for c in fixture("normalize.json").as_array().unwrap() {
        if let Some(want) = c.get("want").and_then(Value::as_str) {
            let got = match c["kind"].as_str().unwrap() {
                "track" => Track::parse(want.as_bytes()).unwrap().to_yaml(),
                _ => Completed::parse(want.as_bytes()).unwrap().to_yaml(),
            };
            assert_eq!(got, want);
            n += 1;
        }
    }
    assert!(n > 3300, "{n}");
}
