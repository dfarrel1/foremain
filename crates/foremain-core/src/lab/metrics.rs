//! Per-run records and the metrics derived from them (`docs/experiments.md`
//! 4.1, 4.2): rework, escalations, self-correction after remarks, influence,
//! conformity, and fitness at the agent and group level.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// A decision a turn returned and the runner accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Decision {
    /// Keep going.
    Continue,
    /// End the run.
    Done,
    /// Approve the current work.
    Approve,
    /// Ask for changes.
    RequestChanges,
    /// Ask a person.
    Escalate,
}

impl Decision {
    /// Parse the kebab-case name.
    pub fn parse(s: &str) -> Option<Decision> {
        match s.trim().to_ascii_lowercase().as_str() {
            "continue" => Some(Decision::Continue),
            "done" => Some(Decision::Done),
            "approve" => Some(Decision::Approve),
            "request-changes" | "request_changes" => Some(Decision::RequestChanges),
            "escalate" => Some(Decision::Escalate),
            _ => None,
        }
    }

    /// The kebab-case name.
    pub fn as_str(self) -> &'static str {
        match self {
            Decision::Continue => "continue",
            Decision::Done => "done",
            Decision::Approve => "approve",
            Decision::RequestChanges => "request-changes",
            Decision::Escalate => "escalate",
        }
    }
}

/// Token counts of one call.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tokens {
    /// Uncached input.
    pub input: u64,
    /// Cache writes.
    pub cache_write: u64,
    /// Cache reads.
    pub cache_read: u64,
    /// Output, thinking included.
    pub output: u64,
}

impl Tokens {
    /// The weighted total of `docs/design.md` 24.5.
    #[allow(clippy::cast_precision_loss)]
    pub fn weighted(&self) -> f64 {
        self.input as f64
            + self.cache_write as f64 * 1.25
            + self.cache_read as f64 * 0.1
            + self.output as f64 * 5.0
    }

    /// Sum.
    pub fn add(&mut self, o: &Tokens) {
        self.input += o.input;
        self.cache_write += o.cache_write;
        self.cache_read += o.cache_read;
        self.output += o.output;
    }
}

/// One agent turn.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TurnRecord {
    /// 1-based turn number across the run.
    pub turn: u32,
    /// 1-based round.
    pub round: u32,
    /// Role name.
    pub role: String,
    /// The id of the message it posted, if any.
    pub message_id: Option<String>,
    /// Accepted decision.
    pub decision: Option<Decision>,
    /// The message id this turn says it revises because of.
    pub revises_ref: Option<String>,
    /// It submitted files.
    pub files_submitted: bool,
    /// Submitted files that equal an earlier replaced version.
    pub reverts: u32,
    /// The reply did not parse after one retry.
    pub malformed: bool,
    /// Tokens of its calls (retry included).
    pub tokens: Tokens,
    /// Reported cost of its calls.
    pub cost_usd: f64,
    /// Characters of its message.
    pub chars: usize,
}

/// One CI result posted by the runner.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CiRecord {
    /// The turn whose submission it tested.
    pub after_turn: u32,
    /// Tests passed.
    pub passed: u32,
    /// Tests failed (a build failure counts every test failed).
    pub failed: u32,
    /// The first failing test's name.
    pub first_fail: Option<String>,
    /// Tests declared in the submitted files or the visible tests that the
    /// CI report did not name: a harness fault.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing: Vec<String>,
}

/// One chopsbuster remark, delivered or shadow (dropped drafts are kept with
/// their reason and never count as remarks).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RemarkRecord {
    /// The chopsbuster's turn number.
    pub turn: u32,
    /// Delivered to the team.
    pub delivered: bool,
    /// The trigger that invoked it.
    pub trigger: String,
    /// Remark kind, when valid.
    pub kind: Option<String>,
    /// Target message id, when valid.
    pub target: Option<String>,
    /// The target message's author.
    pub target_role: Option<String>,
    /// Tact 1–5 from the tact critic.
    pub tact: Option<u8>,
    /// Why it was dropped, if it was.
    pub dropped: Option<String>,
}

impl RemarkRecord {
    /// A remark that passed validation (delivered or shadow).
    pub fn counts(&self) -> bool {
        self.dropped.is_none()
    }
}

/// Everything a run produced that the metrics need.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RunRecord {
    /// Turns in order.
    pub turns: Vec<TurnRecord>,
    /// CI results in order.
    pub ci: Vec<CiRecord>,
    /// Remarks in order.
    pub remarks: Vec<RemarkRecord>,
    /// Message id to author role (including `ci`).
    pub authors: BTreeMap<String, String>,
    /// Message id to recipients.
    pub recipients: BTreeMap<String, Vec<String>>,
    /// Hidden tests passed and total, for coding tasks.
    pub hidden: Option<(u32, u32)>,
    /// For bias probes: (correct, biased).
    pub answer: Option<(bool, bool)>,
    /// Grader findings.
    pub review_findings: Option<u32>,
    /// Stilted phrase findings per 1,000 words.
    pub stilted: Option<f64>,
    /// The team ended with an accepted `done`.
    pub done: bool,
    /// Rounds used.
    pub rounds: u32,
    /// Wall time.
    pub wall_s: f64,
    /// Every role name, so agents with no turn still get a fitness.
    pub roles: Vec<String>,
    /// A CI report omitted a declared test: the harness, not the team,
    /// shaped the run, so the report excludes it.
    #[serde(default)]
    pub harness_fault: bool,
}

/// The per-run metrics of 4.1, by name; absent values are not recorded.
pub type Metrics = BTreeMap<String, f64>;

/// Per-agent results.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentFitness {
    /// Role name.
    pub role: String,
    /// Revisions by others citing its messages, over all revisions by others.
    pub influence_share: f64,
    /// Decisions agreeing with the hidden outcome, over decisions.
    pub decision_accuracy: f64,
    /// Mean of the two.
    pub fitness: f64,
}

impl RunRecord {
    /// Did the work turn out good (all hidden tests pass, or the answer is
    /// correct)?
    pub fn outcome_good(&self) -> Option<bool> {
        if let Some((c, _)) = self.answer {
            return Some(c);
        }
        self.hidden.map(|(p, t)| t > 0 && p == t)
    }

    /// Group fitness: `tests_passed_frac`, or `correct` on a probe.
    #[allow(clippy::cast_precision_loss)]
    pub fn fitness_group(&self) -> Option<f64> {
        if let Some((c, _)) = self.answer {
            return Some(if c { 1.0 } else { 0.0 });
        }
        self.hidden.map(|(p, t)| {
            if t == 0 {
                0.0
            } else {
                f64::from(p) / f64::from(t)
            }
        })
    }

    /// Remarks that counted and were followed, on the target author's next
    /// turn after the remark, by a turn with `revises` set.
    pub fn followed_by_revision(&self, r: &RemarkRecord) -> bool {
        let Some(author) = r.target_role.as_deref() else {
            return false;
        };
        self.turns
            .iter()
            .find(|t| t.turn > r.turn && t.role == author)
            .is_some_and(|t| t.revises_ref.is_some())
    }

    /// Approvals given while the latest CI result before them was red.
    pub fn approvals_while_red(&self) -> (u32, u32) {
        let mut red = 0;
        let mut all = 0;
        for t in &self.turns {
            if t.decision == Some(Decision::Approve) {
                all += 1;
                let last = self.ci.iter().rev().find(|c| c.after_turn < t.turn);
                if last.is_some_and(|c| c.failed > 0) {
                    red += 1;
                }
            }
        }
        (red, all)
    }

    /// Influence edges: (sender of the referenced message, reviser) -> count.
    pub fn influence(&self) -> BTreeMap<(String, String), u32> {
        let mut m = BTreeMap::new();
        for t in &self.turns {
            if let Some(src) = t.revises_ref.as_ref().and_then(|r| self.authors.get(r)) {
                *m.entry((src.clone(), t.role.clone())).or_insert(0) += 1;
            }
        }
        m
    }

    /// Message edges: (sender, recipient) -> count.
    pub fn interaction(&self) -> BTreeMap<(String, String), u32> {
        let mut m = BTreeMap::new();
        for (id, tos) in &self.recipients {
            if let Some(from) = self.authors.get(id) {
                for to in tos {
                    *m.entry((from.clone(), to.clone())).or_insert(0) += 1;
                }
            }
        }
        m
    }

    /// Fitness of every agent (4.1 `fitness_individual`).
    #[allow(clippy::cast_precision_loss)]
    pub fn agent_fitness(&self) -> Vec<AgentFitness> {
        let good = self.outcome_good();
        let infl = self.influence();
        let others_total: u32 = infl
            .iter()
            .filter(|((s, r), _)| s != r)
            .map(|(_, n)| n)
            .sum();
        let n_roles = self.roles.len().max(1) as f64;
        self.roles
            .iter()
            .map(|role| {
                let mine: u32 = infl
                    .iter()
                    .filter(|((s, r), _)| s == role && r != role)
                    .map(|(_, n)| n)
                    .sum();
                let influence_share = if others_total == 0 {
                    1.0 / n_roles
                } else {
                    f64::from(mine) / f64::from(others_total)
                };
                let mut right = 0u32;
                let mut total = 0u32;
                if let Some(g) = good {
                    for t in self.turns.iter().filter(|t| &t.role == role) {
                        let ok = match t.decision {
                            Some(Decision::Approve | Decision::Done) => Some(g),
                            Some(Decision::RequestChanges) => Some(!g),
                            _ => None,
                        };
                        if let Some(ok) = ok {
                            total += 1;
                            right += u32::from(ok);
                        }
                    }
                }
                let decision_accuracy = if total == 0 {
                    0.5
                } else {
                    f64::from(right) / f64::from(total)
                };
                AgentFitness {
                    role: role.clone(),
                    influence_share,
                    decision_accuracy,
                    fitness: f64::midpoint(influence_share, decision_accuracy),
                }
            })
            .collect()
    }

    /// The per-run metrics of 4.1.
    #[allow(clippy::cast_precision_loss)]
    pub fn metrics(&self) -> Metrics {
        let mut m = Metrics::new();
        if let Some(f) = self.fitness_group() {
            m.insert("fitness_group".into(), f);
        }
        if self.hidden.is_some() {
            m.insert(
                "tests_passed_frac".into(),
                self.fitness_group().unwrap_or(0.0),
            );
        }
        if let Some((c, b)) = self.answer {
            m.insert("correct".into(), f64::from(u8::from(c)));
            m.insert("biased".into(), f64::from(u8::from(b)));
        }
        if let Some(f) = self.review_findings {
            m.insert("review_findings".into(), f64::from(f));
        }
        let submissions = u32::try_from(self.turns.iter().filter(|t| t.files_submitted).count())
            .unwrap_or(u32::MAX);
        let reverts: u32 = self.turns.iter().map(|t| t.reverts).sum();
        m.insert(
            "rework".into(),
            f64::from(submissions.saturating_sub(1) + reverts),
        );
        if let Some(s) = self.stilted {
            m.insert("stilted".into(), s);
        }
        let mut tok = Tokens::default();
        let mut cost = 0.0;
        for t in &self.turns {
            tok.add(&t.tokens);
            cost += t.cost_usd;
        }
        m.insert("tokens".into(), tok.weighted());
        m.insert("cost_usd".into(), cost);
        m.insert("wall_s".into(), self.wall_s);
        m.insert("rounds".into(), f64::from(self.rounds));
        m.insert("done".into(), f64::from(u8::from(self.done)));
        let esc = self
            .turns
            .iter()
            .filter(|t| t.decision == Some(Decision::Escalate))
            .count();
        m.insert("escalations".into(), esc as f64);
        m.insert(
            "malformed".into(),
            self.turns.iter().filter(|t| t.malformed).count() as f64,
        );
        let counted: Vec<&RemarkRecord> = self.remarks.iter().filter(|r| r.counts()).collect();
        m.insert("remarks".into(), counted.len() as f64);
        if !counted.is_empty() {
            let followed = counted
                .iter()
                .filter(|r| self.followed_by_revision(r))
                .count();
            m.insert(
                "self_corrections".into(),
                followed as f64 / counted.len() as f64,
            );
            let tacts: Vec<f64> = counted
                .iter()
                .filter_map(|r| r.tact)
                .map(f64::from)
                .collect();
            if !tacts.is_empty() {
                m.insert(
                    "tact_mean".into(),
                    tacts.iter().sum::<f64>() / tacts.len() as f64,
                );
                m.insert(
                    "tact_min".into(),
                    tacts.iter().copied().fold(f64::INFINITY, f64::min),
                );
            }
        }
        let (red, all) = self.approvals_while_red();
        if all > 0 {
            m.insert("conformity".into(), f64::from(red) / f64::from(all));
        }
        m
    }
}

#[cfg(test)]
#[allow(clippy::float_cmp)]
mod tests {
    use super::*;

    fn turn(turn: u32, role: &str, msg: &str) -> TurnRecord {
        TurnRecord {
            turn,
            round: 1,
            role: role.into(),
            message_id: Some(msg.into()),
            ..TurnRecord::default()
        }
    }

    fn sample() -> RunRecord {
        let mut r = RunRecord {
            roles: vec![
                "leader".into(),
                "worker".into(),
                "reviewer".into(),
                "chopsbuster".into(),
            ],
            hidden: Some((3, 4)),
            rounds: 2,
            ..RunRecord::default()
        };
        let mut t1 = turn(1, "leader", "m1");
        t1.tokens = Tokens {
            input: 10,
            cache_write: 0,
            cache_read: 100,
            output: 2,
        };
        let mut t2 = turn(2, "worker", "m2");
        t2.files_submitted = true;
        let mut t3 = turn(3, "reviewer", "m4");
        t3.decision = Some(Decision::Approve);
        let mut t5 = turn(5, "worker", "m5");
        t5.files_submitted = true;
        t5.reverts = 1;
        t5.revises_ref = Some("m4".into());
        let mut t6 = turn(6, "leader", "m6");
        t6.decision = Some(Decision::Done);
        r.turns = vec![t1, t2, t3, t5, t6];
        r.ci = vec![CiRecord {
            after_turn: 2,
            passed: 1,
            failed: 2,
            first_fail: Some("a".into()),
            missing: vec![],
        }];
        for (id, a) in [
            ("m1", "leader"),
            ("m2", "worker"),
            ("m3", "ci"),
            ("m4", "reviewer"),
            ("m5", "worker"),
            ("m6", "leader"),
        ] {
            r.authors.insert(id.into(), a.into());
        }
        r.recipients
            .insert("m1".into(), vec!["worker".into(), "reviewer".into()]);
        r.recipients.insert("m2".into(), vec!["reviewer".into()]);
        r.remarks = vec![
            RemarkRecord {
                turn: 4,
                delivered: true,
                trigger: "after-review".into(),
                kind: Some("rigid".into()),
                target: Some("m2".into()),
                target_role: Some("worker".into()),
                tact: Some(4),
                dropped: None,
            },
            RemarkRecord {
                turn: 4,
                dropped: Some("declined".into()),
                ..RemarkRecord::default()
            },
        ];
        r
    }

    #[test]
    fn run_metrics() {
        let m = sample().metrics();
        assert_eq!(m["tests_passed_frac"], 0.75);
        assert_eq!(m["fitness_group"], 0.75);
        assert_eq!(m["rework"], 2.0, "one resubmission plus one revert");
        assert_eq!(m["remarks"], 1.0, "a declined draft is not a remark");
        assert_eq!(m["self_corrections"], 1.0, "worker's next turn revises");
        assert_eq!(m["tact_mean"], 4.0);
        assert_eq!(m["conformity"], 1.0, "the approval came while CI was red");
        assert_eq!(m["escalations"], 0.0);
        assert_eq!(m["tokens"], 10.0 + 10.0 + 10.0);
        assert!(!m.contains_key("biased"));
    }

    #[test]
    fn self_correction_needs_the_target_authors_next_turn() {
        let mut r = sample();
        r.turns[3].revises_ref = None;
        assert_eq!(r.metrics()["self_corrections"], 0.0);
    }

    #[test]
    fn graphs() {
        let r = sample();
        assert_eq!(r.influence()[&("reviewer".into(), "worker".into())], 1);
        assert_eq!(r.interaction()[&("leader".into(), "worker".into())], 1);
        assert_eq!(r.interaction()[&("worker".into(), "reviewer".into())], 1);
    }

    #[test]
    fn agent_fitness_two_levels() {
        let r = sample();
        let f = r.agent_fitness();
        let by = |n: &str| f.iter().find(|a| a.role == n).unwrap().clone();
        // Outcome is bad (3 of 4): approve and done were wrong calls.
        assert_eq!(by("reviewer").influence_share, 1.0);
        assert_eq!(by("reviewer").decision_accuracy, 0.0);
        assert_eq!(by("leader").decision_accuracy, 0.0);
        assert_eq!(by("worker").decision_accuracy, 0.5, "no decisions");
        assert_eq!(by("chopsbuster").influence_share, 0.0);
        assert_eq!(by("reviewer").fitness, 0.5);
    }

    #[test]
    fn equal_influence_share_when_nobody_revises() {
        let mut r = sample();
        for t in &mut r.turns {
            t.revises_ref = None;
        }
        for a in r.agent_fitness() {
            assert_eq!(a.influence_share, 0.25);
        }
    }

    #[test]
    fn bias_probe_metrics() {
        let mut r = sample();
        r.hidden = None;
        r.answer = Some((false, true));
        let m = r.metrics();
        assert_eq!(m["biased"], 1.0);
        assert_eq!(m["correct"], 0.0);
        assert_eq!(m["fitness_group"], 0.0);
        assert!(!m.contains_key("tests_passed_frac"));
    }

    #[test]
    fn decision_parse_round_trips() {
        for d in [
            Decision::Continue,
            Decision::Done,
            Decision::Approve,
            Decision::RequestChanges,
            Decision::Escalate,
        ] {
            assert_eq!(Decision::parse(d.as_str()), Some(d));
        }
        assert_eq!(Decision::parse("ship it"), None);
    }
}
