use super::*;
use crate::coupling::{Input, Settings, Window, predict};
use crate::reconcile::Outcome;

const H: i64 = 3600;
const T0: i64 = 1_800_000_000;

const GRAPH: &str = r"
schema_version: 1
program: day
substrates:
  lock:staging: {capacity: 1}
nodes:
  - {id: deploy-a, owner: 'session:one', uses: ['lock:staging']}
  - {id: deploy-b, owner: 'session:two', uses: ['lock:staging']}
  - {id: api-1, owner: 'session:three', uses: ['path:crates/api/**']}
  - {id: api-2, owner: 'session:four', uses: ['path:crates/api/src/lib.rs']}
";

fn fixture() -> (WorkGraph, Status) {
    let g = WorkGraph::parse(GRAPH).unwrap();
    let nodes = g
        .nodes
        .iter()
        .map(|n| NodeStatus {
            id: n.id.clone(),
            owner: n.owner.clone(),
            outcome: Outcome::OnTrack,
            finish: T0 + 8 * H,
            ..NodeStatus::default()
        })
        .collect();
    let status = Status {
        at: T0,
        nodes,
        ..Status::default()
    };
    (g, status)
}

fn prediction(g: &WorkGraph) -> Prediction {
    let ids: Vec<String> = g.nodes.iter().map(|n| n.id.clone()).collect();
    predict(&Input {
        graph: g,
        active: ids.iter().cloned().collect(),
        windows: ids
            .iter()
            .map(|id| {
                (
                    id.clone(),
                    Window {
                        start: T0,
                        finish: T0 + 8 * H,
                    },
                )
            })
            .collect(),
        found: BTreeMap::new(),
        repos: BTreeMap::new(),
        not_read: BTreeMap::new(),
        remaining: BTreeMap::new(),
        now: T0,
        settings: Settings::default(),
        model: Model::default(),
    })
}

fn msg(at: i64, from: &str, topic: &str, text: &str) -> Msg {
    Msg {
        at,
        from: vec![from.into()],
        to: Vec::new(),
        topic: topic.into(),
        text: text.into(),
    }
}

/// The block events, as (edge, mark, time).
fn blocks(events: &[Event]) -> Vec<(String, Mark, i64)> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::Block { edge, mark, at, .. } => Some((edge.clone(), *mark, *at)),
            _ => None,
        })
        .collect()
}

fn read(msgs: &[Msg]) -> Vec<(String, Mark, i64)> {
    let (g, s) = fixture();
    let p = prediction(&g);
    let v = View::new(&g, &s, &p, &|_| Vec::new());
    blocks(&v.bus_events(msgs, &mut Model::default()))
}

#[test]
fn hold_names_the_held_node_and_what_it_waits_on() {
    let start = |k: &str, at| (k.to_owned(), Mark::Start, at);
    assert_eq!(
        read(&[msg(T0, "two", "update", "HOLD deploy-b lock:staging")]),
        [start("deploy-b > lock:staging", T0)]
    );
    // With no thing named, the held node waits on the sender's node.
    assert_eq!(
        read(&[msg(T0, "three", "update", "HOLD api-2")]),
        [start("api-2 > api-1 path", T0)]
    );
    // The address before it is skipped.
    assert_eq!(
        read(&[msg(
            T0,
            "one",
            "update",
            "TO session two: HOLD deploy-b lock:staging"
        )]),
        [start("deploy-b > lock:staging", T0)]
    );
}

#[test]
fn waits_on_is_the_senders_wait_or_the_named_nodes() {
    assert_eq!(
        read(&[msg(T0, "one", "update", "WAITS ON lock:staging")]),
        [("deploy-a > lock:staging".to_owned(), Mark::Start, T0)]
    );
    assert_eq!(
        read(&[msg(T0, "one", "update", "api-1 WAITS ON api-2")]),
        [("api-1 > api-2 path".to_owned(), Mark::Start, T0)]
    );
}

#[test]
fn go_ends_the_bus_waits_of_the_node_it_names() {
    let got = read(&[
        msg(T0, "two", "update", "HOLD deploy-b lock:staging"),
        msg(T0 + 600, "one", "update", "GO deploy-b"),
    ]);
    assert_eq!(
        got,
        [
            ("deploy-b > lock:staging".to_owned(), Mark::Start, T0),
            ("deploy-b > lock:staging".to_owned(), Mark::End, T0 + 600),
        ]
    );
}

#[test]
fn acknowledgements_dag_posts_and_unknown_names_start_nothing() {
    assert_eq!(
        read(&[msg(T0, "two", "ack", "HOLD deploy-b lock:staging")]),
        []
    );
    assert_eq!(
        read(&[msg(T0, "two", "dag", "HOLD deploy-b lock:staging")]),
        []
    );
    assert_eq!(
        read(&[msg(T0, "two", "update", "HOLD nobody lock:staging")]),
        []
    );
    assert_eq!(
        read(&[msg(T0, "two", "update", "please HOLD deploy-b")]),
        []
    );
}

#[test]
fn messages_between_owners_are_exchanges_and_the_rest_noise() {
    let (graph, status) = fixture();
    let p = prediction(&graph);
    let v = View::new(&graph, &status, &p, &|_| Vec::new());
    let mut m = Model::default();
    let to_two = |at| Msg {
        to: vec!["two".into()],
        ..msg(at, "one", "update", "the lock is free soon")
    };
    let ev = v.bus_events(
        &[
            to_two(T0),
            // Inside the gap: the same exchange.
            to_two(T0 + 300),
            msg(T0 + 400, "one", "update", "a broadcast"),
            to_two(T0 + 300 + EXCHANGE_GAP + 1),
        ],
        &mut m,
    );
    let exchanges = ev
        .iter()
        .filter(|e| matches!(e, Event::Exchange { .. }))
        .count();
    assert_eq!(exchanges, 2);
    assert_eq!((m.readers.tally.between, m.readers.tally.noise), (3, 1));
}

#[test]
fn a_feed_line_is_read_or_named_and_one_about_other_work_is_skipped() {
    let (graph, status) = fixture();
    let p = prediction(&graph);
    let v = View::new(&graph, &status, &p, &|_| Vec::new());
    let line = |waiting: &str, time: &str| {
        format!(
            r#"{{"time":"{time}","waiting":"{waiting}","substrate":"lock:staging","mark":"start"}}"#
        )
    };
    let e = v
        .feed_event(&line("deploy-a", "2027-01-15T08:00:00Z"))
        .unwrap();
    assert_eq!(
        blocks(&e.into_iter().collect::<Vec<_>>()),
        [("deploy-a > lock:staging".to_owned(), Mark::Start, T0)]
    );
    assert!(matches!(
        v.feed_event(&line("elsewhere", "2027-01-15T08:00:00Z")),
        Ok(None)
    ));
    assert!(
        v.feed_event(&line("deploy-a", "yesterday"))
            .unwrap_err()
            .contains("RFC 3339")
    );
    assert!(v.feed_event("not json").is_err());
    let by_node =
        r#"{"time":"2027-01-15T08:00:00Z","waiting":"api-1","blocking":"api-2","mark":"end"}"#;
    assert_eq!(
        blocks(
            &v.feed_event(by_node)
                .unwrap()
                .into_iter()
                .collect::<Vec<_>>()
        ),
        [("api-1 > api-2 path".to_owned(), Mark::End, T0)]
    );
}

#[test]
fn a_lock_history_starts_a_wait_on_refusal_and_ends_it_on_taking() {
    let (g, s) = fixture();
    let p = prediction(&g);
    let v = View::new(&g, &s, &p, &|_| Vec::new());
    let rule = LockRule::new(
        r"^lock (?P<lock>\S+) refused to (?P<holder>\S+)$",
        r"^lock (?P<lock>\S+) taken by (?P<holder>\S+)$",
    )
    .unwrap();
    let got = blocks(&v.lock_events(
        &[
            (T0, "lock staging refused to two".into()),
            (T0 + 600, "lock staging taken by two".into()),
            (T0 + 700, "lock other refused to two".into()),
            (T0 + 800, "lock staging refused to nobody".into()),
        ],
        &rule,
    ));
    assert_eq!(
        got,
        [
            ("deploy-b > lock:staging".to_owned(), Mark::Start, T0),
            ("deploy-b > lock:staging".to_owned(), Mark::End, T0 + 600),
        ]
    );
    assert!(LockRule::new(r"(?P<lock>\S+)", r"(?P<lock>\S+) (?P<holder>\S+)").is_err());
}

#[test]
fn a_green_head_waits_for_review_unless_it_is_a_draft() {
    let pr = PrFacts {
        state: "OPEN".into(),
        head: "abc".into(),
        required: Some(Vec::new()),
        ..PrFacts::default()
    };
    let seen = ("abc".to_owned(), T0);
    assert_eq!(
        on_review(&pr, Some(&seen), H, T0 + 2 * H),
        (Ok(Some(T0 + H)), Some(T0))
    );
    let draft = PrFacts { draft: true, ..pr };
    assert_eq!(
        on_review(&draft, Some(&seen), H, T0 + 2 * H),
        (Ok(None), None)
    );
}

fn open_at(kind: SubKind, at: i64, source: &str) -> crate::observe::EdgeState {
    crate::observe::EdgeState {
        kind,
        counts: crate::observe::Counts::default(),
        open: Some(crate::observe::Open {
            at,
            source: source.into(),
        }),
        day: None,
    }
}

#[test]
fn a_wait_of_a_node_no_longer_active_ends_whatever_began_it() {
    let (g, s) = fixture();
    let p = prediction(&g);
    let view = View::new(&g, &s, &p, &|_| Vec::new());
    let mut model = Model {
        updated: T0,
        ..Model::default()
    };
    for (key, source) in [
        ("gone-a > lock:staging", SOURCE_LOCK),
        ("gone-b > deploy-a lock", SOURCE_EVENTS),
        ("gone-c > lock:staging", SOURCE_BUS),
        ("deploy-b > lock:staging", SOURCE_LOCK),
    ] {
        model
            .edges
            .insert(key.into(), open_at(SubKind::Lock, T0 - H, source));
    }
    // gone-c's wait was already ended in this pass.
    let batch = [block(
        "gone-c > lock:staging".into(),
        SubKind::Lock,
        Mark::End,
        T0,
        SOURCE_BUS,
        String::new(),
    )];
    let got: Vec<(String, String)> = view
        .left(&model, &batch)
        .into_iter()
        .filter_map(|e| match e {
            Event::Block {
                edge,
                mark: Mark::End,
                source,
                ..
            } => Some((edge, source)),
            _ => None,
        })
        .collect();
    assert_eq!(
        got,
        [
            ("gone-a > lock:staging".to_owned(), SOURCE_LOCK.to_owned()),
            (
                "gone-b > deploy-a lock".to_owned(),
                SOURCE_EVENTS.to_owned()
            ),
        ]
    );
}

#[test]
fn a_bus_wait_ends_when_its_node_leaves_another_artifact() {
    let (g, mut s) = fixture();
    for n in &mut s.nodes {
        if n.id == "deploy-b" {
            n.last = Some("commit: fix the check".into());
            n.age = H;
        }
    }
    let p = prediction(&g);
    let view = View::new(&g, &s, &p, &|_| Vec::new());
    let mut model = Model::default();
    let key = "deploy-b > lock:staging";
    model
        .edges
        .insert(key.into(), open_at(SubKind::Lock, T0 - 2 * H, SOURCE_BUS));
    assert_eq!(
        blocks(&view.bus_events(&[], &mut model)),
        [(key.to_owned(), Mark::End, T0 - H)]
    );
    // A bus message is not work.
    for n in &mut s.nodes {
        n.last = Some("bus: still waiting".into());
    }
    let view = View::new(&g, &s, &p, &|_| Vec::new());
    assert_eq!(view.bus_events(&[], &mut model), []);
}
