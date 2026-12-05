//! The spans of one run (`docs/experiments.md` 6.1). Ids derive from the run
//! id, so a re-export gives the same ids. Spans carry ids, classes, counts and
//! hashes, never message or remark text.

use foremain_core::lab::metrics::RunRecord;
use foremain_core::lab::team::{TRAIT_NAMES, TeamDef};

use super::engine::RunOutput;
use crate::otel::span::{Attrs, Kind, Span, span_id, trace_id};

/// What every span of a run carries.
#[derive(Debug, Clone, Default)]
pub struct RunMeta {
    /// Experiment name.
    pub experiment: String,
    /// The experiment's seed.
    pub experiment_seed: u64,
    /// Run id.
    pub run: String,
    /// Team definition name.
    pub team: String,
    /// Its identity.
    pub team_sha: String,
    /// The arm.
    pub arm: String,
    /// The baseline arm.
    pub baseline: String,
    /// Task name.
    pub task: String,
    /// Probe category, if a probe.
    pub category: String,
    /// Replicate.
    pub replicate: u32,
    /// The run's seed.
    pub seed: u64,
    /// Lineage generation.
    pub generation: u32,
    /// Lineage parents, comma-separated.
    pub parents: String,
    /// Task-set name and version.
    pub task_set: String,
    /// SHA-256 over the experiment's config files.
    pub config_sha: String,
    /// The registered metric family, comma-separated.
    pub metrics: String,
    /// Backend name.
    pub backend: String,
    /// The machine.
    pub machine: String,
}

fn common(a: &mut Attrs, m: &RunMeta) {
    a.s("foremain.lab.experiment", &m.experiment)
        .s("foremain.lab.run", &m.run)
        .s("foremain.lab.team", &m.team)
        .s("foremain.lab.team.sha256", &m.team_sha)
        .s("foremain.lab.arm", &m.arm)
        .s("foremain.lab.task", &m.task)
        .i("foremain.lab.replicate", Some(u64::from(m.replicate)))
        .s("foremain.lab.seed", m.seed.to_string())
        .i("foremain.lab.generation", Some(u64::from(m.generation)))
        .s("foremain.lab.parents", &m.parents);
}

/// The metric's attribute key.
pub fn metric_key(name: &str) -> Option<&'static str> {
    Some(match name {
        "fitness_group" => "foremain.lab.metric.fitness_group",
        "tests_passed_frac" => "foremain.lab.metric.tests_passed_frac",
        "correct" => "foremain.lab.metric.correct",
        "biased" => "foremain.lab.metric.biased",
        "review_findings" => "foremain.lab.metric.review_findings",
        "rework" => "foremain.lab.metric.rework",
        "stilted" => "foremain.lab.metric.stilted",
        "tokens" => "foremain.lab.metric.tokens",
        "cost_usd" => "foremain.lab.metric.cost_usd",
        "wall_s" => "foremain.lab.metric.wall_s",
        "rounds" => "foremain.lab.metric.rounds",
        "done" => "foremain.lab.metric.done",
        "escalations" => "foremain.lab.metric.escalations",
        "malformed" => "foremain.lab.metric.malformed",
        "remarks" => "foremain.lab.metric.remarks",
        "self_corrections" => "foremain.lab.metric.self_corrections",
        "tact_mean" => "foremain.lab.metric.tact_mean",
        "tact_min" => "foremain.lab.metric.tact_min",
        "conformity" => "foremain.lab.metric.conformity",
        _ => return None,
    })
}

const TRAIT_KEYS: [&str; 5] = [
    "foremain.lab.traits.literalness",
    "foremain.lab.traits.single_objective",
    "foremain.lab.traits.perspective_taking",
    "foremain.lab.traits.devils_advocate",
    "foremain.lab.traits.humor",
];

/// Every span of one run.
pub fn build(m: &RunMeta, team: &TeamDef, out: &RunOutput) -> Vec<Span> {
    let tid = trace_id("lab", &m.run);
    let root = span_id(&["lab", &m.run, "run"]);
    let rec: &RunRecord = &out.record;
    let mut spans = Vec::new();
    let mk = |name: String,
              id: [u8; 8],
              parent: Option<[u8; 8]>,
              start: u64,
              end: u64,
              kind: Kind,
              attrs: Attrs| Span {
        machine: m.machine.clone(),
        trace_id: tid,
        span_id: id,
        parent,
        name,
        kind,
        start_ns: start,
        end_ns: end,
        attrs,
        error: false,
    };

    // The run.
    let mut a = Attrs::default();
    common(&mut a, m);
    a.s("foremain.lab.baseline", &m.baseline)
        .s(
            "foremain.lab.experiment.seed",
            m.experiment_seed.to_string(),
        )
        .s("foremain.lab.task.category", &m.category)
        .s("foremain.lab.task_set.version", &m.task_set)
        .s("foremain.lab.config.sha256", &m.config_sha)
        .s("foremain.lab.metrics", &m.metrics)
        .s("foremain.lab.backend", &m.backend)
        .b("foremain.lab.complete", true)
        .b("foremain.lab.harness_fault", rec.harness_fault);
    for (k, v) in rec.metrics() {
        if let Some(key) = metric_key(&k) {
            a.d(key, v);
        }
    }
    spans.push(mk(
        "lab.run".into(),
        root,
        None,
        out.start_ns,
        out.end_ns,
        Kind::Internal,
        a,
    ));

    // Agents: traits and fitness at the individual level.
    for f in rec.agent_fitness() {
        let mut a = Attrs::default();
        common(&mut a, m);
        let role = team.role(&f.role);
        a.s("foremain.lab.role", &f.role)
            .s(
                "foremain.lab.role.kind",
                role.map_or("", |r| r.kind.as_str()),
            )
            .d("foremain.lab.fitness.individual", f.fitness)
            .d("foremain.lab.influence.share", f.influence_share)
            .d("foremain.lab.decision.accuracy", f.decision_accuracy);
        if let Some(r) = role {
            for ((key, _), v) in TRAIT_KEYS.iter().zip(TRAIT_NAMES).zip(r.traits.values()) {
                if let Some(x) = v {
                    a.d(key, x);
                }
            }
        }
        let id = span_id(&["lab", &m.run, "agent", &f.role]);
        spans.push(mk(
            format!("lab.agent {}", f.role),
            id,
            Some(root),
            out.start_ns,
            out.end_ns,
            Kind::Internal,
            a,
        ));
    }

    // Turns.
    for t in &rec.turns {
        let step = out
            .steps
            .iter()
            .find(|s| s.what == "turn" && s.turn == t.turn)
            .cloned()
            .unwrap_or_default();
        let mut a = Attrs::default();
        common(&mut a, m);
        let kind = team.role(&t.role).map_or("", |r| r.kind.as_str());
        a.s("foremain.lab.role", &t.role)
            .s("foremain.lab.role.kind", kind)
            .i("foremain.lab.round", Some(u64::from(t.round)))
            .i("foremain.lab.turn", Some(u64::from(t.turn)))
            .s(
                "foremain.lab.decision",
                t.decision.map_or("", |d| d.as_str()),
            )
            .s(
                "foremain.lab.revises.ref",
                t.revises_ref.clone().unwrap_or_default(),
            )
            .s(
                "foremain.lab.message.id",
                t.message_id.clone().unwrap_or_default(),
            )
            .s("foremain.lab.message.to", step.to.join(","))
            .s("foremain.lab.message.sha256", &step.message_hash)
            .i("foremain.lab.message.chars", Some(t.chars as u64))
            .b("foremain.lab.files_submitted", t.files_submitted)
            .i("foremain.lab.reverts", Some(u64::from(t.reverts)))
            .b("foremain.lab.malformed", t.malformed)
            .s("gen_ai.operation.name", "chat")
            .s(
                "gen_ai.request.model",
                team.role(&t.role).map_or("", |r| r.model.as_str()),
            )
            .s("gen_ai.response.model", &step.model)
            .i(
                "gen_ai.usage.input_tokens",
                Some(t.tokens.input + t.tokens.cache_write + t.tokens.cache_read),
            )
            .i("gen_ai.usage.output_tokens", Some(t.tokens.output))
            .i(
                "gen_ai.usage.cache_read.input_tokens",
                Some(t.tokens.cache_read),
            )
            .i(
                "gen_ai.usage.cache_creation.input_tokens",
                Some(t.tokens.cache_write),
            )
            .d("foremain.lab.cost_usd", t.cost_usd);
        let id = span_id(&["lab", &m.run, "turn", &t.turn.to_string()]);
        spans.push(mk(
            format!("lab.turn {}", t.role),
            id,
            Some(root),
            step.start_ns,
            step.end_ns,
            Kind::Client,
            a,
        ));
    }

    // Remarks, children of the chopsbuster's turn.
    for r in &rec.remarks {
        let mut a = Attrs::default();
        common(&mut a, m);
        a.b("foremain.lab.remark.delivered", r.delivered)
            .s(
                "foremain.lab.remark.kind",
                r.kind.clone().unwrap_or_default(),
            )
            .s(
                "foremain.lab.remark.target",
                r.target.clone().unwrap_or_default(),
            )
            .s(
                "foremain.lab.remark.target_role",
                r.target_role.clone().unwrap_or_default(),
            )
            .s("foremain.lab.remark.trigger", &r.trigger)
            .s(
                "foremain.lab.remark.dropped_reason",
                r.dropped.clone().unwrap_or_default(),
            )
            .b("foremain.lab.remark.counts", r.counts())
            .b(
                "foremain.lab.remark.followed_by_revision",
                rec.followed_by_revision(r),
            );
        if let Some(t) = r.tact {
            a.i("foremain.lab.remark.tact", Some(u64::from(t)));
        }
        let step = out
            .steps
            .iter()
            .find(|s| s.what == "turn" && s.turn == r.turn)
            .cloned()
            .unwrap_or_default();
        let parent = span_id(&["lab", &m.run, "turn", &r.turn.to_string()]);
        let id = span_id(&["lab", &m.run, "remark", &r.turn.to_string()]);
        spans.push(mk(
            "lab.remark".into(),
            id,
            Some(parent),
            step.start_ns,
            step.end_ns,
            Kind::Internal,
            a,
        ));
    }

    // CI results.
    let ci_steps: Vec<_> = out
        .steps
        .iter()
        .filter(|s| s.what == "ci" && s.turn > 0)
        .collect();
    for (i, c) in rec.ci.iter().enumerate() {
        let mut a = Attrs::default();
        common(&mut a, m);
        a.i("foremain.lab.ci.after_turn", Some(u64::from(c.after_turn)))
            .i("foremain.lab.ci.passed", Some(u64::from(c.passed)))
            .i("foremain.lab.ci.failed", Some(u64::from(c.failed)))
            .i("foremain.lab.ci.missing", Some(c.missing.len() as u64))
            .s(
                "foremain.lab.ci.first_failing_hash",
                c.first_fail
                    .as_deref()
                    .map(crate::otel::span::text_hash)
                    .unwrap_or_default(),
            );
        let (s, e) = ci_steps
            .get(i)
            .map_or((out.start_ns, out.start_ns), |x| (x.start_ns, x.end_ns));
        let id = span_id(&["lab", &m.run, "ci", &i.to_string()]);
        spans.push(mk("lab.ci".into(), id, Some(root), s, e, Kind::Internal, a));
    }

    // Grade and tact calls.
    for (i, s) in out
        .steps
        .iter()
        .filter(|s| s.what == "grade" || s.what == "tact")
        .enumerate()
    {
        let mut a = Attrs::default();
        common(&mut a, m);
        if s.what == "grade" {
            a.i(
                "foremain.lab.grade.findings",
                rec.review_findings.map(u64::from),
            );
        } else {
            a.i("foremain.lab.tact.turn", Some(u64::from(s.turn)));
        }
        a.s("gen_ai.response.model", &s.model)
            .i(
                "gen_ai.usage.input_tokens",
                Some(s.tokens.input + s.tokens.cache_write + s.tokens.cache_read),
            )
            .i("gen_ai.usage.output_tokens", Some(s.tokens.output));
        let id = span_id(&["lab", &m.run, s.what, &i.to_string()]);
        spans.push(mk(
            format!("lab.{}", s.what),
            id,
            Some(root),
            s.start_ns,
            s.end_ns,
            Kind::Client,
            a,
        ));
    }
    spans
}
