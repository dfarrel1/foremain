use super::*;
use crate::actual::{PrFacts, QueueEntry};
use crate::coupling::{self, Settings, Window, predict};
use crate::observe::Model;
use crate::reconcile::Outcome;

const H: i64 = 3600;
const T0: i64 = 1_800_000_000;

/// Nodes of one program `p` (or `<program>/<id>`), 8 hours each unless
/// given, all active, as `propose` sees them.
struct Day {
    graph: WorkGraph,
    status: Status,
    hours: BTreeMap<String, f64>,
    changes: BTreeMap<String, Vec<Substrate>>,
}

impl Day {
    fn new(nodes: &str) -> Day {
        let graph = WorkGraph::parse(&format!(
            "schema_version: 1\nprogram: p\nrepo: https://github.com/acme/app\nnodes:\n{nodes}"
        ))
        .unwrap();
        let nodes = graph.nodes.iter().map(|n| NodeStatus {
            id: n.id.clone(),
            owner: n.owner.clone(),
            outcome: Outcome::OnTrack,
            finish: T0 + 8 * H,
            ..NodeStatus::default()
        });
        Day {
            status: Status {
                at: T0,
                nodes: nodes.collect(),
                ..Status::default()
            },
            hours: graph.nodes.iter().map(|n| (n.id.clone(), 8.0)).collect(),
            changes: BTreeMap::new(),
            graph,
        }
    }

    fn node(&mut self, id: &str) -> &mut NodeStatus {
        self.status.nodes.iter_mut().find(|n| n.id == id).unwrap()
    }

    fn pr(&mut self, id: &str, n: u64, opened_at: i64, required: Option<&[&str]>) -> &mut PrFacts {
        let facts = PrFacts {
            pr: format!("acme/app#{n}"),
            state: "OPEN".into(),
            opened_at,
            required: required.map(|r| r.iter().map(ToString::to_string).collect()),
            ..PrFacts::default()
        };
        self.node(id).pr.insert(facts)
    }

    fn propose(&self) -> Proposals {
        #[allow(clippy::cast_possible_truncation)]
        let window = |h: &f64| Window {
            start: T0,
            finish: T0 + (h * 3600.0) as i64,
        };
        let prediction = predict(&coupling::Input {
            graph: &self.graph,
            active: self.hours.keys().cloned().collect(),
            windows: self
                .hours
                .iter()
                .map(|(k, h)| (k.clone(), window(h)))
                .collect(),
            found: self.changes.clone(),
            repos: BTreeMap::new(),
            not_read: BTreeMap::new(),
            remaining: BTreeMap::new(),
            now: T0,
            settings: Settings::default(),
            model: Model::new(T0),
        });
        let length = |h: &f64| Length {
            p50: h * 3600.0,
            p90: h * 1.5 * 3600.0,
        };
        let program = |id: &String| id.split_once('.').map_or("p", |(p, _)| p).to_owned();
        propose(&Input {
            graph: &self.graph,
            status: &self.status,
            prediction: &prediction,
            lengths: &self
                .hours
                .iter()
                .map(|(k, h)| (k.clone(), length(h)))
                .collect(),
            programs: &self.hours.keys().map(|k| (k.clone(), program(k))).collect(),
            goals: &BTreeMap::new(),
            changes: &self.changes,
        })
    }
}

fn on<'a>(p: &'a Proposals, what: &str) -> &'a Proposal {
    let found = p.moves.iter().find(|m| m.on == what);
    found.unwrap_or_else(|| panic!("{what} not in {:?}", p.moves))
}

fn is_no_later(m: &Proposal) -> bool {
    m.delivery.iter().all(|d| !d.later())
}

#[test]
fn two_deploys_under_one_lock_run_under_one_owner() {
    let d = Day::new(
        "  - {id: a, uses: ['lock:staging']}\n  - {id: b, uses: ['lock:staging']}\n  - {id: free}",
    );
    let p = d.propose();
    assert_eq!(p.moves.len(), 1, "{p:?}");
    let m = on(&p, "lock:staging");
    assert_eq!(m.mv, Move::OneOwner);
    assert_eq!(m.nodes, ["a", "b"]);
    assert!(is_no_later(m) && m.wait_h > 1.0, "{m:?}");
    // The waits are in the forecast as it stands.
    assert!(m.delivery[0].now_h.1 > m.delivery[0].with_h.1, "{m:?}");
    assert!(m.ask[0].contains("every node's checks"), "{:?}", m.ask);
}

#[test]
fn nodes_that_wait_for_each_other_cannot_run_together_and_are_serialized() {
    let d = Day::new(
        "  - {id: a, uses: ['lock:staging']}\n  - {id: mid, depends_on: [a]}\n  - {id: b, uses: ['lock:staging'], depends_on: [mid]}",
    );
    let p = d.propose();
    let m = on(&p, "lock:staging");
    assert_eq!(m.mv, Move::Serialize);
    assert!(m.ruled_out[0].why.contains("b waits for a"), "{m:?}");
    // They were in turn already, so nothing is later and nothing is asked.
    assert!(is_no_later(m) && m.ask.is_empty(), "{m:?}");
}

#[test]
fn a_move_that_delivers_later_is_ruled_out_and_a_person_chooses() {
    // `short.a` is a whole program; running with `long.b` would hold it
    // for days.
    let mut d = Day::new(
        "  - {id: short.a, uses: ['lock:staging']}\n  - {id: long.b, uses: ['lock:staging']}",
    );
    d.hours = BTreeMap::from([("short.a".into(), 2.0), ("long.b".into(), 60.0)]);
    let p = d.propose();
    let m = on(&p, "lock:staging");
    assert_eq!(m.mv, Move::Serialize);
    assert_eq!(m.ruled_out[0].mv, Move::OneOwner);
    assert!(
        m.ruled_out[0].why.starts_with("delivery no later: short"),
        "{m:?}"
    );
    // The shortest goes first, which holds the other program by 2 hours.
    assert!(
        m.text.starts_with("one owner does short.a, then long.b"),
        "{}",
        m.text
    );
    let asks_choice = m
        .ask
        .iter()
        .any(|q| q.starts_with("serialize, or leave it"));
    assert_eq!(asks_choice, !is_no_later(m), "{m:?}");
}

#[test]
fn one_shared_file_stacks_the_later_pull_request_on_the_earlier() {
    let mut d =
        Day::new("  - {id: a, uses: ['path:src/lib.rs']}\n  - {id: b, uses: ['path:src/lib.rs']}");
    d.pr("a", 2, T0 + 60, Some(&["test"]));
    d.pr("b", 1, T0, Some(&["lint"]));
    let p = d.propose();
    let m = on(&p, "a <-> b");
    assert_eq!((m.mv, m.text.as_str()), (Move::Stack, "stack a on b"));
    assert_eq!(m.ruled_out[0].mv, Move::Split);
    assert!(is_no_later(m) && m.ask.is_empty(), "{m:?}");
    let checks = &m.conditions[1];
    assert_eq!(checks.evidence, "unchanged by the move: lint, test");
}

#[test]
fn several_shared_files_are_split_when_a_person_agrees() {
    let d = Day::new(
        "  - {id: a, uses: ['path:src/a.rs', 'path:src/b.rs']}\n  - {id: b, uses: ['path:src/a.rs', 'path:src/b.rs']}",
    );
    let p = d.propose();
    let m = on(&p, "a <-> b");
    assert_eq!(m.mv, Move::Split);
    assert_eq!(m.ask, ["does each part build and pass every check alone?"]);
}

#[test]
fn the_node_that_changes_the_schema_merges_first() {
    let mut d = Day::new("  - {id: a, uses: ['schema:orders']}\n  - {id: b}");
    d.changes
        .insert("b".into(), vec![Substrate::parse("schema:orders").unwrap()]);
    let p = d.propose();
    let m = on(&p, "a <-> b");
    assert_eq!(m.mv, Move::SchemaFirst);
    assert_eq!(m.text, "merge the schema change of b first, then a");
}

#[test]
fn unread_required_checks_are_a_question() {
    let mut d =
        Day::new("  - {id: a, uses: ['path:src/lib.rs']}\n  - {id: b, uses: ['path:src/lib.rs']}");
    d.pr("a", 2, T0, None);
    let p = d.propose();
    let m = on(&p, "a <-> b");
    assert_eq!(m.conditions[1].holds, Holds::Ask);
    assert!(m.ask[0].contains("acme/app#2 were not read"), "{:?}", m.ask);
}

#[test]
fn a_branch_with_a_queue_needs_no_answer_and_one_without_does() {
    let nodes = "  - {id: a, uses: ['branch:main']}\n  - {id: b, uses: ['branch:main']}";
    let mut d = Day::new(nodes);
    let p = d.propose();
    assert_eq!(p.moves[0].mv, Move::QueueAndPin);
    assert!(p.moves[0].ask[0].contains("merge through a queue"));
    d.pr("a", 1, T0, Some(&[])).queue = Some(QueueEntry::default());
    let p = d.propose();
    assert!(p.moves[0].ask.is_empty(), "{:?}", p.moves[0]);
}

#[test]
fn the_critical_path_comes_before_a_longer_wait() {
    let mut d = Day::new(
        "  - {id: a, uses: ['lock:one']}\n  - {id: b, uses: ['lock:one']}\n  - {id: c, uses: ['path:src/lib.rs']}\n  - {id: e, uses: ['path:src/lib.rs']}",
    );
    let first = |d: &Day| d.propose().moves[0].on.clone();
    assert_eq!(first(&d), "lock:one");
    d.node("c").critical = true;
    assert_eq!(first(&d), "c <-> e");
}

#[test]
fn unrelated_work_gets_no_move_and_the_list_is_bounded() {
    let d = Day::new("  - {id: a}\n  - {id: b}");
    let p = d.propose();
    assert_eq!(p, Proposals::default());
    assert_eq!(render(&p, 5), "");
    // 8 nodes on one file are 28 pairs.
    let nodes: Vec<String> = (0..8)
        .map(|i| format!("  - {{id: n{i}, uses: ['path:src/lib.rs']}}"))
        .collect();
    let p = Day::new(&nodes.join("\n")).propose();
    assert_eq!((p.moves.len(), p.not_tried), (PROPOSALS, 28 - PROPOSALS));
    assert!(render(&p, 3).contains("(17 more; --json for all)"));
}

#[test]
fn one_node_shows_every_condition() {
    let d =
        Day::new("  - {id: a, uses: ['path:src/lib.rs']}\n  - {id: b, uses: ['path:src/lib.rs']}");
    let t = render_node(&d.propose(), "a");
    for s in [
        "move for a <-> b: stack b on a",
        "yes  every required check still runs",
        "yes  as many independent reviews",
        "yes  no test removed",
        "yes  delivery no later: p P50",
        "yes  it can be undone",
        "not split by path: they meet in one file",
    ] {
        assert!(t.contains(s), "{s} not in {t}");
    }
}

#[test]
fn delivery_is_later_only_beyond_the_forecasts_sampling_error() {
    let d = |with_h| Delivery {
        program: "p".into(),
        now_h: (10.0, 14.0),
        with_h,
        error_h: (0.4, 0.8),
    };
    assert!(!d((10.3, 14.0)).later());
    assert!(!d((9.0, 14.7)).later());
    assert!(d((10.5, 14.0)).later());
    assert!(d((10.0, 14.9)).later());
}

#[test]
fn a_quantiles_sampling_error_narrows_with_more_draws() {
    let draws = |n: u32| -> Vec<f64> { (0..n).map(|i| f64::from(i) / f64::from(n)).collect() };
    // Uniform on [0, 1): the 95% interval of the median is about 1.96 /
    // sqrt(n) wide in all, so half that each side.
    let e = sim::quantile_error(&draws(1000), 0.5);
    assert!((e - 0.031).abs() < 0.002, "{e}");
    assert!(sim::quantile_error(&draws(4000), 0.5) < e / 1.9);
}
