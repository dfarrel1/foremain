//! The observed rows of design 51.11: ten quiet scored days, then one day
//! whose bus shows a branch moving under hand-built trees, reviewers busy
//! all day, stall alerts, and two unrelated nodes that block each other.
//! Every pass is an hour: predict from the model, read that hour's
//! messages, add the hour. The recommended moves are checked row by row at
//! the end.

use std::collections::BTreeMap;

use foremain_workgraph::WorkGraph;
use foremain_workgraph::coupling::{Input, Prediction, Settings, SubKind, Window, predict};
use foremain_workgraph::hold;
use foremain_workgraph::moves::{self, Length, Move, Proposal, Proposals};
use foremain_workgraph::observe::{Blind, Counts, Coverage, Event, Model, Score};
use foremain_workgraph::reconcile::{NodeStatus, Outcome, Status};
use foremain_workgraph::signals::{Msg, Surprises, View};

const H: i64 = 3600;
const T0: i64 = 1_800_000_000;
const QUIET_DAYS: i64 = 10;

const GRAPH: &str = r"
schema_version: 1
program: day
nodes:
  - {id: build-1, owner: 'session:b1', uses: ['branch:main', 'reviewers:team', 'path:build/one/**']}
  - {id: build-2, owner: 'session:b2', uses: ['branch:main', 'reviewers:team', 'path:build/two/**']}
  - {id: e1, owner: 'session:e1', uses: ['reviewers:team', 'path:efforts/one/**']}
  - {id: e2, owner: 'session:e2', uses: ['reviewers:team', 'path:efforts/two/**']}
  - {id: e3, owner: 'session:e3', uses: ['reviewers:team', 'path:efforts/three/**']}
  - {id: e4, owner: 'session:e4', uses: ['reviewers:team', 'path:efforts/four/**']}
  - {id: e5, owner: 'session:e5', uses: ['reviewers:team', 'path:efforts/five/**']}
  - {id: x, owner: 'session:x', uses: ['reviewers:x-team', 'path:x/**']}
  - {id: y, owner: 'session:y', uses: ['reviewers:y-team', 'path:y/**']}
  - {id: p-1, owner: 'session:p1', uses: ['reviewers:team', 'path:shared/lib.rs']}
  - {id: p-2, owner: 'session:p2', uses: ['reviewers:team', 'path:shared/lib.rs']}
";

const EFFORTS: [&str; 5] = ["e1", "e2", "e3", "e4", "e5"];

fn active(day: i64) -> Vec<&'static str> {
    let mut ids = vec!["build-1", "build-2", "x", "y"];
    ids.extend(EFFORTS);
    // The two nodes on one file start on the test day.
    if day == QUIET_DAYS {
        ids.extend(["p-1", "p-2"]);
    }
    ids
}

fn status(g: &WorkGraph, ids: &[&str], now: i64) -> Status {
    Status {
        at: now,
        nodes: g
            .nodes
            .iter()
            .filter(|n| ids.contains(&n.id.as_str()))
            .map(|n| NodeStatus {
                id: n.id.clone(),
                owner: n.owner.clone(),
                outcome: Outcome::OnTrack,
                finish: now + 8 * H,
                ..NodeStatus::default()
            })
            .collect(),
        ..Status::default()
    }
}

fn prediction(g: &WorkGraph, ids: &[&str], now: i64, m: &Model) -> Prediction {
    let window = Window {
        start: now,
        finish: now + 8 * H,
    };
    predict(&Input {
        graph: g,
        active: ids.iter().map(|s| (*s).to_owned()).collect(),
        windows: ids.iter().map(|s| ((*s).to_owned(), window)).collect(),
        found: BTreeMap::new(),
        repos: BTreeMap::new(),
        not_read: BTreeMap::new(),
        remaining: BTreeMap::new(),
        now,
        settings: Settings::default(),
        model: m.clone(),
    })
}

fn say(at: i64, from: &str, text: &str) -> Msg {
    Msg {
        at,
        from: vec![from.into()],
        to: Vec::new(),
        topic: "update".into(),
        text: text.into(),
    }
}

/// The test day's messages, by hour of the day: each wait begins in its
/// own hour and ends within it.
fn test_day(day_start: i64) -> Vec<Msg> {
    let at = |hour: i64, min: i64| day_start + hour * H + min * 60;
    let mut out = Vec::new();
    let mut wait = |hour: i64, from: &str, node: &str, on: &str| {
        out.push(say(at(hour, 5), from, &format!("{node} WAITS ON {on}")));
        out.push(say(at(hour, 50), from, &format!("GO {node}")));
    };
    for hour in [2, 6, 10] {
        // The branch moves under a tree built by hand from its tip.
        wait(hour, "b1", "build-1", "branch:main");
        wait(hour + 1, "b2", "build-2", "branch:main");
        // Two nodes with nothing in common wait on each other.
        wait(hour + 2, "x", "x", "y");
    }
    // The reviewers are busy all day: every effort waits on them three
    // times.
    for (i, e) in EFFORTS.iter().enumerate() {
        let from = format!("e{}", i + 1);
        for hour in [13, 16, 19] {
            wait(
                hour + i64::try_from(i).unwrap() % 2,
                &from,
                e,
                "reviewers:team",
            );
        }
    }
    // Stall alerts fill an hour.
    for min in 0..30 {
        out.push(say(
            at(21, min * 2),
            "critpath",
            "critpath STALL: build-1 unchanged 64 min",
        ));
    }
    out.sort_by_key(|m| m.at);
    out
}

struct Run {
    scores: Vec<Score>,
    events: Vec<Event>,
    noise: u64,
    /// The prediction as the test day begins.
    first: Option<Prediction>,
    /// The prediction at its last pass.
    last: Prediction,
}

fn run() -> (Model, Run) {
    let graph = WorkGraph::parse(GRAPH).unwrap();
    let day_start = T0 + QUIET_DAYS * 24 * H;
    let msgs = test_day(day_start);
    let mut m = Model::new(T0);
    let mut run = Run {
        scores: Vec::new(),
        events: Vec::new(),
        noise: 0,
        first: None,
        last: prediction(&graph, &active(0), T0, &m),
    };
    for hour in 1..=(QUIET_DAYS + 1) * 24 {
        let now = T0 + hour * H;
        // The pass at the end of a day still sees that day's nodes.
        let ids = active((hour - 1) / 24);
        let p = prediction(&graph, &ids, now, &m);
        let status = status(&graph, &ids, now);
        let v = View::new(&graph, &status, &p, &|_| Vec::new());
        let hour_msgs: Vec<Msg> = msgs
            .iter()
            .filter(|x| x.at > now - H && x.at <= now)
            .cloned()
            .collect();
        let noise_before = m.readers.tally.noise;
        let seen = v.bus_events(&hour_msgs, &mut m);
        run.noise += m.readers.tally.noise.saturating_sub(noise_before);
        let scored = m.add(now, 1.0, &Blind::default(), &p.trials(), &p.live(), &seen);
        run.events.extend(seen);
        if now > day_start {
            run.scores.extend(scored);
            if run.first.is_none() {
                run.first = Some(p.clone());
            }
        }
        run.last = p;
    }
    (m, run)
}

fn score<'a>(r: &'a Run, key: &str) -> &'a Score {
    r.scores
        .iter()
        .find(|s| s.key == key)
        .unwrap_or_else(|| panic!("{key} not scored"))
}

#[test]
fn the_test_days_observed_rows_come_out_as_written() {
    let (m, r) = run();
    for k in [SubKind::Branch, SubKind::Reviewers, SubKind::None] {
        assert!(!m.is_provisional(k), "{k} is provisional after ten days");
    }

    // A branch moves under trees built by hand from its tip.
    for key in ["build-1 > branch:main", "build-2 > branch:main"] {
        let s = score(&r, key);
        assert!(s.above() && s.observed == 3, "{s:?}");
    }

    // The reviewers are busy all day: above the interval for every effort.
    for e in EFFORTS {
        let s = score(&r, &format!("{e} > reviewers:team"));
        assert!(s.above() && s.observed == 3, "{s:?}");
    }

    // Two nodes on one file, nothing scored yet: not separable when they
    // start, and `path` is provisional all day.
    let first = r.first.as_ref().unwrap().separable();
    assert!(
        !first.contains(&"p-1") && !first.contains(&"p-2"),
        "{first:?}"
    );
    assert!(m.is_provisional(SubKind::Path));
    let p = &r.last;
    let sep = p.separable();

    // Stall alerts are noise: no exchange and no block.
    assert!(r.noise >= 30, "{}", r.noise);
    assert!(!r.events.iter().any(|e| matches!(e, Event::Exchange { .. })));

    // The five efforts stay separable, and no exchange is predicted among
    // them above 0.1 an hour.
    for e in EFFORTS {
        assert!(sep.contains(&e), "{e} not separable: {sep:?}");
    }
    let owners: Vec<String> = EFFORTS.iter().map(|e| format!("session:{e}")).collect();
    for t in p
        .talk
        .iter()
        .filter(|t| owners.contains(&t.a) && owners.contains(&t.b))
    {
        assert!(t.rate.mean() <= 0.1, "{} {}: {}", t.a, t.b, t.rate.mean());
    }

    // Two nodes with no shared substrate block each other three times:
    // surprising under `none`, with the line to add to `uses`.
    let s = score(&r, "x > y none");
    assert!(s.above() && s.observed == 3, "{s:?}");
    let raised = Surprises::since(
        &r.scores
            .iter()
            .cloned()
            .map(Event::Scored)
            .collect::<Vec<_>>(),
        i64::MIN,
    );
    let line = raised
        .lines()
        .into_iter()
        .find(|l| l.starts_with("x > y none:"))
        .unwrap_or_else(|| panic!("not raised: {:?}", raised.lines()));
    assert!(line.ends_with("add it to `uses` of both"), "{line}");
}

/// The moves for these nodes, all active with 8 hours left.
fn recommended(nodes: &[String], m: &Model) -> (Prediction, Proposals) {
    let g = WorkGraph::parse(&format!(
        "schema_version: 1\nprogram: day\nnodes:\n{}",
        nodes.join("\n")
    ))
    .unwrap();
    let ids: Vec<&str> = g.nodes.iter().map(|n| n.id.as_str()).collect();
    let p = prediction(&g, &ids, T0, m);
    let length = Length {
        p50: 8.0 * 3600.0,
        p90: 12.0 * 3600.0,
    };
    let found = moves::propose(&moves::Input {
        graph: &g,
        status: &status(&g, &ids, T0),
        prediction: &p,
        lengths: &ids.iter().map(|i| ((*i).to_owned(), length)).collect(),
        programs: &ids
            .iter()
            .map(|i| ((*i).to_owned(), "day".to_owned()))
            .collect(),
        goals: &BTreeMap::new(),
        changes: &BTreeMap::new(),
    })
    .unwrap();
    (p, found)
}

fn nodes(n: usize, uses: &str) -> Vec<String> {
    (0..n)
        .map(|i| {
            format!("  - {{id: n{i}, owner: 'session:s{i}', uses: [{uses}, 'path:own/{i}/**']}}")
        })
        .collect()
}

fn on<'a>(p: &'a Proposals, what: &str) -> &'a Proposal {
    p.moves.iter().find(|m| m.on == what).unwrap()
}

#[test]
fn the_test_days_moves_come_out_as_written() {
    let new = Model::new(T0);

    // Two sessions deploy under one lock.
    let (_, p) = recommended(&nodes(2, "'lock:staging'"), &new);
    assert_eq!(on(&p, "lock:staging").mv, Move::OneOwner);

    // Every change waits for one signer: the top edge, signed in batches,
    // and a question about a second signer.
    let (edges, p) = recommended(
        &nodes(6, "'signer:release', 'branch:main', 'reviewers:team'"),
        &new,
    );
    assert_eq!(edges.queues[0].substrate.kind, SubKind::Signer);
    let m = &p.moves[0];
    assert_eq!(
        (m.on.as_str(), m.mv),
        ("signer:release", Move::SignInBatches)
    );
    assert!(m.ask.iter().any(|q| q.contains("second signer")), "{m:?}");

    // A record for each of 100 pull requests: one per batch, and a
    // question about checking at publication.
    let (_, p) = recommended(&nodes(100, "'record:release'"), &new);
    assert_eq!(p.moves.len(), 1);
    let m = &p.moves[0];
    assert_eq!((m.mv, m.nodes.len()), (Move::OneRecord, 100));
    assert!(m.ask.iter().any(|q| q.contains("at publication")), "{m:?}");

    // After the day itself: pin the branch, and order the reviews without
    // proposing fewer.
    let (learned, _) = run();
    let text: Vec<String> = GRAPH
        .lines()
        .filter(|l| l.starts_with("  - "))
        .map(str::to_owned)
        .collect();
    let (_, p) = recommended(&text, &learned);
    let branch = on(&p, "branch:main");
    assert_eq!(branch.mv, Move::QueueAndPin);
    assert!(branch.text.contains("pins a commit"), "{}", branch.text);
    let reviews = on(&p, "reviewers:team");
    assert_eq!(
        reviews.mv,
        Move::CriticalFirst,
        "{:#?}",
        (&reviews.ruled_out, &reviews.delivery)
    );
    assert_eq!(reviews.ask, Vec::<String>::new());

    // The efforts are in no move but the order of reviews, and nothing
    // proposed delivers later.
    for m in &p.moves {
        let efforts = m.nodes.iter().any(|n| EFFORTS.contains(&n.as_str()));
        assert!(!efforts || m.on == "reviewers:team", "{m:?}");
        assert_ne!(m.mv, Move::Serialize, "{m:?}");
    }
}

/// The items the hold test of 51.8 holds, when every node is active for
/// `hours` and those without an owner are ready.
fn held(text: &[String], hours: f64, m: &Model) -> Vec<String> {
    let g = WorkGraph::parse(&format!(
        "schema_version: 1\nprogram: day\nnodes:\n{}",
        text.join("\n")
    ))
    .unwrap();
    let ids: Vec<&str> = g.nodes.iter().map(|n| n.id.as_str()).collect();
    #[allow(clippy::cast_possible_truncation)]
    let window = Window {
        start: T0,
        finish: T0 + (hours * 3600.0) as i64,
    };
    let p = predict(&Input {
        graph: &g,
        active: ids.iter().map(|s| (*s).to_owned()).collect(),
        windows: ids.iter().map(|s| ((*s).to_owned(), window)).collect(),
        found: BTreeMap::new(),
        repos: BTreeMap::new(),
        not_read: BTreeMap::new(),
        remaining: BTreeMap::new(),
        now: T0,
        settings: Settings::default(),
        model: m.clone(),
    });
    let mut status = status(&g, &ids, T0);
    for n in &mut status.nodes {
        if n.owner.is_empty() {
            n.owner = "unassigned".into();
        }
    }
    let length = Length {
        p50: hours * 3600.0,
        p90: hours * 1.5 * 3600.0,
    };
    hold::candidates(&hold::Input {
        prediction: &p,
        model: m,
        graph: &g,
        status: &status,
        lengths: &ids.iter().map(|i| ((*i).to_owned(), length)).collect(),
        ready: &status
            .nodes
            .iter()
            .filter(|n| n.owner == "unassigned")
            .map(|n| n.id.clone())
            .collect::<Vec<_>>(),
        hold_above: hold::HOLD_ABOVE,
        now: T0,
    })
    .into_keys()
    .collect()
}

#[test]
fn the_test_days_holds_come_out_as_written() {
    // Two sessions deploy under one lock, which has been scored for ten
    // days and blocked half its hours: the second deploy is held, and one
    // owner runs both (the moves above).
    let mut lock = Model::new(T0);
    lock.coverage.insert(
        SubKind::Lock,
        Coverage {
            scored: 10,
            inside: 10,
            days: 10,
            last_day: 0,
        },
    );
    lock.kinds.insert(
        SubKind::Lock,
        Counts {
            blocks: 100.0,
            hours: 200.0,
        },
    );
    let deploys = [
        "  - {id: deploy-1, owner: 'session:d1', uses: ['lock:staging']}".to_owned(),
        "  - {id: deploy-2, uses: ['lock:staging']}".to_owned(),
    ];
    assert_eq!(held(&deploys, 2.0, &lock), ["deploy-2"]);

    // After the day, with every node of it ready: the reviewers busy all
    // day and the moving branch hold nothing, the five efforts are never
    // held, and the two nodes on one file are not held while `path` is
    // provisional.
    let (learned, _) = run();
    let text: Vec<String> = GRAPH
        .lines()
        .filter(|l| l.starts_with("  - "))
        .map(|l| {
            let at = l.find(", owner").unwrap();
            let end = l[at..].find("',").unwrap() + at + 1;
            format!("{}{}", &l[..at], &l[end..])
        })
        .collect();
    assert!(text[0].contains("build-1, uses"), "{}", text[0]);
    assert_eq!(held(&text, 8.0, &learned), Vec::<String>::new());
}
