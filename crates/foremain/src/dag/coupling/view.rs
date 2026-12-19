//! What `foremain dag coupling` shows (design 51.9): the predictions under
//! the model as learned, the last day's surprises, the kinds not yet
//! proven, and the events behind one node. It writes nothing.

use std::path::Path;

use foremain_core::time::utc_seconds;
use foremain_workgraph::WorkGraph;
use foremain_workgraph::coupling::{self, Prediction, SubKind, predict};
use foremain_workgraph::moves::{self, Proposals};
use foremain_workgraph::observe::{Event, Mark, Model, PROVISIONAL_UNTIL, SCORE_WINDOW};
use foremain_workgraph::reconcile::Status;
use foremain_workgraph::signals::{Surprises, waiting_in};
use serde::Serialize;

use super::config::Config;
use super::step::{learned, other_in, read_events};
use super::{found, input, merge};
use crate::dag::gh::{Cache, Gh, GhApi};

/// Block events shown for one node.
const EVENTS_SHOWN: usize = 5;

/// The predictions and what they rest on.
#[derive(Debug, Serialize)]
pub struct View {
    /// The predictions.
    #[serde(flatten)]
    pub prediction: Prediction,
    /// The windows scored in the last day.
    pub surprises: Surprises,
    /// Kinds in use whose estimates are not proven yet (51.5).
    pub provisional: Vec<Unproven>,
    /// The move proposed for each coupled edge (51.7).
    pub moves: Proposals,
    /// What was wrong with the stored model.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    #[serde(skip)]
    events: Vec<Event>,
}

/// A provisional kind.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Unproven {
    /// The kind.
    pub kind: SubKind,
    /// Days on which an edge of it was scored.
    pub scored_days: u32,
    /// The share of its windows inside their interval, when any was scored.
    pub inside: Option<f64>,
}

impl View {
    /// Predict for these programs from the stored model and cache.
    pub fn read(
        dir: &Path,
        cfg: &Config,
        passes: &[(WorkGraph, Status)],
        api: &mut dyn GhApi,
        budget: usize,
        now: i64,
    ) -> Result<View, String> {
        let merged = merge(passes).ok_or("no graph")?;
        let l = learned(dir, now)?;
        // The rebuild names the lines that do not parse.
        let (events, _) = read_events(dir)?;
        let mut cache = Cache::load(&dir.join("cache.json"));
        let mut gh = Gh::new(api, &mut cache, now, 0, budget);
        let found = found(&merged.status, cfg, &mut gh);
        let provisional = |p: &Prediction, m: &Model| {
            let used: std::collections::BTreeSet<SubKind> =
                p.trials().iter().map(|t| t.kind).collect();
            used.into_iter()
                .filter(|k| m.is_provisional(*k))
                .map(|kind| {
                    let c = m.coverage.get(&kind).copied().unwrap_or_default();
                    Unproven {
                        kind,
                        scored_days: c.days,
                        inside: c.share(),
                    }
                })
                .collect()
        };
        let model = l.model.clone();
        let changes = found.substrates.clone();
        let prediction = predict(&input(
            &merged.graph,
            &merged.status,
            found,
            cfg.settings(),
            l.model,
        ));
        let moves = moves::propose(&moves::Input {
            graph: &merged.graph,
            status: &merged.status,
            prediction: &prediction,
            lengths: &merged.lengths,
            programs: &merged.programs,
            goals: &merged.goals,
            changes: &changes,
        })?;
        Ok(View {
            moves,
            provisional: provisional(&prediction, &model),
            prediction,
            surprises: Surprises::since(&events, now - SCORE_WINDOW),
            notes: l.lines,
            events,
        })
    }

    /// In lines, the `top` edges and owner pairs.
    pub fn render(&self, top: usize) -> String {
        let mut out = coupling::render(&self.prediction, top);
        out.push_str(&moves::render(&self.moves, top));
        out.push_str(&self.surprises.render());
        if !self.provisional.is_empty() {
            let kinds: Vec<String> = self
                .provisional
                .iter()
                .map(|u| match u.inside {
                    Some(s) if u.scored_days >= PROVISIONAL_UNTIL => {
                        format!("{} ({:.0}% inside their interval)", u.kind, s * 100.0)
                    }
                    _ => format!("{} ({} of {PROVISIONAL_UNTIL} days)", u.kind, u.scored_days),
                })
                .collect();
            out.push_str(&format!("provisional: {}\n", kinds.join(", ")));
        }
        for n in &self.notes {
            out.push_str(&format!("note: {n}\n"));
        }
        out
    }

    /// One node, by its full id: its estimates and the last events on its
    /// edges. `None` when it is not active.
    pub fn render_node(&self, id: &str) -> Option<String> {
        let mut out = coupling::render_node(&self.prediction, id)?;
        out.push_str(&moves::render_node(&self.moves, id));
        let on_it = self.events.iter().rev().filter_map(|e| match e {
            Event::Block {
                at,
                edge,
                mark,
                source,
                detail,
                ..
            } if waiting_in(edge) == id || other_in(edge) == Some(id) => Some(format!(
                "    {} {} {edge} ({source}){}\n",
                utc_seconds(*at),
                match mark {
                    Mark::Start => "blocked",
                    Mark::End => "free",
                },
                if detail.is_empty() {
                    String::new()
                } else {
                    format!(": {detail}")
                }
            )),
            _ => None,
        });
        let last: Vec<String> = on_it.take(EVENTS_SHOWN).collect();
        if !last.is_empty() {
            out.push_str("  last events, newest first:\n");
            out.extend(last);
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use foremain_workgraph::reconcile::{NodeStatus, Outcome};

    use super::*;

    const T0: i64 = 1_800_000_000;

    struct NoForge;

    impl GhApi for NoForge {
        fn call(&mut self, args: &[String]) -> Result<Option<String>, String> {
            Err(format!("not asked in this test: {}", args.join(" ")))
        }
    }

    #[test]
    fn the_view_shows_the_move_for_two_deploys_under_one_lock() {
        let g = WorkGraph::parse(
            r"
schema_version: 1
program: day
substrates: {'lock:staging': {capacity: 1}}
nodes:
  - {id: deploy-a, owner: 'session:one', uses: ['lock:staging']}
  - {id: deploy-b, owner: 'session:two', uses: ['lock:staging']}
",
        )
        .unwrap();
        let node = |id: &str, owner: &str| NodeStatus {
            id: id.into(),
            owner: owner.into(),
            outcome: Outcome::OnTrack,
            finish: T0 + 8 * 3600,
            ..NodeStatus::default()
        };
        let s = Status {
            at: T0,
            nodes: vec![
                node("deploy-a", "session:one"),
                node("deploy-b", "session:two"),
            ],
            ..Status::default()
        };
        let dir = tempfile::tempdir().unwrap();
        let v = View::read(
            dir.path(),
            &Config::default(),
            &[(g, s)],
            &mut NoForge,
            10,
            T0,
        )
        .unwrap();
        let m = &v.moves.moves[0];
        assert_eq!(m.on, "lock:staging");
        assert_eq!(m.nodes, ["day/deploy-a", "day/deploy-b"]);
        let text = v.render(5);
        assert!(text.contains("moves, the critical path first"), "{text}");
        assert!(
            text.contains(&format!("lock:staging ({:.1} h", m.wait_h)),
            "{text}"
        );
        let one = v.render_node("day/deploy-b").unwrap();
        assert!(one.contains("move for lock:staging: "), "{one}");
        assert!(one.contains("delivery no later"), "{one}");
        let json = serde_json::to_value(&v).unwrap();
        assert_eq!(json["moves"]["moves"][0]["on"], "lock:staging");
    }
}
