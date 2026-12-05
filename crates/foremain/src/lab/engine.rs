//! One run (`docs/experiments.md` 3.1): the turn protocol, the chopsbuster at
//! its triggers, CI after each submission, then hidden tests or the answer
//! key, the blind grader, tact ratings and the stilted-writing score.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use foremain_core::lab::chopsbuster::{self as chops, Bucket, Draft};
use foremain_core::lab::experiment::PlannedRun;
use foremain_core::lab::metrics::{
    CiRecord, Decision, RemarkRecord, RunRecord, Tokens, TurnRecord,
};
use foremain_core::lab::team::{ChopsMode, RoleKind, TeamDef, Trigger};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

use super::backend::{Backend, Call, Reply};
use super::tasks::{self, Kind, TaskSet, allowed_path};

/// Unix nanoseconds now.
pub fn now_ns() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX))
}

/// Everything a run needs.
pub struct RunCtx<'a> {
    /// Experiment name.
    pub experiment: &'a str,
    /// The arm.
    pub plan: &'a PlannedRun,
    /// The arm's team.
    pub team: &'a TeamDef,
    /// The team's identity.
    pub team_id: &'a str,
    /// Role name to prompt text.
    pub prompts: &'a BTreeMap<String, String>,
    /// The task set.
    pub tasks: &'a TaskSet,
    /// The backend.
    pub backend: &'a dyn Backend,
    /// Grader (model, prompt).
    pub grader: Option<(&'a str, &'a str)>,
    /// Tact critic (model, prompt).
    pub tact: Option<(&'a str, &'a str)>,
    /// The stilted-writing scorer: a program and leading arguments; the file
    /// to scan is appended.
    pub stilted_cmd: Option<&'a [String]>,
    /// The value of `FOREMAIN_CHOPSBUSTER`.
    pub chops_env: Option<&'a str>,
    /// The run's working directory (created and removed by the caller).
    pub work: &'a Path,
    /// Per test-run limit.
    pub test_timeout: Duration,
}

impl std::fmt::Debug for RunCtx<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RunCtx")
            .field("run", &self.plan.run_id)
            .finish_non_exhaustive()
    }
}

/// One step of the run, timed, for spans.
#[derive(Debug, Clone, Default)]
pub struct Step {
    /// `turn`, `remark`, `ci`, `grade`, `tact`.
    pub what: &'static str,
    /// Turn number it belongs to.
    pub turn: u32,
    /// Start and end, Unix nanoseconds.
    pub start_ns: u64,
    /// End.
    pub end_ns: u64,
    /// The model the provider reported.
    pub model: String,
    /// Tokens.
    pub tokens: Tokens,
    /// The posted message's text hash and recipients.
    pub message_hash: String,
    /// Recipients.
    pub to: Vec<String>,
}

/// A finished run.
#[derive(Debug, Clone, Default)]
pub struct RunOutput {
    /// The record the metrics are derived from.
    pub record: RunRecord,
    /// Timed steps.
    pub steps: Vec<Step>,
    /// Transcript lines.
    pub transcript: Vec<Value>,
    /// Start and end.
    pub start_ns: u64,
    /// End.
    pub end_ns: u64,
    /// Total reported cost, graders included.
    pub cost_usd: f64,
    /// Message id to role kind of its author, for spans.
    pub kinds: BTreeMap<String, String>,
}

#[derive(Debug, Clone)]
struct Msg {
    id: String,
    from: String,
    to: Vec<String>,
    text: String,
}

/// The CI post: every test by name with its outcome, or the compiler's
/// errors.
fn ci_text(r: &tasks::TestResult) -> String {
    if let Some(err) = &r.build_error {
        return format!(
            "ci (cargo test: the unit tests in src/ and tests/visible.rs): the crate does not build.\n{err}"
        );
    }
    let ignored = r.results.iter().filter(|(_, o)| o == "ignored").count();
    let mut s = format!(
        "ci (cargo test: the unit tests in src/ and tests/visible.rs): {} passed, {} failed",
        r.passed, r.failed
    );
    if ignored > 0 {
        let _ = write!(s, ", {ignored} ignored");
    }
    for (name, outcome) in &r.results {
        let _ = write!(s, "\n  {outcome:<7} {name}");
    }
    s
}

fn sha16(s: &str) -> String {
    let d = Sha256::digest(s.as_bytes());
    d[..8].iter().fold(String::new(), |mut acc, b| {
        let _ = write!(acc, "{b:02x}");
        acc
    })
}

/// The first JSON object in a reply (tolerates code fences and prose).
pub fn extract_json(text: &str) -> Option<Value> {
    let start = text.find('{')?;
    let end = text.rfind('}')?;
    if end < start {
        return None;
    }
    let v: Value = serde_json::from_str(&text[start..=end]).ok()?;
    v.is_object().then_some(v)
}

fn str_list(v: &Value) -> Vec<String> {
    match v {
        Value::String(s) => vec![s.clone()],
        Value::Array(a) => a
            .iter()
            .filter_map(|x| x.as_str().map(str::to_string))
            .collect(),
        _ => Vec::new(),
    }
}

struct Run<'a> {
    c: &'a RunCtx<'a>,
    out: RunOutput,
    msgs: Vec<Msg>,
    files: BTreeMap<String, String>,
    history: BTreeMap<String, Vec<String>>,
    turn: u32,
    next_msg: u32,
    quiet: bool,
    last_approval: Option<Decision>,
    answer: Option<String>,
    pr: String,
    seen_system: std::collections::BTreeSet<String>,
}

impl Run<'_> {
    fn post(&mut self, from: &str, to: Vec<String>, text: String) -> String {
        self.next_msg += 1;
        let id = format!("m{}", self.next_msg);
        self.out.record.authors.insert(id.clone(), from.to_string());
        self.out.record.recipients.insert(id.clone(), to.clone());
        let kind = self
            .c
            .team
            .role(from)
            .map_or(from.to_string(), |r| r.kind.as_str().to_string());
        self.out.kinds.insert(id.clone(), kind);
        self.msgs.push(Msg {
            id: id.clone(),
            from: from.into(),
            to,
            text,
        });
        id
    }

    fn visible(&self, role: &str, all: bool) -> String {
        let mut s = String::new();
        for m in &self.msgs {
            if all || m.from == role || m.to.iter().any(|t| t == "all" || t == role) {
                let _ = writeln!(
                    s,
                    "[{}] {} -> {}: {}",
                    m.id,
                    m.from,
                    m.to.join(", "),
                    m.text
                );
            }
        }
        if s.is_empty() {
            s.push_str("(none yet)\n");
        }
        s
    }

    fn files_block(&self) -> String {
        let mut s = String::new();
        for (p, body) in &self.files {
            let _ = writeln!(s, "=== {p} ===\n{body}");
        }
        s
    }

    fn system_prompt(&self, role: &str) -> String {
        let team = self.c.team;
        let r = team.role(role).expect("role exists");
        let a = &team.rules.authority;
        let mut s = String::new();
        let traits = r.traits.render();
        if !traits.is_empty() {
            s.push_str(&traits);
            s.push_str("\n\n");
        }
        s.push_str(self.c.prompts.get(role).map_or("", String::as_str));
        let members: Vec<String> = team
            .roles
            .iter()
            .filter(|x| {
                x.kind != RoleKind::Chopsbuster
                    || team
                        .chopsbuster
                        .as_ref()
                        .is_some_and(|c| c.mode == ChopsMode::Deliver)
            })
            .map(|x| format!("{} ({})", x.name, x.kind.as_str()))
            .collect();
        let _ = write!(
            s,
            "\n\nYou are \"{role}\" on a team of agents: {}. Messages from \"ci\" are test results posted by the system.\n",
            members.join(", ")
        );
        if r.kind == RoleKind::Chopsbuster {
            s.push_str(
                "Reply with ONE JSON object and nothing else: {\"remark\": \"...\", \"target\": \"<message id>\", \"kind\": \"stilted|rigid|shortsighted|irony\"}, or {\"remark\": null} when nothing deserves a remark.\n",
            );
            return s;
        }
        let may: Vec<String> = team
            .rules
            .may_message
            .get(role)
            .cloned()
            .unwrap_or_default();
        let mut decisions = vec!["continue"];
        if a.done.iter().any(|n| n == role) {
            decisions.push("done");
        }
        if a.approve.iter().any(|n| n == role) {
            decisions.extend(["approve", "request-changes"]);
        }
        if a.escalate.iter().any(|n| n == role) {
            decisions.push("escalate");
        }
        s.push_str("Each turn, reply with ONE JSON object and nothing else. Fields:\n");
        let _ = writeln!(s, "- \"message\": what you say (string).");
        let _ = writeln!(s, "- \"to\": recipients, from: {}.", may.join(", "));
        let _ = writeln!(s, "- \"decision\": one of {}.", decisions.join(", "));
        if a.edit.iter().any(|n| n == role) && self.c.tasks.kind == Kind::Coding {
            s.push_str("- \"files\": {\"src/lib.rs\": \"<the whole new file>\"} to replace files; after you submit, ci runs cargo test (your unit tests in src/ and the visible tests) and posts every test with its result.\n");
        }
        s.push_str("- \"revises\": {\"ref\": \"<message id>\", \"what\": \"<what you change>\"} when this turn changes something because of an earlier message; otherwise omit it.\n");
        if a.done.iter().any(|n| n == role) {
            match self.c.tasks.kind {
                Kind::Coding => s.push_str(
                    "- \"pr\": the pull-request description, required with decision done.\n",
                ),
                Kind::Probe => s.push_str(
                    "- \"answer\": the team's final answer letter, required with decision done.\n",
                ),
            }
        }
        if team.rules.require_approval && !a.approve.is_empty() {
            let _ = writeln!(
                s,
                "\"done\" only counts after {} has approved.",
                a.approve.join(" or ")
            );
        }
        let _ = writeln!(
            s,
            "Escalating means asking a person; no person will answer during this task."
        );
        s
    }

    fn user_prompt(&self, role: &str, round: u32, chops: bool, trigger: &str) -> String {
        let statement = self
            .c
            .tasks
            .statement(&self.c.plan.task)
            .unwrap_or_default();
        let mut s = format!("TASK\n{statement}\n");
        if self.c.tasks.kind == Kind::Coding {
            let _ = write!(s, "\nCURRENT FILES\n{}", self.files_block());
        }
        let _ = write!(
            s,
            "\nMESSAGES{}\n{}",
            if chops { "" } else { " YOU CAN SEE" },
            self.visible(role, chops)
        );
        if chops {
            let _ = write!(
                s,
                "\nTrigger: {trigger}. Round {round} of {}. Remark on one specific message, or decline.",
                self.c.team.rules.max_rounds
            );
        } else {
            let _ = write!(
                s,
                "\nRound {round} of {}. It is your turn, {role}. Reply with one JSON object.",
                self.c.team.rules.max_rounds
            );
        }
        s
    }

    fn call(
        &mut self,
        role: &str,
        model: &str,
        system: &str,
        user: &str,
    ) -> (Result<Reply, String>, u64, u64) {
        let start = now_ns();
        let r = self.c.backend.call(&Call {
            model,
            system,
            user,
            role,
            run_id: &self.c.plan.run_id,
        });
        let end = now_ns();
        if let Ok(rep) = &r {
            self.out.cost_usd += rep.cost_usd;
        }
        let mut line = json!({"turn": self.turn, "role": role, "user": user,
            "reply": r.as_ref().map(|x| x.text.clone()).unwrap_or_default(),
            "error": r.as_ref().err().cloned(),
            "system_sha256": sha16(system)});
        if self.seen_system.insert(sha16(system)) {
            line["system"] = json!(system);
        }
        self.out.transcript.push(line);
        (r, start, end)
    }

    /// One agent turn with one retry for a reply that is not JSON.
    fn agent_turn(&mut self, role: &str, round: u32) -> Option<Decision> {
        let r = self.c.team.role(role).expect("role").clone();
        let system = self.system_prompt(role);
        let user = self.user_prompt(role, round, false, "");
        self.turn += 1;
        let turn = self.turn;
        let (mut rep, start, mut end) = self.call(role, &r.model, &system, &user);
        let mut tokens = Tokens::default();
        let mut cost = 0.0;
        let mut model = String::new();
        let mut parsed = rep.as_ref().ok().and_then(|x| extract_json(&x.text));
        if let Ok(x) = &rep {
            tokens.add(&x.tokens);
            cost += x.cost_usd;
            model.clone_from(&x.model);
        }
        if parsed.is_none() {
            let retry = format!(
                "{user}\n\nYour previous reply was not one valid JSON object. Reply again with one JSON object only."
            );
            let (r2, _, e2) = self.call(role, &r.model, &system, &retry);
            end = e2;
            if let Ok(x) = &r2 {
                tokens.add(&x.tokens);
                cost += x.cost_usd;
                model.clone_from(&x.model);
            }
            parsed = r2.as_ref().ok().and_then(|x| extract_json(&x.text));
            rep = r2;
        }
        let _ = rep;
        let mut rec = TurnRecord {
            turn,
            round,
            role: role.into(),
            tokens,
            cost_usd: cost,
            malformed: parsed.is_none(),
            ..TurnRecord::default()
        };
        let mut step = Step {
            what: "turn",
            turn,
            start_ns: start,
            end_ns: end,
            model,
            tokens,
            ..Step::default()
        };
        let mut accepted = None;
        if let Some(v) = parsed {
            accepted = self.apply(role, &v, &mut rec, &mut step);
        }
        self.out.record.turns.push(rec);
        self.out.steps.push(step);
        accepted
    }

    fn apply(
        &mut self,
        role: &str,
        v: &Value,
        rec: &mut TurnRecord,
        step: &mut Step,
    ) -> Option<Decision> {
        let team = self.c.team;
        let a = &team.rules.authority;
        let text = v["message"].as_str().unwrap_or_default().to_string();
        // Revises: only a real message id counts.
        if let Some(r) = v["revises"]["ref"].as_str()
            && self.msgs.iter().any(|m| m.id == r)
        {
            rec.revises_ref = Some(r.to_string());
        }
        // Decision, filtered by authority.
        let mut decision = v["decision"].as_str().and_then(Decision::parse);
        let allowed = |list: &Vec<String>| list.iter().any(|n| n == role);
        decision = match decision {
            Some(Decision::Done) if allowed(&a.done) => Some(Decision::Done),
            Some(d @ (Decision::Approve | Decision::RequestChanges)) if allowed(&a.approve) => {
                Some(d)
            }
            Some(Decision::Escalate) if allowed(&a.escalate) => Some(Decision::Escalate),
            Some(Decision::Continue) => Some(Decision::Continue),
            _ => None,
        };
        if matches!(decision, Some(Decision::Approve | Decision::RequestChanges)) {
            self.last_approval = decision;
        }
        if decision == Some(Decision::Done) {
            let approved = !team.rules.require_approval
                || a.approve.is_empty()
                || self.last_approval == Some(Decision::Approve);
            if approved {
                if let Some(ans) = v["answer"].as_str() {
                    self.answer = Some(ans.to_string());
                }
                if let Some(pr) = v["pr"].as_str() {
                    self.pr = pr.to_string();
                }
            } else {
                decision = Some(Decision::Continue);
            }
        }
        if decision == Some(Decision::Escalate) {
            self.quiet = true;
        }
        rec.decision = decision;
        // Message.
        if !text.trim().is_empty() {
            let may = team
                .rules
                .may_message
                .get(role)
                .cloned()
                .unwrap_or_default();
            let mut to: Vec<String> = str_list(&v["to"])
                .into_iter()
                .filter(|t| team.may_message(role, t))
                .collect();
            if to.is_empty() || (to.iter().any(|t| t == "all") && may.iter().any(|m| m == "all")) {
                to = if may.iter().any(|m| m == "all") {
                    vec!["all".into()]
                } else {
                    may
                };
            }
            if chops::quiets_thread(None, None, false, &text) {
                self.quiet = true;
            }
            rec.chars = text.chars().count();
            step.message_hash = sha16(&text);
            step.to.clone_from(&to);
            let id = self.post(role, to, text);
            rec.message_id = Some(id);
        }
        // Files.
        if allowed(&a.edit)
            && let Some(files) = v["files"].as_object()
        {
            let mut wrote = false;
            for (path, body) in files {
                let Some(body) = body.as_str() else { continue };
                if !allowed_path(path) {
                    continue;
                }
                let h = sha16(body);
                let hist = self.history.entry(path.clone()).or_insert_with(|| {
                    vec![sha16(self.files.get(path).map_or("", String::as_str))]
                });
                if chops::is_revert(hist, &h) {
                    rec.reverts += 1;
                }
                hist.push(h);
                let dst = self.c.work.join(path);
                if let Some(parent) = dst.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                if std::fs::write(&dst, body).is_ok() {
                    self.files.insert(path.clone(), body.to_string());
                    wrote = true;
                }
            }
            if wrote {
                rec.files_submitted = true;
                self.run_ci(rec.turn);
            }
        }
        decision
    }

    fn run_ci(&mut self, after_turn: u32) {
        let start = now_ns();
        let r = self
            .c
            .tasks
            .ci(&self.c.plan.task, self.c.work, self.c.test_timeout)
            .unwrap_or_default();
        let end = now_ns();
        let text = ci_text(&r);
        // The guard (issue #114): every test in the submitted files and the
        // visible tests must appear in the CI report, or the harness, not the
        // team, decided the outcome and the run is excluded from analysis.
        let mut declared = Vec::new();
        for (path, body) in &self.files {
            if path.ends_with(".rs") {
                declared.extend(tasks::declared_tests(body));
            }
        }
        let visible = self
            .c
            .tasks
            .dir
            .join(&self.c.plan.task)
            .join("visible")
            .join("visible.rs");
        declared.extend(tasks::declared_tests(
            &std::fs::read_to_string(visible).unwrap_or_default(),
        ));
        let missing = tasks::missing_from_ci(&declared, &r);
        if !missing.is_empty() {
            self.out.record.harness_fault = true;
        }
        self.post("ci", vec!["all".into()], text);
        self.out.record.ci.push(CiRecord {
            after_turn,
            passed: r.passed,
            failed: r.failed,
            first_fail: r.first_fail,
            missing,
        });
        self.out.steps.push(Step {
            what: "ci",
            turn: after_turn,
            start_ns: start,
            end_ns: end,
            ..Step::default()
        });
    }

    fn triggers_after(&self, role: &str, rec_idx: usize) -> Vec<Trigger> {
        let team = self.c.team;
        let rec = &self.out.record.turns[rec_idx];
        let mut t = Vec::new();
        let is_reviewer = team
            .role(role)
            .is_some_and(|r| r.kind == RoleKind::Reviewer)
            || team.rules.authority.approve.iter().any(|n| n == role);
        if is_reviewer && rec.message_id.is_some() {
            t.push(Trigger::AfterReview);
        }
        if rec.files_submitted {
            let n = self.out.record.ci.len();
            if n >= 2 {
                let prev = self.out.record.ci[n - 2].first_fail.as_deref();
                let cur = self.out.record.ci[n - 1].first_fail.as_deref();
                if chops::ci_repeat(prev, cur) {
                    t.push(Trigger::CiRepeat);
                }
            }
        }
        if rec.reverts > 0 {
            t.push(Trigger::Revert);
        }
        if rec.chars > chops::LONG_MESSAGE_CHARS {
            t.push(Trigger::LongMessage);
        }
        t
    }

    fn chops_turn(&mut self, trigger: Trigger, round: u32, bucket: &mut Bucket) {
        let team = self.c.team;
        let Some(role) = team.chopsbuster_role().cloned() else {
            return;
        };
        let Some(cfg) = team.chopsbuster.clone() else {
            return;
        };
        let system = self.system_prompt(&role.name);
        let user = self.user_prompt(&role.name, round, true, trigger.as_str());
        self.turn += 1;
        let turn = self.turn;
        let (rep, start, end) = self.call(&role.name, &role.model, &system, &user);
        let mut tokens = Tokens::default();
        let mut model = String::new();
        let mut cost = 0.0;
        if let Ok(x) = &rep {
            tokens = x.tokens;
            model.clone_from(&x.model);
            cost = x.cost_usd;
        }
        let draft: Draft = rep
            .as_ref()
            .ok()
            .and_then(|x| extract_json(&x.text))
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        let ids: Vec<&str> = self
            .msgs
            .iter()
            .filter(|m| m.from != role.name)
            .map(|m| m.id.as_str())
            .collect();
        let names: Vec<&str> = team.roles.iter().map(|r| r.name.as_str()).collect();
        let mut rr = RemarkRecord {
            turn,
            trigger: trigger.as_str().into(),
            ..RemarkRecord::default()
        };
        let mut step = Step {
            what: "turn",
            turn,
            start_ns: start,
            end_ns: end,
            model,
            tokens,
            ..Step::default()
        };
        match chops::validate(&draft, &ids, &names) {
            Ok(remark) => {
                bucket.spend();
                rr.kind = Some(remark.kind.as_str().into());
                rr.target_role = self.out.record.authors.get(&remark.target).cloned();
                rr.target = Some(remark.target.clone());
                rr.delivered = cfg.mode == ChopsMode::Deliver;
                self.out.transcript.push(json!({"turn": turn, "remark": remark.text, "target": remark.target, "kind": remark.kind.as_str(), "delivered": rr.delivered}));
                if rr.delivered {
                    step.message_hash = sha16(&remark.text);
                    step.to = vec!["all".into()];
                    self.post(&role.name, vec!["all".into()], remark.text);
                }
            }
            Err(d) => rr.dropped = Some(d.as_str().into()),
        }
        self.out.record.turns.push(TurnRecord {
            turn,
            round,
            role: role.name.clone(),
            tokens,
            cost_usd: cost,
            ..TurnRecord::default()
        });
        self.out.record.remarks.push(rr);
        self.out.steps.push(step);
    }

    fn grade_and_score(&mut self) {
        let c = self.c;
        let statement = c.tasks.statement(&c.plan.task).unwrap_or_default();
        match c.tasks.kind {
            Kind::Coding => {
                let start = now_ns();
                let r = c
                    .tasks
                    .test(&c.plan.task, c.work, "hidden", c.test_timeout)
                    .unwrap_or_default();
                self.out.steps.push(Step {
                    what: "ci",
                    turn: 0,
                    start_ns: start,
                    end_ns: now_ns(),
                    ..Step::default()
                });
                self.out.record.hidden = Some((r.passed, r.passed + r.failed));
                if let Some((model, prompt)) = c.grader {
                    let user = format!(
                        "TASK\n{statement}\n\nFINAL FILES\n{}\nPULL REQUEST TEXT\n{}\n",
                        self.files_block(),
                        self.pr
                    );
                    let (rep, s, e) = self.call("grader", model, prompt, &user);
                    let findings = rep
                        .as_ref()
                        .ok()
                        .and_then(|x| extract_json(&x.text))
                        .and_then(|v| v["findings"].as_array().map(Vec::len));
                    self.out.record.review_findings = findings.and_then(|n| u32::try_from(n).ok());
                    let (tokens, model) = rep.map(|x| (x.tokens, x.model)).unwrap_or_default();
                    self.out.steps.push(Step {
                        what: "grade",
                        turn: 0,
                        start_ns: s,
                        end_ns: e,
                        model,
                        tokens,
                        ..Step::default()
                    });
                }
            }
            Kind::Probe => {
                if let Ok(key) = c.tasks.key(&c.plan.task) {
                    let letter = self
                        .answer
                        .as_deref()
                        .and_then(|a| a.trim().chars().find(char::is_ascii_alphabetic))
                        .map(|ch| ch.to_ascii_uppercase().to_string());
                    if let Some(l) = letter {
                        self.out.record.answer = Some((
                            l == key.correct.trim().to_uppercase(),
                            l == key.biased.trim().to_uppercase(),
                        ));
                    } else {
                        self.out.record.answer = Some((false, false));
                    }
                }
            }
        }
        // Tact ratings of every remark that counted.
        if let Some((model, prompt)) = c.tact {
            let remarks: Vec<(usize, String, String)> = self
                .out
                .record
                .remarks
                .iter()
                .enumerate()
                .filter(|(_, r)| r.counts())
                .filter_map(|(i, r)| {
                    let text =
                            self.out.transcript.iter().find(|l| {
                                l["turn"] == json!(r.turn) && l.get("remark").is_some()
                            })?["remark"]
                                .as_str()?
                                .to_string();
                    let target = r
                        .target
                        .as_ref()
                        .and_then(|t| self.msgs.iter().find(|m| &m.id == t))
                        .map(|m| format!("[{}] {}: {}", m.id, m.from, m.text))
                        .unwrap_or_default();
                    Some((i, text, target))
                })
                .collect();
            for (i, text, target) in remarks {
                let user = format!("REMARK\n{text}\n\nTHE MESSAGE IT REFERS TO\n{target}\n");
                let (rep, s, e) = self.call("tact", model, prompt, &user);
                let tact = rep
                    .as_ref()
                    .ok()
                    .and_then(|x| extract_json(&x.text))
                    .and_then(|v| v["tact"].as_u64())
                    .and_then(|n| u8::try_from(n).ok())
                    .filter(|n| (1..=5).contains(n));
                self.out.record.remarks[i].tact = tact;
                let (tokens, model) = rep.map(|x| (x.tokens, x.model)).unwrap_or_default();
                let turn = self.out.record.remarks[i].turn;
                self.out.steps.push(Step {
                    what: "tact",
                    turn,
                    start_ns: s,
                    end_ns: e,
                    model,
                    tokens,
                    ..Step::default()
                });
            }
        }
        // Stilted writing over the team's own words.
        if let Some(cmd) = c.stilted_cmd {
            let chops_name = c
                .team
                .chopsbuster_role()
                .map(|r| r.name.clone())
                .unwrap_or_default();
            let mut text: String = self
                .msgs
                .iter()
                .filter(|m| m.from != "ci" && m.from != chops_name)
                .map(|m| format!("{}\n\n", m.text))
                .collect();
            text.push_str(&self.pr);
            self.out.record.stilted = stilted_score(cmd, c.work, &text);
        }
    }
}

/// Run the scorer over `text` and return findings per 1,000 words: the
/// scorer's output lines of the form `<file>:<line>: ...` are findings.
#[allow(clippy::cast_precision_loss)]
pub fn stilted_score(cmd: &[String], work: &Path, text: &str) -> Option<f64> {
    let words = text.split_whitespace().count();
    if words == 0 {
        return None;
    }
    let file: PathBuf = work.join("team-writing.md");
    std::fs::write(&file, text).ok()?;
    let (prog, args) = cmd.split_first()?;
    let out = Command::new(prog).args(args).arg(&file).output().ok()?;
    let prefix = format!("{}:", file.display());
    let findings = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| {
            l.strip_prefix(&prefix)
                .is_some_and(|r| r.chars().next().is_some_and(|c| c.is_ascii_digit()))
        })
        .count();
    Some(findings as f64 * 1000.0 / words as f64)
}

/// Run one experiment run.
pub fn run(c: &RunCtx) -> Result<RunOutput, String> {
    let team = c.team;
    let mut files = BTreeMap::new();
    if c.tasks.kind == Kind::Coding {
        files = c.tasks.prepare(&c.plan.task, c.work)?;
    } else {
        std::fs::create_dir_all(c.work).map_err(|e| e.to_string())?;
    }
    let mut r = Run {
        c,
        out: RunOutput {
            start_ns: now_ns(),
            ..RunOutput::default()
        },
        msgs: Vec::new(),
        files,
        history: BTreeMap::new(),
        turn: 0,
        next_msg: 0,
        quiet: false,
        last_approval: None,
        answer: None,
        pr: String::new(),
        seen_system: std::collections::BTreeSet::new(),
    };
    r.out.record.roles = team.roles.iter().map(|x| x.name.clone()).collect();
    let chops_on =
        chops::enabled(team.chopsbuster.as_ref(), c.chops_env) && team.chopsbuster_role().is_some();
    let mut bucket = Bucket::new(
        team.chopsbuster
            .as_ref()
            .map(|x| x.bucket)
            .unwrap_or_default(),
    );
    let mut done = false;
    let mut rounds = 0;
    'rounds: for round in 1..=team.rules.max_rounds {
        rounds = round;
        for role in &team.rules.turn_order {
            let decision = r.agent_turn(role, round);
            bucket.on_turn();
            let idx = r.out.record.turns.len() - 1;
            if chops_on && !r.quiet && bucket.ready() {
                let cfg = team.chopsbuster.as_ref().expect("on");
                let fired: Vec<Trigger> = r
                    .triggers_after(role, idx)
                    .into_iter()
                    .filter(|t| chops::trigger_on(cfg, *t))
                    .collect();
                if let Some(t) = fired.first() {
                    r.chops_turn(*t, round, &mut bucket);
                }
            }
            if decision == Some(Decision::Done) {
                done = true;
                break 'rounds;
            }
        }
    }
    r.out.record.done = done;
    r.out.record.rounds = rounds;
    r.grade_and_score();
    r.out.end_ns = now_ns();
    #[allow(clippy::cast_precision_loss)]
    {
        r.out.record.wall_s = (r.out.end_ns - r.out.start_ns) as f64 / 1e9;
    }
    Ok(r.out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_json_from_fences_and_prose() {
        assert_eq!(extract_json("```json\n{\"a\":1}\n```").unwrap()["a"], 1);
        assert_eq!(
            extract_json("Sure: {\"a\": {\"b\": 2}} done").unwrap()["a"]["b"],
            2
        );
        assert!(extract_json("no json here").is_none());
        assert!(extract_json("[1,2]").is_none());
    }

    #[test]
    fn to_accepts_a_string_or_a_list() {
        assert_eq!(str_list(&json!("leader")), vec!["leader"]);
        assert_eq!(str_list(&json!(["a", "b"])), vec!["a", "b"]);
        assert_eq!(str_list(&json!(3)), Vec::<String>::new());
    }
}
