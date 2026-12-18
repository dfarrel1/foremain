//! Links between the effort board and the services that run the work
//! (design 50.5): the work graph, the zombie hunter, hunger and placement.
//! One [`Index`] answers both directions, so an effort that names a node, a
//! finding, a proposal or a placement is the effort each of those names.
//!
//! No I/O: the CLI and the server read the services.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::effort_ask::GraphNode;
use crate::effort_board::{self, Board, EffortRow, Evidence};

/// [`Proposal::kind`] of ready work hunger proposes nothing for.
pub const WAITS: &str = "waits";
/// The work graph, as a link names it.
pub const WORK_GRAPH: &str = "work graph";

/// Every service, in the order links are shown.
pub const SERVICES: [&str; 4] = [WORK_GRAPH, "zombie hunter", "hunger", "placement"];

/// A finding of the zombie hunter, as plain facts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Zombie {
    /// The kind's name.
    pub kind: String,
    /// The one thing it names: a session id, a lane, a window, a process.
    pub subject: String,
    /// The machine it is on.
    pub machine: String,
    /// The cause's source: a lane, role, brief or track.
    pub source: String,
    /// The facts the rule matched.
    pub evidence: Vec<String>,
}

/// What hunger proposes for one work node or session, or why it waits.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Proposal {
    /// `start`, `hold`, `hand off`, `stop` or `waits`.
    pub kind: String,
    /// `<program>/<node>`, or a session's name.
    pub subject: String,
    /// Where, when the proposal names a machine.
    pub place: Option<String>,
    /// Why.
    pub why: String,
}

/// A lane's standing placement.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Placed {
    /// The lane.
    pub lane: String,
    /// The machine it was placed on.
    pub target: String,
    /// The account it starts on.
    pub account: Option<String>,
    /// When (Unix seconds).
    pub at: i64,
    /// Why there, or that it has not started.
    pub why: String,
}

/// What the four services say, as last read.
#[derive(Debug, Clone, Default)]
pub struct Services {
    /// Every node of the work graphs' last passes.
    pub nodes: Vec<GraphNode>,
    /// The hunter's findings.
    pub zombies: Vec<Zombie>,
    /// Hunger's proposals.
    pub proposals: Vec<Proposal>,
    /// Standing placements.
    pub placed: Vec<Placed>,
    /// Services that could not be read.
    pub unread: Vec<String>,
}

/// One link from an effort to an item of a service.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Link {
    /// `work graph`, `zombie hunter`, `hunger` or `placement`.
    pub service: String,
    /// The item, as its service names it.
    pub item: String,
    /// What the service says of it.
    pub says: String,
    /// Why. It may carry ages and loads that change on every read
    /// ([`Link::why_is_steady`]), so the page's digest leaves those out.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub why: String,
    /// When it happened (Unix seconds), where the service records it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<i64>,
    /// The command that shows the item.
    pub open: String,
}

struct RowRefs {
    id: String,
    owner: String,
    sessions: BTreeSet<String>,
    prs: BTreeSet<String>,
}

/// Which efforts a node, a lane or a session belongs to.
pub struct Index {
    rows: Vec<RowRefs>,
    /// The efforts of each node, by the node's `<program>/<id>` and by the
    /// lane hunger starts for it, `<program>.<id>` (46.7).
    nodes: BTreeMap<String, Vec<usize>>,
}

impl std::fmt::Debug for Index {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Index")
            .field("rows", &self.rows.len())
            .field("nodes", &self.nodes.len())
            .finish()
    }
}

/// A work node by its graph: `<program>/<id>`.
pub fn node_key(n: &GraphNode) -> String {
    format!("{}/{}", n.program, n.id)
}

impl Index {
    /// Index `rows` over the board's uncut evidence and the graph nodes.
    pub fn new(rows: &[EffortRow], ev: &Evidence, nodes: &[GraphNode]) -> Index {
        let one_repo = effort_board::repo_count(ev) == 1;
        let rows = rows
            .iter()
            .map(|r| {
                let m = effort_board::matcher(r);
                let end = effort_board::at_end(&m);
                RowRefs {
                    id: r.id.clone(),
                    owner: r.owner.clone(),
                    sessions: ev
                        .lanes
                        .iter()
                        .filter(|l| !r.owner.is_empty() && l.name.eq_ignore_ascii_case(&r.owner))
                        .map(|l| l.session.clone())
                        .collect(),
                    prs: ev
                        .prs
                        .iter()
                        .filter(|p| effort_board::pr_named(&m, &end, p, one_repo))
                        .map(|p| format!("{}#{}", p.repo, p.number))
                        .collect(),
                }
            })
            .collect();
        let mut index = Index {
            rows,
            nodes: BTreeMap::new(),
        };
        for n in nodes {
            let found = index.node_rows(n);
            if !found.is_empty() {
                index
                    .nodes
                    .insert(node_key(n).replace('/', "."), found.clone());
                index.nodes.insert(node_key(n), found);
            }
        }
        index
    }

    fn rows_where(&self, f: impl Fn(&RowRefs) -> bool) -> Vec<usize> {
        (0..self.rows.len()).filter(|i| f(&self.rows[*i])).collect()
    }

    /// The rows of a node: by its id, its owner (`lane:<name>` or a bare
    /// name, or `session:<id>` for a live session of the lane), or its pull
    /// request.
    fn node_rows(&self, n: &GraphNode) -> Vec<usize> {
        self.rows_where(|r| {
            n.id.eq_ignore_ascii_case(&r.id)
                || n.pr.as_ref().is_some_and(|p| r.prs.contains(p))
                || match n.owner.strip_prefix("session:") {
                    Some(s) => r.sessions.contains(s),
                    None => {
                        !r.owner.is_empty()
                            && n.owner
                                .strip_prefix("lane:")
                                .unwrap_or(&n.owner)
                                .eq_ignore_ascii_case(&r.owner)
                    }
                }
        })
    }

    /// The rows of a name a service uses: a work node, a lane or a session.
    fn name_rows(&self, name: &str) -> Vec<usize> {
        let name = name.strip_prefix("session:").unwrap_or(name);
        if name.is_empty() {
            return Vec::new();
        }
        let mut found =
            self.rows_where(|r| r.owner.eq_ignore_ascii_case(name) || r.sessions.contains(name));
        found.extend(self.nodes.get(name).into_iter().flatten());
        found.sort_unstable();
        found.dedup();
        found
    }

    fn zombie_rows(&self, z: &Zombie) -> Vec<usize> {
        let found = self.name_rows(&z.subject);
        if found.is_empty() {
            self.name_rows(&z.source)
        } else {
            found
        }
    }

    fn ids(&self, rows: &[usize]) -> Vec<String> {
        rows.iter().map(|i| self.rows[*i].id.clone()).collect()
    }

    /// The efforts a work node belongs to.
    pub fn of_node(&self, n: &GraphNode) -> Vec<String> {
        self.ids(&self.node_rows(n))
    }

    /// The efforts a lane, a session or a `<program>/<node>` belongs to.
    pub fn of_name(&self, name: &str) -> Vec<String> {
        self.ids(&self.name_rows(name))
    }

    /// The efforts a finding belongs to: by what it names, else by what
    /// produced it.
    pub fn of_zombie(&self, z: &Zombie) -> Vec<String> {
        self.ids(&self.zombie_rows(z))
    }

    /// Every effort's links, by effort id, in the order work graph, zombie
    /// hunter, hunger, placement.
    pub fn links(&self, s: &Services) -> BTreeMap<String, Vec<Link>> {
        let mut out: BTreeMap<String, Vec<Link>> = BTreeMap::new();
        let mut add = |rows: Vec<usize>, link: Link| {
            for i in rows {
                out.entry(self.rows[i].id.clone())
                    .or_default()
                    .push(link.clone());
            }
        };
        for n in &s.nodes {
            add(self.node_rows(n), node_link(n));
        }
        for z in &s.zombies {
            add(self.zombie_rows(z), zombie_link(z));
        }
        for p in &s.proposals {
            add(self.name_rows(&p.subject), proposal_link(p));
        }
        for p in &s.placed {
            add(self.name_rows(&p.lane), placed_link(p));
        }
        out
    }
}

/// What a work node says: its outcome, and its last claim against the
/// artifacts.
pub fn node_says(n: &GraphNode) -> String {
    let mut text = n.outcome.clone();
    if let Some(stage) = &n.claim {
        let word = match n.verified {
            Some(true) => "verified",
            Some(false) => "contradicted by the artifacts",
            None => "unchecked",
        };
        text.push_str(&format!("; it claims {stage}, {word}"));
    }
    text
}

fn node_link(n: &GraphNode) -> Link {
    Link {
        service: WORK_GRAPH.into(),
        item: node_key(n),
        says: node_says(n),
        why: String::new(),
        at: None,
        open: format!("foremain dag status {}", n.file),
    }
}

fn zombie_link(z: &Zombie) -> Link {
    Link {
        service: "zombie hunter".into(),
        item: z.subject.clone(),
        says: format!("{} on {}", z.kind, z.machine),
        why: z.evidence.join("; "),
        at: None,
        open: format!("foremain hunt --kind {}", z.kind),
    }
}

fn proposal_link(p: &Proposal) -> Link {
    Link {
        service: "hunger".into(),
        item: p.subject.clone(),
        says: p
            .place
            .as_ref()
            .map_or_else(|| p.kind.clone(), |at| format!("{} on {at}", p.kind)),
        // A card's reason may end in a line saying how to fix it.
        why: p.why.replace('\n', "; "),
        at: None,
        open: "foremain hunger --all".into(),
    }
}

fn placed_link(p: &Placed) -> Link {
    let account = p
        .account
        .as_ref()
        .map_or_else(String::new, |a| format!(" on account {a}"));
    Link {
        service: "placement".into(),
        item: p.lane.clone(),
        says: format!("placed on {}{account}", p.target),
        why: p.why.clone(),
        at: Some(p.at),
        open: format!("foremain lane show {}", p.lane),
    }
}

/// Put each effort's links on the board, and name the services not read.
pub fn attach(b: &mut Board, index: &Index, s: &Services) {
    let mut links = index.links(s);
    for e in b
        .groups
        .iter_mut()
        .flat_map(|g| g.entries.iter_mut())
        .flat_map(|e| e.rows.iter_mut())
    {
        e.links = links.remove(&e.row.id).unwrap_or_default();
    }
    b.unread.extend(s.unread.iter().cloned());
}

impl Link {
    /// Whether `why` is the point of the link and changes only with its
    /// cause: why ready work waits. Any other reason may carry an age or a
    /// load that changes on every read.
    pub fn why_is_steady(&self) -> bool {
        self.says == WAITS
    }
}

/// The links of a board as text lines, one block per effort that has any.
pub fn lines(b: &Board, ago: impl Fn(i64) -> String) -> Vec<String> {
    let mut out = Vec::new();
    for e in b
        .groups
        .iter()
        .flat_map(|g| &g.entries)
        .flat_map(|e| &e.rows)
        .filter(|e| !e.links.is_empty())
    {
        out.push(format!("{}:", e.row.id));
        for l in &e.links {
            out.push(format!("  {}", line(l, &ago)));
        }
    }
    out.extend(b.unread.iter().map(|u| format!("not read: {u}")));
    out
}

/// One link in words.
pub fn line(l: &Link, ago: &impl Fn(i64) -> String) -> String {
    let when =
        l.at.map_or_else(String::new, |t| format!(" {} ago", ago(t)));
    let why = if l.why.is_empty() {
        String::new()
    } else {
        format!(": {}", l.why)
    };
    format!(
        "{} {}: {}{when}{why} ({})",
        l.service, l.item, l.says, l.open
    )
}

/// The lines another service prints to link its items back to their
/// efforts; none when no item belongs to one. An item named twice is listed
/// once.
pub fn back_lines(items: &BTreeMap<String, Vec<String>>) -> Vec<String> {
    let mut out = Vec::new();
    for (item, efforts) in items.iter().filter(|(_, e)| !e.is_empty()) {
        if out.is_empty() {
            out.push("efforts (foremain ask <effort>)".to_owned());
        }
        out.push(format!("  {item}: {}", efforts.join(", ")));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::effort_board::{Lane, Pr};

    fn rows() -> Vec<EffortRow> {
        let (r, p) = effort_board::parse(
            "PUMP\tpump-lane\topen\tReplace the pump\tapp#12\n\
             VALVE\tvalve-lane\topen\tValve\t\n\
             PAINT\t\topen\tPaint\t\n",
        );
        assert_eq!(p, Vec::<String>::new());
        r
    }

    fn evidence() -> Evidence {
        Evidence {
            lanes: vec![Lane {
                name: "pump-lane".into(),
                machine: "host-a".into(),
                session: "s-1".into(),
                state: "idle".into(),
                waits_on: None,
                active: 0,
            }],
            prs: vec![Pr {
                repo: "acme/app".into(),
                number: 12,
                title: "t".into(),
                branch: "b".into(),
                state: "open".into(),
                checks: "pass".into(),
                updated: 1,
                url: String::new(),
            }],
            repos: vec!["acme/app".into()],
            ..Evidence::default()
        }
    }

    fn node(id: &str, owner: &str, pr: Option<&str>) -> GraphNode {
        GraphNode {
            program: "plant".into(),
            file: "plant.yaml".into(),
            id: id.into(),
            owner: owner.into(),
            outcome: "on track".into(),
            pr: pr.map(str::to_owned),
            ..GraphNode::default()
        }
    }

    fn services() -> Services {
        Services {
            nodes: vec![
                node("n1", "unassigned", Some("acme/app#12")),
                node("n2", "lane:Valve-Lane", None),
                node("n3", "session:s-1", None),
                node("paint", "person:x", None),
                node("other", "unassigned", Some("acme/app#120")),
                node("blank", "", None),
            ],
            zombies: vec![
                Zombie {
                    kind: "idle-unowned".into(),
                    subject: "s-1".into(),
                    machine: "host-a".into(),
                    source: "valve-lane".into(),
                    evidence: vec!["idle 3h".into()],
                },
                Zombie {
                    kind: "orphan-process".into(),
                    subject: "pid 7".into(),
                    source: "valve-lane".into(),
                    ..Zombie::default()
                },
                Zombie {
                    kind: "dead-lock".into(),
                    subject: "/x.lock".into(),
                    ..Zombie::default()
                },
            ],
            proposals: vec![
                Proposal {
                    kind: "waits".into(),
                    subject: "plant/paint".into(),
                    place: None,
                    why: "no account has room".into(),
                },
                Proposal {
                    kind: "hold".into(),
                    subject: "host-a".into(),
                    ..Proposal::default()
                },
            ],
            placed: vec![Placed {
                lane: "plant.n1".into(),
                target: "host-b".into(),
                account: Some("one".into()),
                at: 100,
                why: "headroom 0.40".into(),
            }],
            unread: vec!["hunger: no".into()],
        }
    }

    fn items(v: &[Link]) -> Vec<(&str, &str)> {
        v.iter()
            .map(|l| (l.service.as_str(), l.item.as_str()))
            .collect()
    }

    #[test]
    fn an_effort_links_to_its_items_in_every_service() {
        let s = services();
        let i = Index::new(&rows(), &evidence(), &s.nodes);
        let l = i.links(&s);
        assert_eq!(
            items(&l["PUMP"]),
            [
                ("work graph", "plant/n1"),
                ("work graph", "plant/n3"),
                ("zombie hunter", "s-1"),
                ("placement", "plant.n1"),
            ]
        );
        // A finding that names another lane's session is that lane's, though
        // the cause names this one; one that names no lane goes to its cause.
        assert_eq!(
            items(&l["VALVE"]),
            [("work graph", "plant/n2"), ("zombie hunter", "pid 7")]
        );
        // A row without an owner lane owns no unowned node or finding.
        assert_eq!(
            items(&l["PAINT"]),
            [("work graph", "plant/paint"), ("hunger", "plant/paint")]
        );
    }

    #[test]
    fn every_link_has_its_link_back() {
        let s = services();
        let i = Index::new(&rows(), &evidence(), &s.nodes);
        let mut back: BTreeSet<(String, &str, String)> = BTreeSet::new();
        let mut put = |ids: Vec<String>, service, item: &str| {
            for id in ids {
                back.insert((id, service, item.to_owned()));
            }
        };
        for n in &s.nodes {
            put(i.of_node(n), "work graph", &node_key(n));
        }
        for z in &s.zombies {
            put(i.of_zombie(z), "zombie hunter", &z.subject);
        }
        for p in &s.proposals {
            put(i.of_name(&p.subject), "hunger", &p.subject);
        }
        for p in &s.placed {
            put(i.of_name(&p.lane), "placement", &p.lane);
        }
        let links = i.links(&s);
        let there: BTreeSet<(String, &str, String)> = links
            .iter()
            .flat_map(|(id, v)| {
                v.iter()
                    .map(move |l| (id.clone(), l.service.as_str(), l.item.clone()))
            })
            .collect();
        assert_eq!(there, back);
        assert_eq!(there.len(), 8);
    }

    #[test]
    fn links_go_on_the_board_and_read_as_lines() {
        let (r, ev, s) = (rows(), evidence(), services());
        let mut b = effort_board::board(&r, Vec::new(), &[], &ev, 160);
        attach(&mut b, &Index::new(&r, &ev, &s.nodes), &s);
        let t = lines(&b, |at| format!("{}s", 160 - at));
        for want in [
            "PUMP:",
            "  work graph plant/n1: on track (foremain dag status plant.yaml)",
            "  zombie hunter s-1: idle-unowned on host-a: idle 3h (foremain hunt --kind idle-unowned)",
            "  hunger plant/paint: waits: no account has room (foremain hunger --all)",
            "  placement plant.n1: placed on host-b on account one 60s ago: headroom 0.40 (foremain lane show plant.n1)",
            "not read: hunger: no",
        ] {
            assert!(t.iter().any(|l| l == want), "{want}\n{t:#?}");
        }
    }

    #[test]
    fn back_lines_leave_out_items_of_no_effort() {
        let m = BTreeMap::from([
            ("a".to_owned(), vec!["PUMP".to_owned(), "VALVE".to_owned()]),
            ("b".to_owned(), Vec::new()),
        ]);
        assert_eq!(
            back_lines(&m),
            ["efforts (foremain ask <effort>)", "  a: PUMP, VALVE"]
        );
        assert_eq!(back_lines(&BTreeMap::new()), Vec::<String>::new());
    }
}
