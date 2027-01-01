//! The Monte Carlo forecast (docs/workgraph.md): finish times of every node
//! and of the program, and each node's share of passes on the critical
//! path. A fixed seed, so the same inputs give the same output.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::WorkGraph;
use super::dist::{Fit, Rng};
use super::plan::Plan;

/// The seed of every forecast.
pub const SEED: u64 = 0x0F0E_CA57_2026_0043;

/// The longest duration one draw may take (ten years, seconds): the
/// predictive tails are heavy with few samples.
const MAX_DRAW: f64 = 3.2e8;

/// P10, P50 and P90 of a finish time (Unix seconds).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Range {
    /// 10th percentile.
    pub p10: i64,
    /// Median.
    pub p50: i64,
    /// 90th percentile.
    pub p90: i64,
}

/// When one node starts and finishes in one pass (Unix seconds). A done
/// node starts and finishes at its done time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    /// Its start; the time it became ready when that has passed, which does
    /// not say that anybody began it.
    pub start: i64,
    /// Its finish.
    pub end: i64,
}

/// One node's forecast.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NodeForecast {
    /// Its finish.
    pub finish: Range,
    /// Share of passes in which it was on the critical path.
    pub p_critical: f64,
}

/// The forecast of a whole graph.
#[derive(Debug, Clone, PartialEq)]
pub struct Forecast {
    /// Per node.
    pub nodes: BTreeMap<String, NodeForecast>,
    /// The goal's finish, or the latest sink's.
    pub program: Range,
}

fn range(mut v: Vec<i64>) -> Range {
    v.sort_unstable();
    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss
    )]
    let at = |q: f64| v[((v.len() - 1) as f64 * q).round() as usize];
    Range {
        p10: at(0.1),
        p50: at(0.5),
        p90: at(0.9),
    }
}

/// Simulate the remaining work `samples` times. `fits` are by kind; a node
/// with no fitted kind takes the plan's remaining time as fixed. `done`
/// and `ready` are as for [`super::plan::plan`].
#[allow(clippy::too_many_arguments)]
pub fn forecast(
    g: &WorkGraph,
    fits: &BTreeMap<String, Fit>,
    pl: &Plan,
    done: &BTreeMap<String, i64>,
    ready: &BTreeMap<String, i64>,
    now: i64,
    samples: u32,
    seed: u64,
) -> Forecast {
    forecast_spans(g, fits, pl, done, ready, now, samples, seed).0
}

/// [`forecast`], and each node's start and finish in every pass.
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::too_many_arguments,
    clippy::too_many_lines
)]
pub fn forecast_spans(
    g: &WorkGraph,
    fits: &BTreeMap<String, Fit>,
    pl: &Plan,
    done: &BTreeMap<String, i64>,
    ready: &BTreeMap<String, i64>,
    now: i64,
    samples: u32,
    seed: u64,
) -> (Forecast, BTreeMap<String, Vec<Span>>) {
    let order = g.topo_order();
    let idx: BTreeMap<&str, usize> = order
        .iter()
        .enumerate()
        .map(|(i, k)| (k.as_str(), i))
        .collect();
    let deps: Vec<Vec<usize>> = order
        .iter()
        .map(|id| {
            g.node(id).map_or_default(|n| {
                n.depends_on
                    .iter()
                    .filter_map(|d| idx.get(d.as_str()).copied())
                    .collect()
            })
        })
        .collect();
    let fit_of: Vec<Option<&Fit>> = order
        .iter()
        .map(|id| {
            g.node(id)
                .and_then(|n| n.kind.as_ref())
                .and_then(|k| fits.get(k))
        })
        .collect();
    let goal = g.goal.as_ref().and_then(|k| idx.get(k.as_str()).copied());
    let sinks: Vec<usize> = (0..order.len())
        .filter(|i| !deps.iter().any(|d| d.contains(i)))
        .collect();

    let n = order.len();
    let samples = samples.max(1);
    let mut rng = Rng::new(seed);
    let mut spans: Vec<Vec<Span>> = vec![Vec::with_capacity(samples as usize); n];
    let mut program = Vec::with_capacity(samples as usize);
    let mut critical = vec![0u32; n];
    let mut fin = vec![0i64; n];
    for _ in 0..samples {
        for (i, id) in order.iter().enumerate() {
            let span = if let Some(&at) = done.get(id) {
                Span { start: at, end: at }
            } else {
                let start = deps[i].iter().map(|&d| fin[d]).fold(now, i64::max);
                let fixed = pl.nodes.get(id).map_or(0, |p| p.remaining);
                let took = match (fit_of[i], ready.get(id)) {
                    (Some(f), Some(&since)) => {
                        let elapsed = (now - since).max(0) as f64;
                        (f.draw_after(&mut rng, elapsed) - elapsed).clamp(0.0, MAX_DRAW) as i64
                    }
                    (Some(f), None) => f.draw(&mut rng).clamp(0.0, MAX_DRAW) as i64,
                    (None, _) => fixed,
                };
                Span {
                    start: ready.get(id).map_or(start, |&since| since.min(start)),
                    end: start.saturating_add(took),
                }
            };
            fin[i] = span.end;
            spans[i].push(span);
        }
        // The end, then back along the dependency that finished last.
        let end = goal.or_else(|| {
            sinks
                .iter()
                .copied()
                .reduce(|a, b| if fin[b] > fin[a] { b } else { a })
        });
        let Some(mut cur) = end else { continue };
        program.push(fin[cur]);
        loop {
            if !done.contains_key(&order[cur]) {
                critical[cur] += 1;
            }
            match deps[cur]
                .iter()
                .copied()
                .reduce(|a, b| if fin[b] > fin[a] { b } else { a })
            {
                Some(d) => cur = d,
                None => break,
            }
        }
    }
    let nodes = order
        .iter()
        .enumerate()
        .map(|(i, id)| {
            (
                id.clone(),
                NodeForecast {
                    finish: range(spans[i].iter().map(|s| s.end).collect()),
                    p_critical: f64::from(critical[i]) / f64::from(samples),
                },
            )
        })
        .collect();
    let program = if program.is_empty() {
        Range {
            p10: now,
            p50: now,
            p90: now,
        }
    } else {
        range(program)
    };
    (
        Forecast { nodes, program },
        order.into_iter().zip(spans).collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::super::plan::plan;
    use super::*;

    const H: i64 = 3600;
    const T0: i64 = 1_800_000_000;

    fn graph(nodes: &str) -> WorkGraph {
        WorkGraph::parse(&format!(
            "schema_version: 1\nprogram: p\nkinds:\n  a: {{prior: {{median: 1h, p90: 2h}}}}\n  b: {{prior: {{median: 3h, p90: 5h}}}}\n  long: {{prior: {{median: 20h, p90: 30h}}}}\n  short: {{prior: {{median: 10m, p90: 20m}}}}\nnodes:\n{nodes}"
        ))
        .unwrap()
    }

    fn fits(g: &WorkGraph) -> BTreeMap<String, Fit> {
        g.kinds
            .iter()
            .filter_map(|(k, v)| WorkGraph::prior_fit(v).map(|f| (k.clone(), f)))
            .collect()
    }

    fn run(g: &WorkGraph, done: &BTreeMap<String, i64>, ready: &BTreeMap<String, i64>) -> Forecast {
        let pl = plan(g, done, ready, T0);
        forecast(g, &fits(g), &pl, done, ready, T0, 2000, SEED)
    }

    #[test]
    fn a_chain_of_two_kinds_adds_up_and_is_ordered() {
        let g = graph(
            "  - {id: x, owner: unassigned, kind: a, done: {kind: manual, approver: \"person:p\"}}\n  - {id: y, owner: unassigned, kind: b, depends_on: [x], done: {kind: manual, approver: \"person:p\"}}\n",
        );
        let ready = BTreeMap::from([("x".to_owned(), T0)]);
        let f = run(&g, &BTreeMap::new(), &ready);
        let p = f.program;
        assert!(p.p10 < p.p50 && p.p50 < p.p90, "{p:?}");
        // The median of a sum of log-normals is near the sum of medians.
        let sum = T0 + 4 * H;
        assert!((p.p50 - sum).abs() < H / 2, "{} vs {sum}", p.p50 - T0);
        assert_eq!(f.nodes["y"].finish, p);
        assert!(f.nodes["x"].finish.p50 < p.p50);
        assert!((f.nodes["x"].p_critical - 1.0).abs() < 1e-9);
    }

    #[test]
    fn a_done_node_has_a_zero_width_range_at_its_done_time() {
        let g = graph(
            "  - {id: x, owner: unassigned, kind: a, done: {kind: manual, approver: \"person:p\"}}\n  - {id: y, owner: unassigned, kind: b, depends_on: [x], done: {kind: manual, approver: \"person:p\"}}\n",
        );
        let done = BTreeMap::from([("x".to_owned(), T0 - H)]);
        let ready = BTreeMap::from([("y".to_owned(), T0 - H)]);
        let f = run(&g, &done, &ready);
        let at = T0 - H;
        assert_eq!(
            f.nodes["x"].finish,
            Range {
                p10: at,
                p50: at,
                p90: at
            }
        );
        assert!(f.nodes["x"].p_critical.abs() < 1e-9);
        // y has run an hour already: it finishes after now.
        assert!(f.nodes["y"].finish.p10 >= T0);
    }

    #[test]
    fn the_much_longer_parallel_branch_is_critical() {
        let g = graph(
            "  - {id: s, owner: unassigned, kind: short, done: {kind: manual, approver: \"person:p\"}}\n  - {id: l, owner: unassigned, kind: long, done: {kind: manual, approver: \"person:p\"}}\n  - {id: end, owner: unassigned, kind: short, depends_on: [s, l], done: {kind: manual, approver: \"person:p\"}}\n",
        );
        let ready = BTreeMap::from([("s".to_owned(), T0), ("l".to_owned(), T0)]);
        let f = run(&g, &BTreeMap::new(), &ready);
        assert!(f.nodes["l"].p_critical > 0.99, "{:?}", f.nodes["l"]);
        assert!(f.nodes["s"].p_critical < 0.01, "{:?}", f.nodes["s"]);
        assert!((f.nodes["end"].p_critical - 1.0).abs() < 1e-9);
        // Deterministic with the fixed seed.
        assert_eq!(f, run(&g, &BTreeMap::new(), &ready));
    }

    #[test]
    fn a_span_starts_when_its_dependency_ends_in_the_same_pass() {
        let g = graph(
            "  - {id: x, owner: unassigned, kind: a, done: {kind: manual, approver: \"person:p\"}}\n  - {id: y, owner: unassigned, kind: b, depends_on: [x], done: {kind: manual, approver: \"person:p\"}}\n",
        );
        let ready = BTreeMap::from([("x".to_owned(), T0 - H)]);
        let pl = plan(&g, &BTreeMap::new(), &ready, T0);
        let (f, s) = forecast_spans(&g, &fits(&g), &pl, &BTreeMap::new(), &ready, T0, 200, SEED);
        assert_eq!(s["x"].len(), 200);
        assert!(s["x"].iter().all(|s| s.start == T0 - H && s.end >= T0));
        assert!(s["x"].iter().zip(&s["y"]).all(|(x, y)| y.start == x.end));
        assert_eq!(f.nodes["y"].finish, f.program);
    }

    #[test]
    fn a_node_without_a_kind_takes_its_expect() {
        let g = graph(
            "  - {id: x, owner: unassigned, expect: 2h, done: {kind: manual, approver: \"person:p\"}}\n  - {id: y, owner: unassigned, expect: 1h, depends_on: [x], done: {kind: manual, approver: \"person:p\"}}\n",
        );
        let f = run(&g, &BTreeMap::new(), &BTreeMap::new());
        let at = T0 + 3 * H;
        assert_eq!(
            f.program,
            Range {
                p10: at,
                p50: at,
                p90: at
            }
        );
    }
}
