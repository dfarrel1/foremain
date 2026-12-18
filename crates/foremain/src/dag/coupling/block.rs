//! The step's last part (design 51.8): the moves, the holds, and each
//! program's `coupling` block in its `status.json`, which hunger and the
//! status surface read.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use foremain_workgraph::WorkGraph;
use foremain_workgraph::coupling::{Prediction, Substrate};
use foremain_workgraph::goldilocks::ready_of;
use foremain_workgraph::hold::{self, Block, Ledger};
use foremain_workgraph::moves;
use foremain_workgraph::observe::Model;
use foremain_workgraph::reconcile::Status;

use super::Merged;
use super::config::Config;
use crate::dag::write_json;

/// What the blocks are made from.
#[derive(Debug, Clone, Copy)]
pub struct From<'a> {
    /// The programs' passes.
    pub passes: &'a [(WorkGraph, Status)],
    /// The same, as one.
    pub merged: &'a Merged,
    /// The predictions of this step.
    pub prediction: &'a Prediction,
    /// The model after this step's update.
    pub model: &'a Model,
    /// Substrates each node's own changes show.
    pub changes: &'a BTreeMap<String, Vec<Substrate>>,
    /// The clock.
    pub now: i64,
}

/// [`write`], its failure a line: without the blocks hunger holds nothing
/// back (51.10).
pub fn lines(dir: &Path, cfg: &Config, f: &From<'_>) -> Vec<String> {
    write(dir, cfg, f).unwrap_or_else(|e| vec![format!("no holds or status block: {e}")])
}

/// Decide the holds, keep them in `holds.json`, and write each program's
/// block into its `status.json` beside `dir`. A status rewritten by a
/// later pass is left alone. Returns a line for each held item and each
/// file not written.
pub fn write(dir: &Path, cfg: &Config, f: &From<'_>) -> Result<Vec<String>, String> {
    let m = f.merged;
    let proposals = moves::propose(&moves::Input {
        graph: &m.graph,
        status: &m.status,
        prediction: f.prediction,
        lengths: &m.lengths,
        programs: &m.programs,
        goals: &m.goals,
        changes: f.changes,
    })?;
    let ready: Vec<String> = f
        .passes
        .iter()
        .flat_map(|(g, s)| ready_of(s, Some(g)))
        .map(|r| r.id)
        .collect();
    let found = hold::candidates(&hold::Input {
        prediction: f.prediction,
        model: f.model,
        graph: &m.graph,
        status: &m.status,
        lengths: &m.lengths,
        ready: &ready,
        hold_above: cfg.hold_above(),
        now: f.now,
    });
    let file = dir.join("holds.json");
    let mut ledger: Ledger = match std::fs::read_to_string(&file) {
        Ok(t) => serde_json::from_str(&t).map_err(|e| format!("{}: {e}", file.display()))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ledger::default(),
        Err(e) => return Err(format!("{}: {e}", file.display())),
    };
    let kept = ledger.update(&found, &m.lengths.keys().cloned().collect(), f.now);
    write_json(&file, &ledger)?;
    let held = hold::held(&m.status, &found, &kept);
    let separable: BTreeSet<&str> = f.prediction.separable().into_iter().collect();
    let mut lines: Vec<String> = held
        .iter()
        .map(|h| {
            format!(
                "{}hold {}: waits for {}, expected {:.1} h",
                if cfg.holds() { "" } else { "would " },
                h.node,
                h.on,
                h.expected_h
            )
        })
        .collect();
    for (g, s) in f.passes {
        let mine = |id: &str| m.programs.get(id) == Some(&g.program);
        let block = Block {
            at: s.at,
            hold: cfg.holds(),
            edges: hold::edges(f.prediction, f.model, &proposals, &mine),
            held: held.iter().filter(|h| mine(&h.node)).cloned().collect(),
            separable: separable
                .iter()
                .filter(|id| mine(id))
                .map(|id| (*id).to_owned())
                .collect(),
        };
        if let Some(l) = into_status(dir, &g.program, s.at, block)? {
            lines.push(l);
        }
    }
    Ok(lines)
}

/// Put the block into the program's `status.json`, when that is still
/// the pass it was made from.
fn into_status(dir: &Path, program: &str, at: i64, block: Block) -> Result<Option<String>, String> {
    let Some(state) = dir.parent() else {
        return Ok(None);
    };
    let file = state.join(program).join("status.json");
    let text = match std::fs::read_to_string(&file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Some(format!(
                "{program}: no status.json to write the block in"
            )));
        }
        Err(e) => return Err(format!("{}: {e}", file.display())),
    };
    let mut s: Status =
        serde_json::from_str(&text).map_err(|e| format!("{}: {e}", file.display()))?;
    if s.at != at {
        return Ok(Some(format!(
            "{program}: status.json is from another pass; its block waits for the next step"
        )));
    }
    s.coupling = Some(block);
    write_json(&file, &s).map(|()| None)
}
