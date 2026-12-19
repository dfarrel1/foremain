//! The effort board's links to the work graph, the zombie hunter, hunger and
//! placement, and their links back (design 50.5): the reading. Which item
//! belongs to which effort is `foremain_core::effort_links`'.

use std::collections::BTreeMap;

use foremain_core::effort_links::{self, Index, Services};
use serde_json::Value;

use crate::sessions::ctx::Ctx;

/// Read the four services now: the work graphs' last passes, a dry hunt on
/// this machine, a dry hunger pass and the placements register. One that
/// cannot be read is named; the others still count.
pub fn services(ctx: &Ctx) -> Services {
    let (nodes, unread) = crate::ask_cmd::graph_nodes(ctx);
    let mut s = Services {
        nodes,
        unread,
        ..Services::default()
    };
    match crate::hunt_cmd::for_links(ctx) {
        Ok((zombies, unread)) => {
            s.zombies = zombies;
            s.unread
                .extend(unread.into_iter().map(|u| format!("zombie hunter: {u}")));
        }
        Err(e) => s.unread.push(format!("zombie hunter: {e}")),
    }
    match crate::hunger_cmd::for_links(ctx) {
        Ok((proposals, placed)) => {
            s.proposals = proposals;
            s.placed = placed;
        }
        Err(e) => s.unread.push(format!("hunger and placement: {e}")),
    }
    s
}

/// The efforts of another command's items.
#[derive(Debug, Default, serde::Serialize)]
pub struct Back {
    /// Each item that belongs to an effort, with the efforts' ids.
    pub items: BTreeMap<String, Vec<String>>,
    /// What could not be read, so an item may belong to more.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub not_read: Vec<String>,
}

/// The efforts of `items`, each an item's name and its efforts' ids; `None`
/// when `status.efforts` is not set.
pub fn back(ctx: &Ctx, items: impl FnOnce(&Index) -> Vec<(String, Vec<String>)>) -> Option<Back> {
    let cfg = crate::status_efforts::configured(ctx)?;
    let g = match crate::status_efforts::gather_at_hand(ctx, &cfg) {
        Ok(g) => g,
        Err(e) => {
            return Some(Back {
                not_read: vec![e],
                ..Back::default()
            });
        }
    };
    let (nodes, unread) = crate::ask_cmd::graph_nodes(ctx);
    let mut out = Back {
        not_read: g.problems,
        ..Back::default()
    };
    out.not_read.extend(unread);
    for (item, ids) in items(&Index::new(&g.rows, &g.ev, &nodes)) {
        if ids.is_empty() {
            continue;
        }
        let of = out.items.entry(item).or_default();
        for id in ids {
            if !of.contains(&id) {
                of.push(id);
            }
        }
    }
    Some(out)
}

/// `doc` with the links back under `efforts`; as it was when there are none
/// to give.
pub fn with_back(mut doc: Value, back: Option<&Back>) -> Value {
    if let (Some(o), Some(b)) = (doc.as_object_mut(), back)
        && let Ok(v) = serde_json::to_value(b)
    {
        o.insert("efforts".into(), v);
    }
    doc
}

/// Print the links back, then what was not read.
pub fn say_back(back: Option<&Back>, io: &mut crate::repo::Io<'_>) {
    let Some(b) = back else { return };
    let lines = effort_links::back_lines(&b.items);
    if !lines.is_empty() || !b.not_read.is_empty() {
        crate::say!(io.out, "");
    }
    for l in lines {
        crate::say!(io.out, "{l}");
    }
    for u in &b.not_read {
        crate::say!(io.out, "efforts not read: {u}");
    }
}
