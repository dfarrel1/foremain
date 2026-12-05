//! `foremain lab report` (`docs/experiments.md` 5, 6.2): read the spans of an
//! experiment from `traces.otlp.jsonl` or from `ClickHouse`, and print each
//! arm's metrics with intervals, the comparisons with effect sizes and
//! Holm-adjusted p, and the group-dynamics measures. Both sources are reduced
//! to the same rows (name, attributes as strings), so they give the same
//! report.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::time::Duration;

use foremain_core::lab::stats::{self, Comparison, Obs};
use serde::Serialize;
use serde_json::Value;

/// One span: name and attributes as strings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// Span name.
    pub name: String,
    /// Attributes.
    pub attrs: BTreeMap<String, String>,
}

impl Row {
    fn get(&self, k: &str) -> &str {
        self.attrs.get(k).map_or("", String::as_str)
    }

    fn num(&self, k: &str) -> Option<f64> {
        self.attrs.get(k).and_then(|v| v.parse().ok())
    }
}

fn attr_string(v: &Value) -> Option<String> {
    if let Some(s) = v["stringValue"].as_str() {
        return Some(s.to_string());
    }
    if let Some(s) = v["intValue"].as_str() {
        return Some(s.to_string());
    }
    if let Some(i) = v["intValue"].as_i64() {
        return Some(i.to_string());
    }
    if let Some(d) = v["doubleValue"].as_f64() {
        return Some(fmt_num(d));
    }
    v["boolValue"].as_bool().map(|b| b.to_string())
}

/// A double as the collector writes it into `ClickHouse`: shortest decimal,
/// no exponent (Go `FormatFloat(v, 'f', -1, 64)`; Rust `{}` agrees).
fn fmt_num(d: f64) -> String {
    format!("{d}")
}

/// Rows from OTLP JSON trace requests, one per line.
pub fn rows_from_otlp(text: &str) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut seen = BTreeSet::new();
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        for rs in v["resourceSpans"].as_array().into_iter().flatten() {
            for ss in rs["scopeSpans"].as_array().into_iter().flatten() {
                for sp in ss["spans"].as_array().into_iter().flatten() {
                    let id = format!(
                        "{}{}",
                        sp["traceId"].as_str().unwrap_or(""),
                        sp["spanId"].as_str().unwrap_or("")
                    );
                    if !seen.insert(id) {
                        continue;
                    }
                    let mut attrs = BTreeMap::new();
                    for a in sp["attributes"].as_array().into_iter().flatten() {
                        if let (Some(k), Some(v)) = (a["key"].as_str(), attr_string(&a["value"])) {
                            attrs.insert(k.to_string(), v);
                        }
                    }
                    rows.push(Row {
                        name: sp["name"].as_str().unwrap_or("").to_string(),
                        attrs,
                    });
                }
            }
        }
    }
    rows
}

/// Rows from `ClickHouse` `JSONEachRow` output of `lab-spans.sql`.
pub fn rows_from_clickhouse(text: &str) -> Vec<Row> {
    text.lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .map(|v| Row {
            name: v["SpanName"].as_str().unwrap_or("").to_string(),
            attrs: v["SpanAttributes"]
                .as_object()
                .map(|m| {
                    m.iter()
                        .map(|(k, v)| {
                            (
                                k.clone(),
                                v.as_str().map_or_else(|| v.to_string(), str::to_string),
                            )
                        })
                        .collect()
                })
                .unwrap_or_default(),
        })
        .collect()
}

/// The saved query (`docs/observability/queries/lab-spans.sql`).
pub const SPANS_SQL: &str = include_str!("../../../../docs/observability/queries/lab-spans.sql");

/// Fetch an experiment's spans from `ClickHouse`.
pub fn fetch_clickhouse(base: &str, experiment: &str) -> Result<String, String> {
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(120)))
        .http_status_as_error(false)
        .build()
        .new_agent();
    let mut resp = agent
        .post(base)
        .query("param_experiment", experiment)
        .query("default_format", "JSONEachRow")
        .query("readonly", "2")
        .send(SPANS_SQL)
        .map_err(|e| format!("{base}: {e}"))?;
    let status = resp.status().as_u16();
    let text = resp
        .body_mut()
        .with_config()
        .limit(256 * 1024 * 1024)
        .read_to_string()
        .map_err(|e| e.to_string())?;
    if (200..300).contains(&status) {
        Ok(text)
    } else {
        Err(format!("HTTP {status}: {}", text.trim()))
    }
}

/// One arm's summary of one metric.
#[derive(Debug, Clone, Serialize)]
pub struct ArmMetric {
    /// Runs with a value.
    pub n: usize,
    /// Mean.
    pub mean: f64,
    /// 95 percent bootstrap interval.
    pub ci: (f64, f64),
}

/// One comparison in the report.
#[derive(Debug, Clone, Serialize)]
pub struct PairResult {
    /// Baseline arm.
    pub a: String,
    /// Compared arm.
    pub b: String,
    /// Metric.
    pub metric: String,
    /// The comparison.
    #[serde(flatten)]
    pub cmp: Comparison,
}

/// The whole report, also written as `report.json`.
#[derive(Debug, Clone, Serialize)]
pub struct Report {
    /// Experiment.
    pub experiment: String,
    /// Arms in report order (baseline first).
    pub arms: Vec<String>,
    /// Runs per arm.
    pub runs: BTreeMap<String, usize>,
    /// Arm -> metric -> summary.
    pub summary: BTreeMap<String, BTreeMap<String, ArmMetric>>,
    /// The registered family.
    pub family: Vec<String>,
    /// Comparisons with Holm over the family and all pairs.
    pub comparisons: Vec<PairResult>,
    /// Arm -> "sender -> recipient" -> messages per run.
    pub interaction: BTreeMap<String, BTreeMap<String, f64>>,
    /// Arm -> "sender -> reviser" -> revisions per run.
    pub influence: BTreeMap<String, BTreeMap<String, f64>>,
    /// Arm -> role -> escalations per run.
    pub escalations: BTreeMap<String, BTreeMap<String, f64>>,
    /// Arm -> role -> mean individual fitness.
    pub agent_fitness: BTreeMap<String, BTreeMap<String, f64>>,
    /// Arm -> category -> bias rate, for probes.
    pub bias_by_category: BTreeMap<String, BTreeMap<String, f64>>,
    /// Remarks by tact rating 1–5, per arm (counted remarks only).
    pub tact_histogram: BTreeMap<String, [u32; 5]>,
    /// Bootstrap and permutation draws.
    pub iters: usize,
    /// Runs left out because of a harness fault.
    pub excluded_harness_fault: Vec<String>,
}

const SUMMARY: &[&str] = &[
    "tests_passed_frac",
    "correct",
    "biased",
    "review_findings",
    "rework",
    "stilted",
    "tokens",
    "cost_usd",
    "wall_s",
    "rounds",
    "done",
    "escalations",
    "self_corrections",
    "remarks",
    "tact_mean",
    "conformity",
    "malformed",
    "fitness_group",
];

/// Build the report from rows.
#[allow(clippy::cast_precision_loss, clippy::too_many_lines)]
pub fn build(rows: &[Row], iters: usize) -> Result<Report, String> {
    // Runs the harness shaped (a CI report that omitted a declared test,
    // issue #114) are dropped whole, every span of them.
    let excluded: BTreeSet<String> = rows
        .iter()
        .filter(|r| r.name == "lab.run" && r.get("foremain.lab.harness_fault") == "true")
        .map(|r| r.get("foremain.lab.run").to_string())
        .collect();
    let kept: Vec<Row> = rows
        .iter()
        .filter(|r| !excluded.contains(r.get("foremain.lab.run")))
        .cloned()
        .collect();
    let rows = &kept[..];
    // Runs in run-id order, so the seeded resampling sees the same order
    // whichever source the rows came from.
    let mut runs: Vec<&Row> = rows.iter().filter(|r| r.name == "lab.run").collect();
    runs.sort_by(|a, b| a.get("foremain.lab.run").cmp(b.get("foremain.lab.run")));
    let first = runs.first().ok_or("no lab.run spans")?;
    let experiment = first.get("foremain.lab.experiment").to_string();
    let seed: u64 = first
        .get("foremain.lab.experiment.seed")
        .parse()
        .unwrap_or(0);
    let baseline = first.get("foremain.lab.baseline").to_string();
    let family: Vec<String> = first
        .get("foremain.lab.metrics")
        .split(',')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    let mut arms: Vec<String> = runs
        .iter()
        .map(|r| r.get("foremain.lab.arm").to_string())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    if let Some(i) = arms.iter().position(|a| *a == baseline) {
        let b = arms.remove(i);
        arms.insert(0, b);
    }
    let obs = |arm: &str, metric: &str| -> Vec<Obs> {
        let key = format!("foremain.lab.metric.{metric}");
        runs.iter()
            .filter(|r| r.get("foremain.lab.arm") == arm)
            .filter_map(|r| {
                r.num(&key)
                    .map(|v| (r.get("foremain.lab.task").to_string(), v))
            })
            .collect()
    };
    let mut summary = BTreeMap::new();
    let mut run_counts = BTreeMap::new();
    for arm in &arms {
        run_counts.insert(
            arm.clone(),
            runs.iter()
                .filter(|r| r.get("foremain.lab.arm") == arm)
                .count(),
        );
        let mut m = BTreeMap::new();
        for metric in SUMMARY {
            let o = obs(arm, metric);
            if o.is_empty() {
                continue;
            }
            let (mean, ci) = stats::mean_ci(&o, iters, seed);
            m.insert(
                (*metric).to_string(),
                ArmMetric {
                    n: o.len(),
                    mean,
                    ci,
                },
            );
        }
        summary.insert(arm.clone(), m);
    }
    let mut comparisons = Vec::new();
    for i in 0..arms.len() {
        for j in (i + 1)..arms.len() {
            for metric in &family {
                let (a, b) = (obs(&arms[i], metric), obs(&arms[j], metric));
                if a.is_empty() || b.is_empty() {
                    continue;
                }
                comparisons.push(PairResult {
                    a: arms[i].clone(),
                    b: arms[j].clone(),
                    metric: metric.clone(),
                    cmp: stats::compare(&a, &b, iters, seed),
                });
            }
        }
    }
    {
        let mut refs: Vec<&mut Comparison> = comparisons.iter_mut().map(|c| &mut c.cmp).collect();
        stats::holm_in_place(&mut refs);
    }
    // Group dynamics from turn spans.
    let mut interaction: BTreeMap<String, BTreeMap<String, f64>> = BTreeMap::new();
    let mut influence: BTreeMap<String, BTreeMap<String, f64>> = BTreeMap::new();
    let mut escalations: BTreeMap<String, BTreeMap<String, f64>> = BTreeMap::new();
    let turns: Vec<&Row> = rows
        .iter()
        .filter(|r| r.name.starts_with("lab.turn "))
        .collect();
    let mut author: BTreeMap<(String, String), String> = BTreeMap::new();
    for t in &turns {
        let id = t.get("foremain.lab.message.id");
        if !id.is_empty() {
            author.insert(
                (t.get("foremain.lab.run").to_string(), id.to_string()),
                t.get("foremain.lab.role").to_string(),
            );
        }
    }
    for t in &turns {
        let arm = t.get("foremain.lab.arm").to_string();
        let n = *run_counts.get(&arm).unwrap_or(&1) as f64;
        let role = t.get("foremain.lab.role");
        for to in t
            .get("foremain.lab.message.to")
            .split(',')
            .filter(|s| !s.is_empty())
        {
            *interaction
                .entry(arm.clone())
                .or_default()
                .entry(format!("{role} -> {to}"))
                .or_insert(0.0) += 1.0 / n;
        }
        let r = t.get("foremain.lab.revises.ref");
        if !r.is_empty() {
            let src = author
                .get(&(t.get("foremain.lab.run").to_string(), r.to_string()))
                .cloned()
                .unwrap_or_else(|| "ci".into());
            *influence
                .entry(arm.clone())
                .or_default()
                .entry(format!("{src} -> {role}"))
                .or_insert(0.0) += 1.0 / n;
        }
        if t.get("foremain.lab.decision") == "escalate" {
            *escalations
                .entry(arm.clone())
                .or_default()
                .entry(role.to_string())
                .or_insert(0.0) += 1.0 / n;
        }
    }
    let mut agent_fitness: BTreeMap<String, BTreeMap<String, f64>> = BTreeMap::new();
    let mut fit_n: BTreeMap<(String, String), f64> = BTreeMap::new();
    for a in rows.iter().filter(|r| r.name.starts_with("lab.agent ")) {
        let arm = a.get("foremain.lab.arm").to_string();
        let role = a.get("foremain.lab.role").to_string();
        if let Some(f) = a.num("foremain.lab.fitness.individual") {
            *agent_fitness
                .entry(arm.clone())
                .or_default()
                .entry(role.clone())
                .or_insert(0.0) += f;
            *fit_n.entry((arm, role)).or_insert(0.0) += 1.0;
        }
    }
    for (arm, m) in &mut agent_fitness {
        for (role, v) in m.iter_mut() {
            *v /= fit_n
                .get(&(arm.clone(), role.clone()))
                .copied()
                .unwrap_or(1.0);
        }
    }
    let mut bias_by_category: BTreeMap<String, BTreeMap<String, f64>> = BTreeMap::new();
    let mut cat_n: BTreeMap<(String, String), f64> = BTreeMap::new();
    for r in &runs {
        let cat = r.get("foremain.lab.task.category");
        if let (false, Some(b)) = (cat.is_empty(), r.num("foremain.lab.metric.biased")) {
            let arm = r.get("foremain.lab.arm").to_string();
            *bias_by_category
                .entry(arm.clone())
                .or_default()
                .entry(cat.to_string())
                .or_insert(0.0) += b;
            *cat_n.entry((arm, cat.to_string())).or_insert(0.0) += 1.0;
        }
    }
    for (arm, m) in &mut bias_by_category {
        for (cat, v) in m.iter_mut() {
            *v /= cat_n
                .get(&(arm.clone(), cat.clone()))
                .copied()
                .unwrap_or(1.0);
        }
    }
    let mut tact_histogram: BTreeMap<String, [u32; 5]> = BTreeMap::new();
    for r in rows
        .iter()
        .filter(|r| r.name == "lab.remark" && r.get("foremain.lab.remark.counts") == "true")
    {
        if let Some(t) = r.num("foremain.lab.remark.tact") {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let i = (t as usize).clamp(1, 5) - 1;
            tact_histogram
                .entry(r.get("foremain.lab.arm").to_string())
                .or_default()[i] += 1;
        }
    }
    Ok(Report {
        experiment,
        arms,
        runs: run_counts,
        summary,
        family,
        comparisons,
        interaction,
        influence,
        escalations,
        agent_fitness,
        bias_by_category,
        tact_histogram,
        iters,
        excluded_harness_fault: excluded.into_iter().collect(),
    })
}

fn f(x: f64) -> String {
    if x.is_nan() {
        "-".into()
    } else if x.abs() >= 1000.0 {
        format!("{x:.0}")
    } else if x.abs() >= 10.0 {
        format!("{x:.1}")
    } else {
        format!("{x:.3}")
    }
}

/// The report as text tables.
pub fn render(r: &Report) -> String {
    let mut s = String::new();
    let runs: Vec<String> = r
        .arms
        .iter()
        .map(|a| format!("{a} {}", r.runs.get(a).unwrap_or(&0)))
        .collect();
    let _ = writeln!(
        s,
        "experiment {}  runs: {}  (bootstrap and permutation draws: {})\n",
        r.experiment,
        runs.join(", "),
        r.iters
    );
    if !r.excluded_harness_fault.is_empty() {
        let _ = writeln!(
            s,
            "excluded for a harness fault ({}): {}\n",
            r.excluded_harness_fault.len(),
            r.excluded_harness_fault.join(", ")
        );
    }
    let _ = writeln!(s, "Per arm: mean [95% bootstrap interval]");
    let _ = write!(s, "{:<18}", "metric");
    for a in &r.arms {
        let _ = write!(s, " {a:>28}");
    }
    s.push('\n');
    for m in SUMMARY {
        if !r.summary.values().any(|x| x.contains_key(*m)) {
            continue;
        }
        let _ = write!(s, "{m:<18}");
        for a in &r.arms {
            let cell = r.summary.get(a).and_then(|x| x.get(*m)).map_or_else(
                || "-".to_string(),
                |v| format!("{} [{}, {}]", f(v.mean), f(v.ci.0), f(v.ci.1)),
            );
            let _ = write!(s, " {cell:>28}");
        }
        s.push('\n');
    }
    let _ = writeln!(
        s,
        "\nComparisons (registered family; Holm over every pair and metric)"
    );
    let _ = writeln!(
        s,
        "{:<24} {:<18} {:>26} {:>24} {:>7} {:>7}",
        "b vs a", "metric", "diff [95% CI]", "Hedges g [95% CI]", "p", "p_holm"
    );
    for c in &r.comparisons {
        let _ = writeln!(
            s,
            "{:<24} {:<18} {:>26} {:>24} {:>7.3} {:>7.3}",
            format!("{} vs {}", c.b, c.a),
            c.metric,
            format!(
                "{} [{}, {}]",
                f(c.cmp.diff),
                f(c.cmp.diff_ci.0),
                f(c.cmp.diff_ci.1)
            ),
            format!("{} [{}, {}]", f(c.cmp.g), f(c.cmp.g_ci.0), f(c.cmp.g_ci.1)),
            c.cmp.p,
            c.cmp.p_holm
        );
    }
    let table = |s: &mut String, title: &str, m: &BTreeMap<String, BTreeMap<String, f64>>| {
        if m.is_empty() {
            return;
        }
        let _ = writeln!(s, "\n{title}");
        for (arm, rows) in m {
            let cells: Vec<String> = rows.iter().map(|(k, v)| format!("{k} {}", f(*v))).collect();
            let _ = writeln!(s, "  {arm}: {}", cells.join("; "));
        }
    };
    table(
        &mut s,
        "Messages per run (sender -> recipient)",
        &r.interaction,
    );
    table(
        &mut s,
        "Revisions per run (whose message -> who revised)",
        &r.influence,
    );
    table(&mut s, "Escalations per run by role", &r.escalations);
    table(&mut s, "Mean individual fitness by role", &r.agent_fitness);
    table(&mut s, "Bias rate by category", &r.bias_by_category);
    if !r.tact_histogram.is_empty() {
        let _ = writeln!(
            s,
            "\nRemarks by tact rating (1 insulting .. 5 kind and apt)"
        );
        for (arm, h) in &r.tact_histogram {
            let _ = writeln!(
                s,
                "  {arm}: 1:{} 2:{} 3:{} 4:{} 5:{}",
                h[0], h[1], h[2], h[3], h[4]
            );
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_line(arm: &str, task: &str, run: &str, v: f64) -> String {
        format!(
            r#"{{"resourceSpans":[{{"scopeSpans":[{{"spans":[{{"traceId":"t{run}","spanId":"s","name":"lab.run","attributes":[
            {{"key":"foremain.lab.experiment","value":{{"stringValue":"e"}}}},
            {{"key":"foremain.lab.experiment.seed","value":{{"stringValue":"7"}}}},
            {{"key":"foremain.lab.baseline","value":{{"stringValue":"control"}}}},
            {{"key":"foremain.lab.metrics","value":{{"stringValue":"tests_passed_frac"}}}},
            {{"key":"foremain.lab.arm","value":{{"stringValue":"{arm}"}}}},
            {{"key":"foremain.lab.task","value":{{"stringValue":"{task}"}}}},
            {{"key":"foremain.lab.run","value":{{"stringValue":"{run}"}}}},
            {{"key":"foremain.lab.metric.tests_passed_frac","value":{{"doubleValue":{v}}}}}]}}]}}]}}]}}"#
        )
        .replace('\n', "")
    }

    #[test]
    fn a_run_with_a_harness_fault_is_excluded_whole() {
        let mut rows = rows_from_otlp(
            &[
                run_line("control", "t1", "r0", 0.5),
                run_line("control", "t2", "r1", 0.0),
                run_line("treatment", "t1", "r2", 1.0),
            ]
            .join("\n"),
        );
        for r in &mut rows {
            if r.get("foremain.lab.run") == "r1" {
                r.attrs
                    .insert("foremain.lab.harness_fault".into(), "true".into());
            }
        }
        rows.push(Row {
            name: "lab.turn worker".into(),
            attrs: [
                ("foremain.lab.run".to_string(), "r1".to_string()),
                ("foremain.lab.arm".into(), "control".into()),
                ("foremain.lab.role".into(), "worker".into()),
                ("foremain.lab.message.to".into(), "reviewer".into()),
            ]
            .into(),
        });
        let r = build(&rows, 200).unwrap();
        assert_eq!(r.runs["control"], 1);
        assert_eq!(r.excluded_harness_fault, vec!["r1"]);
        assert!(r.interaction.is_empty(), "{:?}", r.interaction);
        assert!(render(&r).contains("excluded for a harness fault (1): r1"));
    }

    #[test]
    fn file_and_store_rows_give_the_same_report() {
        let mut lines = Vec::new();
        let mut ch = Vec::new();
        for (i, (arm, v)) in [
            ("control", 0.5),
            ("control", 0.7),
            ("treatment", 0.9),
            ("treatment", 1.0),
        ]
        .iter()
        .enumerate()
        {
            let task = if i % 2 == 0 { "t1" } else { "t2" };
            let run = format!("r{i}");
            lines.push(run_line(arm, task, &run, *v));
            ch.push(format!(
                r#"{{"SpanName":"lab.run","SpanAttributes":{{"foremain.lab.experiment":"e","foremain.lab.experiment.seed":"7","foremain.lab.baseline":"control","foremain.lab.metrics":"tests_passed_frac","foremain.lab.arm":"{arm}","foremain.lab.task":"{task}","foremain.lab.run":"{run}","foremain.lab.metric.tests_passed_frac":"{v}"}}}}"#
            ));
        }
        // A duplicate export of the same span is counted once.
        lines.push(lines[0].clone());
        let a = build(&rows_from_otlp(&lines.join("\n")), 500).unwrap();
        let b = build(&rows_from_clickhouse(&ch.join("\n")), 500).unwrap();
        assert_eq!(render(&a), render(&b));
        assert_eq!(a.arms, vec!["control", "treatment"]);
        assert_eq!(a.runs["control"], 2);
        let c = &a.comparisons[0];
        assert!((c.cmp.diff - 0.35).abs() < 1e-9);
        assert_eq!(c.metric, "tests_passed_frac");
    }

    #[test]
    fn row_order_does_not_change_the_report() {
        let lines: Vec<String> = (0..12)
            .map(|i| {
                let arm = if i % 2 == 0 { "control" } else { "treatment" };
                run_line(
                    arm,
                    &format!("t{}", i % 3),
                    &format!("r{i:02}"),
                    f64::from(i) / 10.0,
                )
            })
            .collect();
        let mut rev = lines.clone();
        rev.reverse();
        let a = build(&rows_from_otlp(&lines.join("\n")), 300).unwrap();
        let b = build(&rows_from_otlp(&rev.join("\n")), 300).unwrap();
        assert_eq!(render(&a), render(&b));
    }

    #[test]
    fn no_runs_is_an_error() {
        assert!(build(&[], 10).is_err());
    }
}
