//! Code claims (design 29.5): "X does Y", cited as `path:line` with the
//! cited text quoted, re-read at the current commit. A claim stands only
//! while the cited lines still say what it quotes. A claim that fails a
//! second time puts a hold on the repo: the session re-reads and re-plans
//! (rewrites or drops the claim) before it tells the person.
//!
//! The form, one per line, anywhere in a reply, PR text or track record:
//!
//! ```text
//! code: crates/foremain-core/src/verify.rs:42 `if state.fails >= MAX_FAILS` releases the turn after three failures
//! code: src/auth.rs:10-14 `fn check_token` rejects expired tokens
//! ```
//!
//! The quote is matched with whitespace runs collapsed, inside the cited
//! line range.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Failures of one claim after which it holds the repo.
pub const REPLAN_AFTER: u32 = 2;

/// One code claim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Claim {
    /// The claim line as written, trimmed.
    pub text: String,
    /// Repository-relative path.
    pub path: String,
    /// First cited line, 1-based.
    pub start: usize,
    /// Last cited line, inclusive.
    pub end: usize,
    /// The quoted text the cited lines must contain.
    pub quote: String,
    /// What the claim says the code does.
    pub says: String,
}

impl Claim {
    /// The claim's identity across runs: its path, quote and statement, not
    /// its line numbers, so a claim re-cited after the code moved is the
    /// same claim.
    pub fn key(&self) -> String {
        format!(
            "{}\u{1f}{}\u{1f}{}",
            self.path,
            collapse(&self.quote),
            collapse(&self.says)
        )
    }
}

/// A `code:` line that does not have the claim form, with why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Malformed {
    /// The line as written.
    pub text: String,
    /// What is missing.
    pub why: String,
}

fn collapse(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Parse one `path:line[-line]` citation.
pub fn parse_cite(cite: &str) -> Option<(String, usize, usize)> {
    let (path, lines) = cite.rsplit_once(':')?;
    let (a, b) = lines.split_once('-').unwrap_or((lines, lines));
    let (start, end) = (a.parse::<usize>().ok()?, b.parse::<usize>().ok()?);
    if path.is_empty() || start == 0 || end < start || path.starts_with('/') {
        return None;
    }
    Some((path.to_owned(), start, end))
}

/// Every `code:` line in `text` (after an optional list marker), parsed.
pub fn parse(text: &str) -> (Vec<Claim>, Vec<Malformed>) {
    let mut claims = Vec::new();
    let mut bad = Vec::new();
    for line in text.lines() {
        let t = line.trim().trim_start_matches(['-', '*']).trim_start();
        let Some(rest) = t.strip_prefix("code:") else {
            continue;
        };
        let rest = rest.trim();
        let malformed = |why: &str| Malformed {
            text: t.to_owned(),
            why: why.to_owned(),
        };
        let Some((cite, after)) = rest.split_once(char::is_whitespace) else {
            bad.push(malformed("no quoted text after the citation"));
            continue;
        };
        let Some((path, start, end)) = parse_cite(cite) else {
            bad.push(malformed(
                "the citation is not a repository path and line, path:line or path:start-end",
            ));
            continue;
        };
        let after = after.trim_start();
        let quoted = after
            .strip_prefix('`')
            .and_then(|q| q.split_once('`'))
            .filter(|(q, _)| !q.trim().is_empty());
        let Some((quote, says)) = quoted else {
            bad.push(malformed(
                "no quoted text: put the code the claim rests on in backquotes after the citation",
            ));
            continue;
        };
        if says.trim().is_empty() {
            bad.push(malformed(
                "no statement after the quote: say what the code does",
            ));
            continue;
        }
        claims.push(Claim {
            text: t.to_owned(),
            path,
            start,
            end,
            quote: quote.to_owned(),
            says: says.trim().to_owned(),
        });
    }
    (claims, bad)
}

/// Why a claim does not stand at the commit read, or `None` when it does.
/// `file` is the cited file's text at that commit, `None` when it is not
/// there.
pub fn check(c: &Claim, file: Option<&str>) -> Option<String> {
    let Some(file) = file else {
        return Some(format!("{} does not exist at this commit", c.path));
    };
    let lines: Vec<&str> = file.lines().collect();
    if c.end > lines.len() {
        return Some(format!(
            "{} has {} lines; the claim cites {}-{}",
            c.path,
            lines.len(),
            c.start,
            c.end
        ));
    }
    let cited = collapse(&lines[c.start - 1..c.end].join("\n"));
    if cited.contains(&collapse(&c.quote)) {
        return None;
    }
    let found = lines
        .iter()
        .enumerate()
        .find(|(_, l)| collapse(l).contains(&collapse(&c.quote)))
        .map(|(i, _)| i + 1);
    Some(match found {
        Some(n) => format!(
            "lines {}-{} of {} no longer contain the quoted text; it is now at line {n}",
            c.start, c.end, c.path
        ),
        None => format!(
            "lines {}-{} of {} no longer contain the quoted text, and the file no longer has it anywhere",
            c.start, c.end, c.path
        ),
    })
}

/// Failure counts per claim in one repo, kept between runs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Counts {
    /// Claim key → consecutive failures.
    #[serde(default)]
    pub fails: BTreeMap<String, u32>,
    /// Claim key → the claim text, for the hold message.
    #[serde(default)]
    pub text: BTreeMap<String, String>,
}

impl Counts {
    /// Claims that failed [`REPLAN_AFTER`] times or more: the hold.
    pub fn held(&self) -> Vec<&str> {
        self.fails
            .iter()
            .filter(|(_, n)| **n >= REPLAN_AFTER)
            .filter_map(|(k, _)| self.text.get(k).map(String::as_str))
            .collect()
    }

    /// Record one check run: each failed claim's count rises; a passing
    /// claim's resets. A run in which every claim stands clears the record,
    /// which is how a hold ends: the claim was rewritten or dropped.
    /// Returns the claims that reached the hold in this run.
    pub fn record(&mut self, results: &[(&Claim, bool)]) -> Vec<String> {
        if results.iter().all(|(_, ok)| *ok) {
            *self = Counts::default();
            return Vec::new();
        }
        let mut held = Vec::new();
        for (c, ok) in results {
            let k = c.key();
            if *ok {
                self.fails.remove(&k);
                self.text.remove(&k);
                continue;
            }
            let n = self.fails.entry(k.clone()).or_insert(0);
            *n += 1;
            if *n >= REPLAN_AFTER {
                held.push(c.text.clone());
            }
            self.text.insert(k, c.text.clone());
        }
        held
    }
}

/// The message for a claim that failed again.
pub fn replan_text(claim: &str) -> String {
    format!(
        "this claim has now failed {REPLAN_AFTER} times: {claim}\nwhy: re-running the same claim does not change the code; a claim that fails twice means the plan rests on something that is not true.\nfix: stop retrying. Re-read the cited file around those lines, re-plan, then rewrite the claim to what the code does now or drop it, and run foremain code-claims check until it passes. Until then foremain asks raise is refused, so the person is not told something unchecked."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "fn a() {}\nfn check_token(t: &T) -> bool {\n    t.expires_at > now()\n}\n";

    fn one(line: &str) -> Claim {
        let (c, b) = parse(line);
        assert!(b.is_empty(), "{b:?}");
        c.into_iter().next().unwrap()
    }

    #[test]
    fn parses_the_form() {
        let c = one("- code: src/auth.rs:2-3 `t.expires_at > now()` rejects expired tokens");
        assert_eq!((c.path.as_str(), c.start, c.end), ("src/auth.rs", 2, 3));
        assert_eq!(c.quote, "t.expires_at > now()");
        assert_eq!(c.says, "rejects expired tokens");
        let c = one("code: a.rs:7 `x` y");
        assert_eq!((c.start, c.end), (7, 7));
    }

    #[test]
    fn malformed_lines_say_why() {
        for (line, why) in [
            ("code: src/a.rs `x` y", "path:line"),
            ("code: src/a.rs:3 does things", "backquotes"),
            ("code: src/a.rs:3 `x`", "say what the code does"),
            ("code: /abs/a.rs:3 `x` y", "path:line"),
            ("code: a.rs:5-2 `x` y", "path:line"),
        ] {
            let (c, b) = parse(line);
            assert!(c.is_empty(), "{line}");
            assert!(b[0].why.contains(why), "{line}: {}", b[0].why);
        }
        assert_eq!(parse("not a claim\ncodes: x").0.len(), 0);
    }

    #[test]
    fn a_claim_stands_while_the_cited_lines_say_it() {
        let c = one("code: src/auth.rs:2-3 `t.expires_at   > now()` rejects expired tokens");
        assert_eq!(check(&c, Some(FILE)), None, "whitespace collapsed");
        let moved = format!("\n\n{FILE}");
        let why = check(&c, Some(&moved)).unwrap();
        assert!(why.contains("now at line 5"), "{why}");
        let gone = FILE.replace("t.expires_at > now()", "true");
        assert!(
            check(&c, Some(&gone))
                .unwrap()
                .contains("no longer has it anywhere")
        );
        assert!(check(&c, None).unwrap().contains("does not exist"));
        let far = one("code: src/auth.rs:9 `x` y");
        assert!(check(&far, Some(FILE)).unwrap().contains("has 4 lines"));
    }

    #[test]
    fn the_second_failure_holds_and_a_clean_run_clears() {
        let c = one("code: a.rs:1 `x` does y");
        let d = one("code: b.rs:1 `z` does w");
        let mut s = Counts::default();
        assert_eq!(s.record(&[(&c, false), (&d, true)]).len(), 0);
        assert_eq!(s.held().len(), 0);
        let held = s.record(&[(&c, false), (&d, true)]);
        assert_eq!(held, vec![c.text.clone()]);
        assert_eq!(s.held(), vec![c.text.as_str()]);
        // Re-cited at another line: still the same claim.
        let moved = one("code: a.rs:9 `x` does y");
        assert_eq!(moved.key(), c.key());
        // Rewritten or dropped, everything stands: the hold ends.
        assert_eq!(s.record(&[(&d, true)]).len(), 0);
        assert_eq!(s, Counts::default());
    }

    #[test]
    fn a_pass_in_between_resets_that_claim() {
        let c = one("code: a.rs:1 `x` does y");
        let d = one("code: b.rs:1 `z` does w");
        let mut s = Counts::default();
        s.record(&[(&c, false), (&d, false)]);
        s.record(&[(&c, true), (&d, false)]);
        assert_eq!(s.held(), vec![d.text.as_str()]);
        assert!(!s.fails.contains_key(&c.key()));
    }

    #[test]
    fn replan_text_has_what_why_fix() {
        let t = replan_text("code: a.rs:1 `x` y");
        assert!(t.contains("why:") && t.contains("fix:") && t.contains("stop retrying"));
    }
}
