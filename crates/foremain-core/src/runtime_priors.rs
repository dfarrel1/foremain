//! The runtime priors catalog (design 44): what agent runtimes, the tools
//! around them and our own orchestration layer are known to do, kept as
//! tested data. Each entry names the version it was seen on and when it was
//! last checked; an entry with a canary is re-checked by `foremain canary
//! run`, and an entry is trusted less as its last check ages.
//!
//! The catalog ships as `priors/runtime-priors.json`, schema
//! `runtime-priors.v1`. Pure: no I/O, dates come in as arguments.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::time::days_from_civil;

/// On-disk schema version.
pub const SCHEMA_VERSION: u32 = 1;

/// The catalog this release ships.
pub const BUNDLED: &str = include_str!("../../../priors/runtime-priors.json");

/// Days after its last check that a vendor component's entry is stale.
pub const RECHECK_VENDOR_DAYS: u32 = 14;

/// Days after its last check that an entry of our own component is stale.
pub const RECHECK_OWN_DAYS: u32 = 30;

/// Days for an entry's prior weight to halve.
pub const HALF_LIFE_DAYS: f64 = 30.0;

/// The factor an entry's weight takes when its component's version changed
/// since the entry was verified.
pub const VERSION_DROP: f64 = 0.25;

/// The catalog file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Catalog {
    /// On-disk schema version (`1`).
    pub schema_version: u32,
    /// Every component an entry names.
    pub components: Vec<Component>,
    /// The behaviours.
    pub entries: Vec<Entry>,
}

/// A component that exhibits behaviours: an agent CLI, a specification, a
/// terminal multiplexer, or a part of our own orchestration layer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Component {
    /// Its name, as entries give it (`claude-code`, `tmux`, `relay`).
    pub name: String,
    /// Who changes it.
    pub owner: Owner,
    /// Days after its last check that an entry is stale [default: 14 for a
    /// vendor component, 30 for our own].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recheck_days: Option<u32>,
}

/// Who changes a component.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Owner {
    /// A vendor: it can change with any release, or on the server side.
    Vendor,
    /// Our own layer: it changes with our commits.
    Own,
}

/// One behaviour.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    /// The behaviour ID (`A2`): a layer letter and a number. Several entries
    /// can share one.
    pub id: String,
    /// The component that exhibits it.
    pub component: String,
    /// The version it was seen on: CLI version, model id, specification
    /// revision, or our own component's version. Absent when never observed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_on: Option<String>,
    /// UTC date (`YYYY-MM-DD`) of the last check that confirmed it. Absent
    /// when never checked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified_at: Option<String>,
    /// How that check was made.
    pub verified_by: VerifiedBy,
    /// The behaviour, one sentence.
    pub claim: String,
    /// The canary that checks it, when it can be exercised cheaply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canary: Option<String>,
    /// Its state as last written: `drifted` when a canary failed.
    pub state: State,
}

/// How an entry was last confirmed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum VerifiedBy {
    /// Read from the vendor's documentation or source, or a public report.
    Doc,
    /// Counted from records.
    Measured,
    /// A canary passed.
    Canary,
    /// Expected, not checked.
    Inferred,
}

/// An entry's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum State {
    /// Checked within its component's re-check interval.
    Current,
    /// Past its re-check interval, or never checked.
    Stale,
    /// A canary failed, or an observation contradicted it.
    Drifted,
}

impl State {
    /// Its name in the catalog.
    pub fn as_str(self) -> &'static str {
        match self {
            State::Current => "current",
            State::Stale => "stale",
            State::Drifted => "drifted",
        }
    }
}

/// What kind of check a canary makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Exercises the component itself, in a throwaway directory or pane.
    Active,
    /// Reads the component's own recent records.
    Passive,
    /// Checks our own layer's contract.
    SelfCheck,
}

impl Kind {
    /// Its name in listings.
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Active => "active",
            Kind::Passive => "passive",
            Kind::SelfCheck => "self",
        }
    }
}

/// A canary foremAIn can run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Canary {
    /// Its name, as entries give it.
    pub name: &'static str,
    /// The behaviour ID it checks.
    pub behaviour: &'static str,
    /// What kind of check.
    pub kind: Kind,
    /// What it asserts, in words.
    pub asserts: &'static str,
}

/// Every canary foremAIn can run.
pub const CANARIES: &[Canary] = &[
    Canary {
        name: "a1-pane-shell-after-exit",
        behaviour: "A1",
        kind: Kind::Active,
        asserts: "after the agent CLI exits in a throwaway tmux pane, the pane's foreground command is the shell",
    },
    Canary {
        name: "a2-resume-keeps-id",
        behaviour: "A2",
        kind: Kind::Active,
        asserts: "a headless session resumed with --resume reports the same session id (two short turns on the cheapest model)",
    },
    Canary {
        name: "a6-usage-limit-record",
        behaviour: "A6",
        kind: Kind::Passive,
        asserts: "the newest usage-limit record in the transcripts has error rate_limit, a numeric quotaLimits.resetsAt and text naming the limit",
    },
    Canary {
        name: "r4-long-job-held",
        behaviour: "R4",
        kind: Kind::SelfCheck,
        asserts: "foremain inchworm check holds a long job whose class failed with no recorded fix, and names the failure",
    },
    Canary {
        name: "r7-pool-tools",
        behaviour: "R7",
        kind: Kind::SelfCheck,
        asserts: "every host of each declared pool has the pool's tools (needs a pools file)",
    },
];

/// The canary named `name`.
pub fn canary(name: &str) -> Option<&'static Canary> {
    CANARIES.iter().find(|c| c.name == name)
}

/// A canary's result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// The entry's claim held.
    Pass,
    /// The claim did not hold: the entry has drifted.
    Fail,
    /// The canary could not run here (a tool, record or file is missing).
    Skip,
}

impl Verdict {
    /// Its name in output.
    pub fn as_str(self) -> &'static str {
        match self {
            Verdict::Pass => "pass",
            Verdict::Fail => "fail",
            Verdict::Skip => "skip",
        }
    }
}

/// One canary run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    /// The canary's name.
    pub canary: String,
    /// Its result.
    pub verdict: Verdict,
    /// What it saw, in words: the value behind a failure, or why it skipped.
    pub observed: String,
    /// The component version it ran against, when it could tell.
    pub version: Option<String>,
}

/// Days since 1970-01-01 of a `YYYY-MM-DD` date.
pub fn date_days(text: &str) -> Option<i64> {
    let bytes = text.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    let num = |range: std::ops::Range<usize>| -> Option<i64> {
        let part = text.get(range)?;
        if !part.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        part.parse().ok()
    };
    let (year, month, day) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let days_in = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        2 => 28,
        _ => return None,
    };
    if day < 1 || day > days_in {
        return None;
    }
    Some(days_from_civil(year, month, day))
}

/// Read and validate a catalog.
pub fn parse(text: &str) -> Result<Catalog, String> {
    let c: Catalog = serde_json::from_str(text).map_err(|e| format!("runtime priors: {e}"))?;
    let problems = c.validate();
    if problems.is_empty() {
        Ok(c)
    } else {
        Err(format!("runtime priors: {}", problems.join("; ")))
    }
}

fn is_behaviour_id(id: &str) -> bool {
    let mut chars = id.chars();
    chars.next().is_some_and(|c| c.is_ascii_uppercase())
        && id.len() > 1
        && chars.all(|c| c.is_ascii_digit())
}

impl Catalog {
    /// Every problem with the catalog, in words; empty when it is sound.
    pub fn validate(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.schema_version != SCHEMA_VERSION {
            out.push(format!(
                "schema_version {} (this build reads {SCHEMA_VERSION})",
                self.schema_version
            ));
        }
        for (i, c) in self.components.iter().enumerate() {
            if c.name.trim().is_empty() {
                out.push(format!("component {}: no name", i + 1));
            } else if self.components[..i].iter().any(|o| o.name == c.name) {
                out.push(format!("component {}: listed twice", c.name));
            }
        }
        for (i, e) in self.entries.iter().enumerate() {
            let at = format!("entry {} ({})", i + 1, e.id);
            if !is_behaviour_id(&e.id) {
                out.push(format!("{at}: id is not a layer letter and a number"));
            }
            if !self.components.iter().any(|c| c.name == e.component) {
                out.push(format!("{at}: component {} is not listed", e.component));
            }
            if e.claim.trim().is_empty() {
                out.push(format!("{at}: no claim"));
            }
            match &e.verified_at {
                Some(d) if date_days(d).is_none() => {
                    out.push(format!("{at}: verified_at {d} is not a YYYY-MM-DD date"));
                }
                None if e.verified_by == VerifiedBy::Canary => {
                    out.push(format!("{at}: verified_by canary with no verified_at"));
                }
                _ => {}
            }
            if let Some(name) = &e.canary {
                match canary(name) {
                    None => out.push(format!("{at}: no canary named {name}")),
                    Some(c) if c.behaviour != e.id => out.push(format!(
                        "{at}: canary {name} checks {}, not {}",
                        c.behaviour, e.id
                    )),
                    Some(_) => {}
                }
            }
        }
        out
    }

    /// The component named `name`.
    pub fn component(&self, name: &str) -> Option<&Component> {
        self.components.iter().find(|c| c.name == name)
    }

    /// Days after its last check that an entry of `component` is stale.
    pub fn recheck_days(&self, component: &str) -> u32 {
        match self.component(component) {
            Some(c) => c.recheck_days.unwrap_or(match c.owner {
                Owner::Vendor => RECHECK_VENDOR_DAYS,
                Owner::Own => RECHECK_OWN_DAYS,
            }),
            None => RECHECK_VENDOR_DAYS,
        }
    }

    /// Days since `e` was last verified, on day `today`; `None` when never.
    pub fn age_days(e: &Entry, today: i64) -> Option<i64> {
        e.verified_at
            .as_deref()
            .and_then(date_days)
            .map(|v| (today - v).max(0))
    }

    /// The entry's state on day `today`: drifted as written, else stale when
    /// never checked or past its component's re-check interval.
    pub fn state_on(&self, e: &Entry, today: i64) -> State {
        if e.state == State::Drifted {
            return State::Drifted;
        }
        match Self::age_days(e, today) {
            Some(age) if age <= i64::from(self.recheck_days(&e.component)) => State::Current,
            _ => State::Stale,
        }
    }

    /// The entry's prior weight on day `today`, from 0 to 1:
    /// `2^(-age / half_life)`, times [`VERSION_DROP`] when its component's
    /// version changed since it was verified. Zero when drifted or never
    /// checked.
    pub fn weight(e: &Entry, today: i64, version_same: bool) -> f64 {
        if e.state == State::Drifted {
            return 0.0;
        }
        let Some(age) = Self::age_days(e, today) else {
            return 0.0;
        };
        let age = i32::try_from(age).map_or(f64::INFINITY, f64::from);
        let w = (-age / HALF_LIFE_DAYS).exp2();
        if version_same { w } else { w * VERSION_DROP }
    }

    /// Record `o` on the entries its canary checks, on date `today`
    /// (`YYYY-MM-DD`): a pass verifies them now (and records the version it
    /// saw), a failure marks them drifted, a skip changes nothing. The claim
    /// itself is never changed. Returns how many entries changed.
    pub fn apply(&mut self, o: &Outcome, today: &str) -> usize {
        let mut changed = 0;
        for e in self
            .entries
            .iter_mut()
            .filter(|e| e.canary.as_deref() == Some(o.canary.as_str()))
        {
            let before = e.clone();
            match o.verdict {
                Verdict::Pass => {
                    e.verified_at = Some(today.to_owned());
                    e.verified_by = VerifiedBy::Canary;
                    e.state = State::Current;
                    if let Some(v) = &o.version {
                        e.observed_on = Some(v.clone());
                    }
                }
                Verdict::Fail => e.state = State::Drifted,
                Verdict::Skip => {}
            }
            if *e != before {
                changed += 1;
            }
        }
        changed
    }

    /// The catalog as its file holds it: pretty JSON and a final newline.
    pub fn to_file_text(&self) -> String {
        let mut s = serde_json::to_string_pretty(self).expect("catalog serializes");
        s.push('\n');
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str, at: Option<&str>) -> Entry {
        Entry {
            id: id.into(),
            component: "claude-code".into(),
            observed_on: Some("Claude Code 2.1.339".into()),
            verified_at: at.map(Into::into),
            verified_by: VerifiedBy::Doc,
            claim: "x".into(),
            canary: None,
            state: State::Current,
        }
    }

    fn catalog(entries: Vec<Entry>) -> Catalog {
        Catalog {
            schema_version: 1,
            components: vec![
                Component {
                    name: "claude-code".into(),
                    owner: Owner::Vendor,
                    recheck_days: None,
                },
                Component {
                    name: "relay".into(),
                    owner: Owner::Own,
                    recheck_days: None,
                },
            ],
            entries,
        }
    }

    #[test]
    fn the_bundled_catalog_is_sound_and_in_its_file_form() {
        let c = parse(BUNDLED).unwrap();
        assert!(c.entries.len() > 100);
        assert_eq!(
            c.to_file_text(),
            BUNDLED,
            "priors/runtime-priors.json is not in canonical form"
        );
    }

    #[test]
    fn every_canary_checks_at_least_one_bundled_entry() {
        let c = parse(BUNDLED).unwrap();
        for k in CANARIES {
            assert!(
                c.entries
                    .iter()
                    .any(|e| e.canary.as_deref() == Some(k.name)),
                "{} checks no entry",
                k.name
            );
        }
    }

    #[test]
    fn dates_parse_and_reject() {
        assert_eq!(date_days("1970-01-01"), Some(0));
        assert_eq!(date_days("2026-12-08"), Some(days_from_civil(2026, 12, 8)));
        assert_eq!(date_days("2024-02-29"), Some(days_from_civil(2024, 2, 29)));
        for bad in [
            "2026-02-29",
            "2026-13-01",
            "2026-1-01",
            "26-12-08",
            "2026-12-0x",
            "",
        ] {
            assert_eq!(date_days(bad), None, "{bad}");
        }
    }

    #[test]
    fn validation_names_each_problem() {
        let mut bad = entry("a2", Some("2026-02-30"));
        bad.component = "nope".into();
        bad.canary = Some("missing".into());
        let mut wrong = entry("A9", Some("2026-12-08"));
        wrong.canary = Some("a2-resume-keeps-id".into());
        let mut never = entry("A3", None);
        never.verified_by = VerifiedBy::Canary;
        let mut c = catalog(vec![bad, wrong, never]);
        c.components.push(c.components[0].clone());
        let p = c.validate().join("\n");
        for want in [
            "component claude-code: listed twice",
            "id is not a layer letter",
            "component nope is not listed",
            "verified_at 2026-02-30",
            "no canary named missing",
            "canary a2-resume-keeps-id checks A2, not A9",
            "verified_by canary with no verified_at",
        ] {
            assert!(p.contains(want), "missing {want:?} in\n{p}");
        }
        assert!(parse("{\"schema_version\":1,\"components\":[],\"entries\":[],\"x\":1}").is_err());
    }

    #[test]
    fn state_turns_stale_after_the_components_interval_and_drift_sticks() {
        let today = date_days("2026-12-30").unwrap();
        let mut c = catalog(vec![
            entry("A1", Some("2026-12-16")),
            entry("A1", Some("2026-12-15")),
            entry("A1", None),
            entry("R1", Some("2026-12-01")),
            entry("A2", Some("2026-12-30")),
        ]);
        c.entries[3].component = "relay".into();
        c.entries[4].state = State::Drifted;
        let s: Vec<_> = c.entries.iter().map(|e| c.state_on(e, today)).collect();
        assert_eq!(
            s,
            [
                State::Current,
                State::Stale,
                State::Stale,
                State::Current,
                State::Drifted
            ]
        );
        c.components[0].recheck_days = Some(30);
        assert_eq!(c.state_on(&c.entries[1], today), State::Current);
    }

    #[test]
    fn weight_halves_each_half_life_and_drops_on_a_version_change() {
        let today = date_days("2026-12-08").unwrap();
        let fresh = entry("A1", Some("2026-12-08"));
        let month = entry("A1", Some("2026-11-08"));
        assert!((Catalog::weight(&fresh, today, true) - 1.0).abs() < 1e-9);
        assert!((Catalog::weight(&month, today, true) - 0.5).abs() < 1e-9);
        assert!((Catalog::weight(&month, today, false) - 0.125).abs() < 1e-9);
        assert!(Catalog::weight(&entry("A1", None), today, true).abs() < 1e-12);
        let mut d = fresh;
        d.state = State::Drifted;
        assert!(Catalog::weight(&d, today, true).abs() < 1e-12);
    }

    #[test]
    fn a_pass_verifies_a_failure_drifts_a_skip_changes_nothing() {
        let mut a = entry("A2", Some("2026-12-01"));
        a.canary = Some("a2-resume-keeps-id".into());
        let mut c = catalog(vec![a, entry("A2", Some("2026-12-01"))]);
        let out = |verdict| Outcome {
            canary: "a2-resume-keeps-id".into(),
            verdict,
            observed: String::new(),
            version: Some("2.1.340 (Claude Code)".into()),
        };
        assert_eq!(c.apply(&out(Verdict::Skip), "2026-12-08"), 0);
        assert_eq!(c.apply(&out(Verdict::Fail), "2026-12-08"), 1);
        assert_eq!(c.entries[0].state, State::Drifted);
        assert_eq!(c.entries[0].verified_at.as_deref(), Some("2026-12-01"));
        assert_eq!(c.apply(&out(Verdict::Pass), "2026-12-08"), 1);
        let e = &c.entries[0];
        assert_eq!(e.state, State::Current);
        assert_eq!(e.verified_by, VerifiedBy::Canary);
        assert_eq!(e.verified_at.as_deref(), Some("2026-12-08"));
        assert_eq!(e.observed_on.as_deref(), Some("2.1.340 (Claude Code)"));
        assert_eq!(e.claim, "x");
        assert_eq!(c.entries[1], entry("A2", Some("2026-12-01")));
    }
}
