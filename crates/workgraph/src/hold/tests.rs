use super::*;
use crate::coupling::{self, Settings, Substrate, Window, predict};
use crate::moves::{self, Proposals};
use crate::observe::{Counts, Coverage};
use crate::reconcile::{NodeStatus, Outcome};

const H: i64 = 3600;
const T0: i64 = 1_800_000_000;

/// One program `p`; every node active for its hours (default 3), ready
/// unless it has an owner.
struct Day {
    graph: WorkGraph,
    status: Status,
    hours: BTreeMap<String, f64>,
    found: BTreeMap<String, Vec<Substrate>>,
    model: Model,
}

impl Day {
    fn new(nodes: &str) -> Day {
        let graph = WorkGraph::parse(&format!(
            "schema_version: 1\nprogram: p\nrepo: https://github.com/acme/app\nnodes:\n{nodes}"
        ))
        .unwrap();
        let status = Status {
            at: T0,
            nodes: graph
                .nodes
                .iter()
                .map(|n| NodeStatus {
                    id: n.id.clone(),
                    owner: if n.owner.is_empty() {
                        "unassigned".into()
                    } else {
                        n.owner.clone()
                    },
                    outcome: Outcome::OnTrack,
                    finish: T0 + 3 * H,
                    ..NodeStatus::default()
                })
                .collect(),
            ..Status::default()
        };
        Day {
            hours: graph.nodes.iter().map(|n| (n.id.clone(), 3.0)).collect(),
            graph,
            status,
            found: BTreeMap::new(),
            model: Model::new(T0),
        }
    }

    /// The kind scored for ten days, inside its interval, at `rate`
    /// blocks an hour over 200 hours.
    fn proven(mut self, k: SubKind, rate: f64) -> Day {
        self.model.coverage.insert(
            k,
            Coverage {
                scored: 10,
                inside: 10,
                days: 10,
                last_day: 0,
            },
        );
        self.model.kinds.insert(
            k,
            Counts {
                blocks: rate * 200.0,
                hours: 200.0,
            },
        );
        self
    }

    fn prediction(&self) -> Prediction {
        #[allow(clippy::cast_possible_truncation)]
        let window = |h: &f64| Window {
            start: T0,
            finish: T0 + (h * 3600.0) as i64,
        };
        predict(&coupling::Input {
            graph: &self.graph,
            active: self.hours.keys().cloned().collect(),
            windows: self
                .hours
                .iter()
                .map(|(k, h)| (k.clone(), window(h)))
                .collect(),
            found: self.found.clone(),
            repos: BTreeMap::new(),
            not_read: BTreeMap::new(),
            remaining: BTreeMap::new(),
            now: T0,
            settings: Settings::default(),
            model: self.model.clone(),
        })
    }

    fn lengths(&self) -> BTreeMap<String, Length> {
        self.hours
            .iter()
            .map(|(k, h)| {
                (
                    k.clone(),
                    Length {
                        p50: h * 3600.0,
                        p90: h * 1.5 * 3600.0,
                    },
                )
            })
            .collect()
    }

    fn ready(&self) -> Vec<String> {
        self.status
            .nodes
            .iter()
            .filter(|n| n.owner == "unassigned")
            .map(|n| n.id.clone())
            .collect()
    }

    fn candidates(&self) -> BTreeMap<String, Candidate> {
        let p = self.prediction();
        candidates(&Input {
            prediction: &p,
            model: &self.model,
            graph: &self.graph,
            status: &self.status,
            lengths: &self.lengths(),
            ready: &self.ready(),
            hold_above: HOLD_ABOVE,
            now: T0,
        })
    }
}

const TWO_DEPLOYS: &str = "  - {id: a, owner: 'session:s1', uses: ['lock:staging']}\n  - {id: b, uses: ['lock:staging']}\n  - {id: free}";

#[test]
fn the_second_deploy_under_a_full_lock_is_held_and_offered_to_the_first_owner() {
    let d = Day::new(TWO_DEPLOYS).proven(SubKind::Lock, 0.5);
    let c = d.candidates();
    assert_eq!(c.keys().collect::<Vec<_>>(), ["b"], "{c:?}");
    let b = &c["b"];
    assert_eq!((b.on.as_str(), b.kind), ("lock:staging", SubKind::Lock));
    assert!(b.expected_h >= HOLD_ABOVE * b.remaining_h, "{b:?}");
    let mut ledger = Ledger::default();
    let kept = ledger.update(&c, &d.ready().into_iter().collect(), T0);
    let held = held(&d.status, &c, &kept);
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].offer_to.as_deref(), Some("session:s1"));
    assert_eq!(held[0].offer_after.as_deref(), Some("a"));
    #[allow(clippy::cast_possible_truncation)]
    let until = T0 + (b.expected_h * 3600.0).ceil() as i64;
    assert_eq!(held[0].until, until);
}

#[test]
fn of_two_ready_items_on_one_lock_the_first_starts_and_the_second_is_held() {
    let d = Day::new(
        "  - {id: a, uses: ['lock:staging']}\n  - {id: b, uses: ['lock:staging']}\n  - {id: c, uses: ['lock:staging']}",
    )
    .proven(SubKind::Lock, 0.5);
    let c = d.candidates();
    assert_eq!(c.keys().collect::<Vec<_>>(), ["b", "c"], "{c:?}");
    // They wait on the one that starts, not on each other, and it has no
    // owner yet to offer them to.
    assert_eq!(
        (&c["b"].waits_on, &c["c"].waits_on),
        (&vec!["a".into()], &vec!["a".into()])
    );
    let kept = Ledger::default().update(&c, &d.ready().into_iter().collect(), T0);
    assert!(
        held(&d.status, &c, &kept)
            .iter()
            .all(|h| h.offer_to.is_none())
    );
}

#[test]
fn of_two_ready_items_on_one_file_the_first_starts() {
    let d =
        Day::new("  - {id: a, uses: ['path:src/api.rs']}\n  - {id: b, uses: ['path:src/api.rs']}")
            .proven(SubKind::Path, 0.6);
    let c = d.candidates();
    assert_eq!(c.keys().collect::<Vec<_>>(), ["b"], "{c:?}");
}

#[test]
fn an_assumption_holds_nothing_until_its_kind_is_scored() {
    let d = Day::new(TWO_DEPLOYS);
    assert!(d.candidates().is_empty());
}

#[test]
fn a_short_wait_in_a_long_item_holds_nothing() {
    let mut d = Day::new(TWO_DEPLOYS).proven(SubKind::Lock, 0.5);
    d.hours.insert("b".into(), 28.0);
    assert!(d.candidates().is_empty(), "{:?}", d.candidates());
}

#[test]
fn an_item_others_depend_on_is_never_held() {
    let d = Day::new(&format!(
        "{TWO_DEPLOYS}\n  - {{id: after, depends_on: [b]}}"
    ))
    .proven(SubKind::Lock, 0.5);
    assert!(!d.candidates().contains_key("b"));
}

#[test]
fn branch_and_reviewers_never_hold() {
    let d = Day::new(
        "  - {id: a, owner: 'session:s1', uses: ['branch:main', 'reviewers:core']}\n  - {id: b, uses: ['branch:main', 'reviewers:core']}",
    )
    .proven(SubKind::Branch, 0.9)
    .proven(SubKind::Reviewers, 0.9);
    assert!(d.candidates().is_empty(), "{:?}", d.candidates());
}

#[test]
fn a_shared_file_holds_the_item_once_path_is_proven() {
    let nodes = "  - {id: a, owner: 'session:s1', uses: ['path:src/api.rs']}\n  - {id: b, uses: ['path:src/api.rs']}";
    assert!(
        Day::new(nodes).candidates().is_empty(),
        "path is provisional"
    );
    let c = Day::new(nodes).proven(SubKind::Path, 0.6).candidates();
    let b = &c["b"];
    assert_eq!(b.kind, SubKind::Path);
    assert_eq!(b.waits_on, ["a"]);
    assert!(
        b.on.contains("src/api.rs") && b.on.ends_with("with a"),
        "{b:?}"
    );
}

#[test]
fn a_hold_ends_when_its_wait_has_passed_or_the_substrate_is_free_and_comes_once() {
    let d = Day::new(TWO_DEPLOYS).proven(SubKind::Lock, 0.5);
    let c = d.candidates();
    let active = d.ready().into_iter().collect();
    let mut l = Ledger::default();
    let first = l.update(&c, &active, T0);
    let until = first["b"].until;
    // Still held before its wait has passed, from the same start.
    assert_eq!(l.update(&c, &active, until - 1)["b"].since, T0);
    // Passed: it ends and is not held again.
    assert!(l.update(&c, &active, until).is_empty());
    assert!(l.update(&c, &active, until + H).is_empty());
    assert_eq!(l.holds["b"].ended, Some(until));

    // The lock freed: the item is no longer a candidate, and the hold ends.
    let mut l = Ledger::default();
    l.update(&c, &active, T0);
    assert!(l.update(&BTreeMap::new(), &active, T0 + 60).is_empty());
    assert!(l.update(&c, &active, T0 + 120).is_empty());
    // Done: forgotten.
    l.update(&BTreeMap::new(), &BTreeSet::new(), T0 + 180);
    assert!(l.holds.is_empty());
}

fn block(hold: bool) -> Block {
    Block {
        at: T0,
        hold,
        held: vec![Held {
            node: "p/b".into(),
            on: "lock:staging".into(),
            kind: SubKind::Lock,
            waits_on: vec!["p/a".into()],
            expected_h: 2.0,
            remaining_h: 3.0,
            since: T0,
            until: T0 + 2 * H,
            offer_to: Some("session:s1".into()),
            offer_after: Some("p/a".into()),
        }],
        ..Block::default()
    }
}

fn ready() -> Vec<Ready> {
    ["p/b", "p/free"].map(Ready::named).to_vec()
}

#[test]
fn in_shadow_mode_a_held_item_still_starts_and_its_cards_say_would() {
    let b = block(false);
    let (left, cards) = cards(&[&b], ready(), &BTreeSet::new(), T0 + H);
    assert_eq!(left.len(), 2);
    assert_eq!(
        cards.iter().map(|c| c.kind).collect::<Vec<_>>(),
        [Kind::Hold, Kind::Offer]
    );
    assert!(
        cards[0]
            .why
            .starts_with("would hold: waits for lock:staging"),
        "{cards:?}"
    );
    assert!(cards[0].why.contains("ends within 1.0 h"), "{cards:?}");
    assert_eq!(
        cards[1].why,
        "would offer to session:s1 as its next, after p/a"
    );
}

#[test]
fn with_hold_on_a_held_item_gets_no_start_and_one_no_longer_ready_no_card() {
    let b = block(true);
    let (left, cards) = cards(&[&b], ready(), &BTreeSet::new(), T0);
    assert_eq!(
        left.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
        ["p/free"]
    );
    assert!(cards[0].why.starts_with("hold: "), "{cards:?}");
    assert_eq!(cards[1].why, "offer to session:s1 as its next, after p/a");
    let (left, cards) = cards_of(&b, vec![Ready::named("p/free")]);
    assert_eq!(left.len(), 1);
    assert_eq!(cards, []);
}

fn cards_of(b: &Block, r: Vec<Ready>) -> (Vec<Ready>, Vec<Card>) {
    cards(&[b], r, &BTreeSet::new(), T0)
}

#[test]
fn the_block_shows_the_programs_edges_worst_first_with_their_moves() {
    let d = Day::new(TWO_DEPLOYS).proven(SubKind::Lock, 0.5);
    let p = d.prediction();
    let mv = Proposals {
        moves: moves::propose(&moves::Input {
            graph: &d.graph,
            status: &d.status,
            prediction: &p,
            lengths: &d.lengths(),
            programs: &d.hours.keys().map(|k| (k.clone(), "p".into())).collect(),
            goals: &BTreeMap::new(),
            changes: &BTreeMap::new(),
        })
        .unwrap()
        .moves,
        not_tried: 0,
    };
    let lines = edges(&p, &d.model, &mv, &|id| id != "free");
    let on: Vec<&str> = lines.iter().map(|l| l.on.as_str()).collect();
    assert_eq!(
        on,
        ["lock:staging", "lock:staging", "a <-> free", "b <-> free"]
    );
    assert!(lines.windows(2).all(|w| w[0].expected_h >= w[1].expected_h));
    assert!(!lines[0].provisional && lines[2].provisional, "{lines:?}");
    let first = lines[0].mv.as_deref();
    assert!(first.is_some_and(|m| m.contains("one owner")), "{lines:?}");
    assert_eq!(lines[2].mv, None);
    let free = edges(&p, &d.model, &mv, &|id| id == "free");
    assert!(free.iter().all(|l| l.kind == SubKind::None), "{free:?}");
}

#[test]
fn a_block_survives_status_json() {
    let mut b = block(true);
    b.separable = vec!["p/free".into()];
    let s = Status {
        coupling: Some(b),
        ..Status::default()
    };
    let back: Status = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
    assert_eq!(back, s);
}
