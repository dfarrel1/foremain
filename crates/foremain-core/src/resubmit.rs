//! The identical-resubmission rule (design 13.3): a job whose script is
//! byte-for-byte the script of a job that already failed is refused, unless
//! the submitter names what changed outside the script, in a reason no earlier
//! failed rerun of that script gave.
//!
//! One rule for every runner that queues jobs (a remote worker queue, a job
//! relay, a person's own submit script) and for `guard.inchworm`'s
//! `resubmission` stable lines. Pure: the caller reads the script and the
//! failure ledger and passes their contents in.
//!
//! - **Key**: the first 16 hex digits of the sha256 of the job script's
//!   bytes. The script carries its definition, its pinned commits and its
//!   inline inputs, so the same key means the same job.
//! - **Ledger**: a TSV file, one line per failed job, columns
//!   `time name key commits failure-fp exit submitter reason line-fps`
//!   (`commits` and `line-fps` comma-separated; `reason` is the rerun reason
//!   the job was submitted with, empty for a first run).
//! - **Rule**: a key in the ledger is refused, unless a reason of at least
//!   [`MIN_REASON_CHARS`] characters is given that no failed job with that key
//!   was submitted with.

use sha2::{Digest, Sha256};

/// Hex digits of the sha256 kept as the key.
pub const KEY_HEX: usize = 16;

/// The shortest rerun reason accepted, in characters.
pub const MIN_REASON_CHARS: usize = 12;

/// The key of a job script: the first [`KEY_HEX`] hex digits of the sha256
/// of its bytes.
pub fn job_key(script: &[u8]) -> String {
    let digest = Sha256::digest(script);
    let mut hex = String::with_capacity(64);
    for b in digest {
        hex.push_str(&format!("{b:02x}"));
    }
    hex.truncate(KEY_HEX);
    hex
}

/// One line of the failure ledger.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FailedJob {
    /// When it failed (RFC 3339).
    pub time: String,
    /// The job's name.
    pub name: String,
    /// Its script's key ([`job_key`]).
    pub key: String,
    /// The commits the script checks out.
    pub commits: Vec<String>,
    /// Fingerprint of its normalized failure tail.
    pub failure_fp: String,
    /// Its exit status, as written.
    pub exit: String,
    /// The session or person that submitted it.
    pub submitter: String,
    /// The rerun reason it was submitted with; empty for a first run.
    pub reason: String,
    /// Fingerprints of the failure tail's lines.
    pub line_fps: Vec<String>,
}

fn list(field: &str) -> Vec<String> {
    field
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Parse the ledger. A line with fewer than six columns, a blank line, or a
/// `#` comment is skipped; missing trailing columns read as empty.
pub fn parse_ledger(text: &str) -> Vec<FailedJob> {
    text.lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .filter_map(|l| {
            let f: Vec<&str> = l.trim_end_matches('\r').split('\t').collect();
            if f.len() < 6 {
                return None;
            }
            let get = |i: usize| f.get(i).copied().unwrap_or("").to_owned();
            Some(FailedJob {
                time: get(0),
                name: get(1),
                key: get(2),
                commits: list(&get(3)),
                failure_fp: get(4),
                exit: get(5),
                submitter: get(6),
                reason: get(7),
                line_fps: list(&get(8)),
            })
        })
        .collect()
}

/// The ledger line for a failed job (no trailing newline). Tabs and line
/// breaks inside a field become spaces.
pub fn ledger_line(job: &FailedJob) -> String {
    let clean = |s: &str| one_line(s);
    [
        clean(&job.time),
        clean(&job.name),
        clean(&job.key),
        clean(&job.commits.join(",")),
        clean(&job.failure_fp),
        clean(&job.exit),
        clean(&job.submitter),
        clean(&job.reason),
        clean(&job.line_fps.join(",")),
    ]
    .join("\t")
}

/// The failed jobs with this key, in ledger order.
pub fn failed_with_key<'a>(ledger: &'a [FailedJob], key: &str) -> Vec<&'a FailedJob> {
    ledger.iter().filter(|j| j.key == key).collect()
}

/// A reason on one line: tabs and line breaks become spaces, ends trimmed.
pub fn one_line(s: &str) -> String {
    s.replace(['\t', '\n', '\r'], " ").trim().to_owned()
}

/// Why a submission is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// The script is identical to failed jobs, and no reason was given.
    Identical {
        /// The failed jobs with this key, in ledger order.
        failed: Vec<FailedJob>,
    },
    /// The reason is shorter than [`MIN_REASON_CHARS`].
    ReasonTooShort {
        /// The reason, on one line.
        reason: String,
    },
    /// A failed job with this key was submitted with the same reason.
    ReasonReused {
        /// The reason, on one line.
        reason: String,
        /// The failed job that gave it.
        job: String,
    },
}

impl Refused {
    /// One paragraph naming why, and what to do instead.
    pub fn text(&self, key: &str) -> String {
        match self {
            Refused::Identical { failed } => {
                let mut s = format!(
                    "The job script is identical (definition, commits and inputs: key {key}) to {} job(s) that already failed:\n",
                    failed.len()
                );
                for j in failed {
                    s.push_str(&format!(
                        "  {}  {}  exit {}  failure {}{}\n",
                        j.time,
                        j.name,
                        j.exit,
                        j.failure_fp,
                        if j.reason.is_empty() {
                            String::new()
                        } else {
                            format!("  (rerun because: {})", j.reason)
                        }
                    ));
                }
                s.push_str(
                    "Change what failed (the commit, the inputs or the script), probe the failing step alone in seconds, and submit the changed script.\nIf something outside the script changed, give a rerun reason that names it.",
                );
                s
            }
            Refused::ReasonTooShort { reason } => format!(
                "The rerun reason \"{reason}\" is too short to say what changed: name it ({MIN_REASON_CHARS} characters or more)."
            ),
            Refused::ReasonReused { reason, job } => format!(
                "The rerun reason \"{reason}\" was given for {job}, which then failed: name what changed since."
            ),
        }
    }
}

/// Decide a submission of a script with `key` against the failure ledger.
/// `Ok(None)`: the key has never failed. `Ok(Some(reason))`: a rerun of a
/// failed key, accepted with this reason (on one line). `Err`: refused.
pub fn check(
    ledger: &[FailedJob],
    key: &str,
    reason: Option<&str>,
) -> Result<Option<String>, Refused> {
    let failed = failed_with_key(ledger, key);
    if failed.is_empty() {
        return Ok(None);
    }
    let Some(reason) = reason else {
        return Err(Refused::Identical {
            failed: failed.into_iter().cloned().collect(),
        });
    };
    let reason = one_line(reason);
    if reason.chars().count() < MIN_REASON_CHARS {
        return Err(Refused::ReasonTooShort { reason });
    }
    if let Some(j) = failed.iter().find(|j| j.reason == reason) {
        return Err(Refused::ReasonReused {
            reason,
            job: j.name.clone(),
        });
    }
    Ok(Some(reason))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCRIPT: &[u8] = b"#!/bin/bash\ngit checkout -q 7bf76e4a\ncargo test\n";

    fn ledger(key: &str) -> String {
        format!(
            "# failures\n2026-01-02T16:05:00Z\tjob-1\t{key}\t7bf76e4a\tabc\t1\tsess-a\t\tdef\n\
2026-01-02T17:05:00Z\tjob-2\t{key}\t7bf76e4a,0123456\tabc\t101\tsess-b\tthe host was rebuilt\tdef,ghi\n\
short\tline\n\
2026-01-02T18:00:00Z\tother\tffffffffffffffff\t\tx\t1\n"
        )
    }

    #[test]
    fn key_is_the_first_16_hex_of_sha256() {
        // sha256 of the empty input.
        assert_eq!(job_key(b""), "e3b0c44298fc1c14");
        let k = job_key(SCRIPT);
        assert_eq!(k.len(), 16);
        assert!(k.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_ne!(k, job_key(b"#!/bin/bash\ncargo test -- --test-threads 1\n"));
    }

    #[test]
    fn ledger_parses_and_round_trips() {
        let k = job_key(SCRIPT);
        let rows = parse_ledger(&ledger(&k));
        assert_eq!(rows.len(), 3, "comment and short line skipped");
        assert_eq!(rows[1].commits, vec!["7bf76e4a", "0123456"]);
        assert_eq!(rows[1].line_fps, vec!["def", "ghi"]);
        assert_eq!(rows[1].reason, "the host was rebuilt");
        assert_eq!(rows[2].submitter, "", "missing trailing columns are empty");
        let again = parse_ledger(&ledger_line(&rows[1]));
        assert_eq!(again, vec![rows[1].clone()]);
        let mut odd = rows[0].clone();
        odd.reason = "a\tb\nc".into();
        assert_eq!(parse_ledger(&ledger_line(&odd))[0].reason, "a b c");
    }

    #[test]
    fn the_rule() {
        let k = job_key(SCRIPT);
        let rows = parse_ledger(&ledger(&k));
        // A key that never failed.
        assert_eq!(check(&rows, &job_key(b"new"), None), Ok(None));
        // Identical, no reason.
        match check(&rows, &k, None) {
            Err(Refused::Identical { failed }) => {
                assert_eq!(failed.len(), 2);
                let t = Refused::Identical { failed }.text(&k);
                assert!(
                    t.contains("job-1") && t.contains("job-2") && t.contains(&k),
                    "{t}"
                );
            }
            other => panic!("{other:?}"),
        }
        // Too short, counted in characters after trimming.
        assert_eq!(
            check(&rows, &k, Some("  retry it  ")),
            Err(Refused::ReasonTooShort {
                reason: "retry it".into()
            })
        );
        assert!(check(&rows, &k, Some("ääääääääääää")).is_ok());
        // Reused by an earlier failed rerun.
        assert_eq!(
            check(&rows, &k, Some("the host was\nrebuilt")),
            Err(Refused::ReasonReused {
                reason: "the host was rebuilt".into(),
                job: "job-2".into()
            })
        );
        // A new reason.
        assert_eq!(
            check(&rows, &k, Some("the upstream fix merged")),
            Ok(Some("the upstream fix merged".into()))
        );
    }
}
