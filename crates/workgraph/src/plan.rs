//! Critical path and times (design 43.4). Deterministic for a given graph,
//! state and clock; times are Unix seconds.

use std::collections::BTreeMap;

use super::WorkGraph;

/// One node's place in the plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NodePlan {
    /// Seconds of work left (0 when done).
    pub remaining: i64,
    /// Earliest finish.
    pub finish: i64,
    /// Latest finish that does not move the program's finish.
    pub latest: i64,
}

impl NodePlan {
    /// How long the node can slip without moving the program's finish.
    pub fn slack(&self) -> i64 {
        self.latest - self.finish
    }
}

/// The plan of a whole graph.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// Per node.
    pub nodes: BTreeMap<String, NodePlan>,
    /// The program's earliest finish.
    pub finish: i64,
    /// Not-done nodes with no slack, dependencies first.
    pub critical: Vec<String>,
}

/// Plan a validated graph. `done` maps done nodes to when they were done;
/// `ready_since` maps ready nodes to when they became ready.
pub fn plan(
    g: &WorkGraph,
    done: &BTreeMap<String, i64>,
    ready_since: &BTreeMap<String, i64>,
    now: i64,
) -> Plan {
    plan_with(g, done, ready_since, now, &BTreeMap::new())
}

/// [`plan`], with the remaining seconds of some nodes given: the nodes with
/// a kind, whose remaining time is their kind's median rather than
/// `expect`.
pub fn plan_with(
    g: &WorkGraph,
    done: &BTreeMap<String, i64>,
    ready_since: &BTreeMap<String, i64>,
    now: i64,
    remaining_of: &BTreeMap<String, i64>,
) -> Plan {
    let order = g.topo_order();
    let mut nodes: BTreeMap<String, NodePlan> = BTreeMap::new();
    for id in &order {
        let n = g.node(id).expect("topo_order yields nodes");
        if let Some(&at) = done.get(id) {
            nodes.insert(
                id.clone(),
                NodePlan {
                    remaining: 0,
                    finish: at,
                    latest: at,
                },
            );
            continue;
        }
        let t = g.timing(n);
        let remaining = match (remaining_of.get(id), ready_since.get(id)) {
            (Some(&r), _) => r,
            (None, Some(&since)) => (t.expect - (now - since).max(0)).max(t.quiet),
            (None, None) => t.expect,
        };
        let start = n
            .depends_on
            .iter()
            .filter_map(|d| nodes.get(d))
            .map(|p| p.finish)
            .fold(now, i64::max);
        nodes.insert(
            id.clone(),
            NodePlan {
                remaining,
                finish: start + remaining,
                latest: i64::MAX,
            },
        );
    }
    let ends: Vec<&String> = if let Some(goal) = &g.goal {
        vec![goal]
    } else {
        let used: std::collections::BTreeSet<&str> = g
            .nodes
            .iter()
            .flat_map(|n| n.depends_on.iter().map(String::as_str))
            .collect();
        order
            .iter()
            .filter(|id| !used.contains(id.as_str()))
            .collect()
    };
    let finish = ends
        .iter()
        .filter_map(|id| nodes.get(*id))
        .map(|p| p.finish)
        .max()
        .unwrap_or(now);
    // Backward pass: every end may finish at the program's finish; a
    // dependency must finish by the latest start of each node using it.
    for id in order.iter().rev() {
        let mut latest = if ends.contains(&id) { finish } else { i64::MAX };
        for user in g.nodes.iter().filter(|u| u.depends_on.contains(id)) {
            if let Some(u) = nodes.get(&user.id)
                && u.remaining > 0
            {
                latest = latest.min(u.latest - u.remaining);
            }
        }
        let p = nodes.get_mut(id).expect("planned above");
        if p.remaining == 0 {
            p.latest = p.finish;
        } else {
            p.latest = if latest == i64::MAX { finish } else { latest };
        }
    }
    let critical = order
        .iter()
        .filter(|id| {
            let p = &nodes[*id];
            p.remaining > 0 && p.slack() <= 0
        })
        .cloned()
        .collect();
    Plan {
        nodes,
        finish,
        critical,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const H: i64 = 3600;

    fn graph() -> WorkGraph {
        // a -> c, b -> c, c -> d; a takes 1h, b 3h, c 2h, d 1h.
        WorkGraph::parse(
            "schema_version: 1\nprogram: p\ngoal: d\ndefaults: {quiet: 30m}\nnodes:\n  - {id: a, owner: unassigned, expect: 1h, done: {kind: manual, approver: \"person:x\"}}\n  - {id: b, owner: unassigned, expect: 3h, done: {kind: manual, approver: \"person:x\"}}\n  - {id: c, owner: unassigned, expect: 2h, depends_on: [a, b], done: {kind: manual, approver: \"person:x\"}}\n  - {id: d, owner: unassigned, expect: 1h, depends_on: [c], done: {kind: manual, approver: \"person:x\"}}\n",
        )
        .unwrap()
    }

    #[test]
    fn the_longest_chain_is_critical_and_the_other_branch_has_slack() {
        let g = graph();
        let ready = BTreeMap::from([("a".into(), 0), ("b".into(), 0)]);
        let p = plan(&g, &BTreeMap::new(), &ready, 0);
        assert_eq!(p.finish, 6 * H);
        assert_eq!(p.critical, ["b", "c", "d"]);
        assert_eq!(p.nodes["a"].slack(), 2 * H);
        assert_eq!(p.nodes["c"].finish, 5 * H);
    }

    #[test]
    fn done_nodes_finish_when_done_and_late_nodes_keep_one_quiet_interval() {
        let g = graph();
        let done = BTreeMap::from([("a".into(), H), ("b".into(), 2 * H)]);
        // c ready since 2h, now 5h: 3h elapsed against 2h expected, so it is
        // late and is assumed to need one more quiet interval (30m).
        let ready = BTreeMap::from([("c".into(), 2 * H)]);
        let p = plan(&g, &done, &ready, 5 * H);
        assert_eq!(p.nodes["c"].remaining, H / 2);
        assert_eq!(p.nodes["c"].finish, 5 * H + H / 2);
        assert_eq!(p.finish, 6 * H + H / 2);
        assert_eq!(p.critical, ["c", "d"]);
    }

    #[test]
    fn without_a_goal_the_latest_sink_sets_the_finish() {
        let g = WorkGraph::parse(
            "schema_version: 1\nprogram: p\nnodes:\n  - {id: a, owner: unassigned, expect: 1h, done: {kind: manual, approver: \"person:x\"}}\n  - {id: b, owner: unassigned, expect: 4h, depends_on: [a], done: {kind: manual, approver: \"person:x\"}}\n  - {id: e, owner: unassigned, expect: 1h, depends_on: [a], done: {kind: manual, approver: \"person:x\"}}\n",
        )
        .unwrap();
        let p = plan(&g, &BTreeMap::new(), &BTreeMap::new(), 0);
        assert_eq!(p.finish, 5 * H);
        assert_eq!(p.critical, ["a", "b"]);
        assert_eq!(p.nodes["e"].slack(), 3 * H);
    }
}
