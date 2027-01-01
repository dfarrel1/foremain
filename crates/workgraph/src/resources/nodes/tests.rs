// Times and counts here are small whole numbers.
#![allow(clippy::cast_precision_loss)]

use super::*;
use crate::WorkGraph;
use crate::forecast::{SEED, forecast_spans};
use crate::plan::plan;
use crate::reconcile::NodeStatus;
use crate::resources::learn::learn;
use crate::resources::measured::{By, Measure};
use crate::resources::watch::{Look, Off, Rule, Sample, Watch};
use crate::resources::{Curve, Grid, Hold, Machine, Other, curve};

const T0: i64 = 1_800_000_000;
const M: i64 = 60;
const H: i64 = 3600;

/// `second` follows `first`. Every resource has the same numbers.
fn graph() -> WorkGraph {
    let one = "{median: 10, p90: 10.01, stays: 1, cleanup: {median: 30m, p90: 1h}}";
    WorkGraph::parse(&format!(
        "
schema_version: 1
program: site
kinds:
  build:
    prior: {{median: 1h, p90: 61m}}
    takes: {{disk: {one}, memory: {one}, processor: {one}}}
nodes:
  - {{id: first, owner: unassigned, expect: 1h}}
  - {{id: second, owner: unassigned, expect: 1h, kind: build, depends_on: [first]}}
"
    ))
    .unwrap()
}

/// The curve of the one machine `free` room, through every step a caller
/// takes.
fn planned(
    r: Resource,
    free: f64,
    rows: &[Measure],
    holds: &[Hold],
    done: &[(&str, i64)],
    ready: &[(&str, i64)],
) -> Curve {
    let g = graph();
    let map = |v: &[(&str, i64)]| v.iter().map(|&(k, t)| (k.to_owned(), t)).collect();
    let (done, ready): (BTreeMap<String, i64>, BTreeMap<String, i64>) = (map(done), map(ready));
    let fits = BTreeMap::from([(
        "build".to_owned(),
        WorkGraph::prior_fit(&g.kinds["build"]).unwrap(),
    )]);
    let pl = plan(&g, &done, &ready, T0);
    let (_, spans) = forecast_spans(&g, &fits, &pl, &done, &ready, T0, 200, SEED);
    let on = g
        .nodes
        .iter()
        .map(|n| (n.id.clone(), "host-a".to_owned()))
        .collect();
    let priors = learn(&g, &[], &BTreeMap::new(), T0);
    let mut p = Planned::default();
    let m = Measured::new(rows);
    p.add(&g, r, &on, &spans, &done, &priors, &m, T0);
    let machine = Machine {
        name: "host-a".into(),
        free,
        floor: 20.0,
        other: Other::default(),
    };
    curve(&machine, &p.work, holds, &p.spans, T0, Grid::default())
}

fn at(c: &Curve, t: i64) -> f64 {
    c.at(t).unwrap().p50
}

fn about(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.1
}

fn row(r: Resource, amount: f64, at: i64, after_end: Option<i64>) -> Measure {
    Measure {
        of: "room-second".into(),
        by: By::Lease,
        node: Some("site/second".into()),
        resource: r,
        amount: Some(amount),
        at,
        after_end,
    }
}

#[test]
fn a_node_that_starts_late_takes_its_room_late() {
    let on_time = planned(
        Resource::Disk,
        40.0,
        &[],
        &[],
        &[("first", T0)],
        &[("second", T0)],
    );
    let late = planned(Resource::Disk, 40.0, &[], &[], &[], &[("first", T0)]);
    assert!(
        about(at(&on_time, T0 + H), 30.0),
        "{}",
        at(&on_time, T0 + H)
    );
    assert!(about(at(&late, T0 + H), 40.0), "its dependency runs first");
    assert!(about(at(&late, T0 + 2 * H + 5 * M), 30.0));
    let back = |c: &Curve| c.returns[0].at;
    assert!((back(&late) - back(&on_time) - H).abs() < 10 * M);
    assert_eq!(late.returns[0].id, "site/second");
}

#[test]
fn a_lease_and_its_node_are_one_claim_in_the_plan_and_in_the_reading() {
    let ready = [("second", T0 - 30 * M)];
    let done = [("first", T0 - 30 * M)];
    let rows = [
        row(Resource::Disk, 4.0, T0 - 30 * M, None),
        row(Resource::Disk, 4.0, T0, None),
    ];
    let m = Measured::new(&rows);
    let hold = Hold {
        id: "room-second".into(),
        on: "host-a".into(),
        node: m.owner(Resource::Disk, "room-second", T0).map(Into::into),
        used: 4.0,
        still: 20.0,
        ends: None,
    };
    let reading = m.reading(Resource::Disk, T0, 40.0);
    assert_eq!(
        reading.used,
        BTreeMap::from([("site/second".to_owned(), Some(4.0))])
    );
    let alone = planned(Resource::Disk, 40.0, &rows, &[], &done, &ready);
    let both = planned(Resource::Disk, 40.0, &rows, &[hold], &done, &ready);
    assert_eq!(alone, both);
    // 6 of its 10 are still to come, not 10 and not the lease's 20.
    assert!(
        about(at(&both, T0 + 40 * M), 34.0),
        "{}",
        at(&both, T0 + 40 * M)
    );
}

/// `second` ended `ago` seconds before now and holds 10 since.
fn over(r: Resource, ago: i64) -> Vec<Measure> {
    vec![
        row(r, 10.0, T0 - ago - H, None),
        row(r, 10.0, T0 - ago, Some(0)),
        row(r, 10.0, T0, Some(ago)),
    ]
}

#[test]
fn an_overdue_cleanup_is_shown_and_not_counted_on() {
    for r in Resource::ALL {
        // Also when the node is not done yet: its run is over.
        for done in [
            vec![("first", T0 - 5 * H)],
            vec![("first", T0 - 5 * H), ("second", T0 - M)],
        ] {
            let ready = [("second", T0 - 5 * H)];
            let c = planned(r, 25.0, &over(r, 20 * M), &[], &done, &ready);
            assert_eq!(c.returns.len(), 1, "due soon");
            assert!(about(at(&c, T0 + 5 * H), 35.0));

            let c = planned(r, 25.0, &over(r, 2 * H), &[], &done, &ready);
            assert_eq!(c.returns, Vec::new(), "past nine in ten of its kind");
            assert!(about(at(&c, T0 + 5 * H), 25.0));
        }
    }
}

#[test]
fn a_cleanup_that_came_is_not_planned_again() {
    let mut rows = over(Resource::Disk, 20 * M);
    rows.push(row(Resource::Disk, 2.0, T0, Some(20 * M)));
    rows[2].at -= M;
    rows[2].after_end = Some(19 * M);
    let c = planned(
        Resource::Disk,
        33.0,
        &rows,
        &[],
        &[("first", T0 - 5 * H)],
        &[("second", T0 - 5 * H)],
    );
    assert_eq!(c.returns, Vec::new());
    assert!(about(at(&c, T0 + 5 * H), 33.0));
}

#[test]
fn a_done_node_nobody_measured_has_nothing_to_give_back() {
    let c = planned(
        Resource::Disk,
        25.0,
        &[],
        &[],
        &[("first", T0 - H), ("second", T0 - M)],
        &[],
    );
    assert_eq!(c.returns, Vec::new());
    assert!(c.points.iter().all(|p| about(p.p50, 25.0)));
    assert_eq!(c.not_counted, Vec::<String>::new());
}

#[test]
fn every_resource_has_the_same_curve_and_its_own_margin() {
    let of = |r| {
        planned(
            r,
            40.0,
            &[row(r, 3.0, T0, None)],
            &[],
            &[("first", T0 - 10 * M)],
            &[("second", T0 - 10 * M)],
        )
    };
    let disk = of(Resource::Disk);
    for r in Resource::ALL {
        let c = of(r);
        assert_eq!(c, disk);
        // 0.7 under the plan, three readings in a row.
        let mut w = Watch::default();
        let mut seen: Vec<Sample> = Vec::new();
        let mut last = Look::Quiet;
        for i in 0..3 {
            let t = T0 + i * M;
            let free = c.at(t).unwrap().p10 - 0.7;
            let reading = Measured::default().reading(r, t, free);
            seen.push((&reading).into());
            last = w.look(&c, &seen, t, &Rule::of(r));
        }
        let raised = matches!(last, Look::Raised(Off::Level { .. }));
        assert_eq!(raised, r == Resource::Processor, "{r:?}: {last:?}");
    }
}

#[test]
fn planned_and_measured_use_stand_side_by_side_on_the_node() {
    let g = graph();
    let priors = learn(&g, &[], &BTreeMap::new(), T0);
    let mut s = Status {
        at: T0,
        nodes: ["first", "second"]
            .map(|id| NodeStatus {
                id: id.into(),
                ..NodeStatus::default()
            })
            .into(),
        ..Status::default()
    };
    let mut rows = over(Resource::Disk, 2 * H);
    rows[0].amount = Some(12.0);
    lay(&g, &mut s, &priors, &Measured::new(&rows));
    assert_eq!(s.nodes[0].uses, Vec::new());
    let [disk, memory, _] = s.nodes[1].uses.as_slice() else {
        panic!("{:?}", s.nodes[1].uses)
    };
    assert!(about(disk.planned_p50.unwrap(), 10.0));
    assert_eq!((disk.held, disk.peak), (Some(10.0), Some(12.0)));
    assert_eq!(disk.read_at, Some(T0));
    assert!(disk.overdue);
    assert!((disk.cleanup_by.unwrap() - (T0 - H)).abs() <= 1);
    // Planned and not measured.
    assert!(memory.planned_p90.is_some());
    assert_eq!(
        (memory.held, memory.read_at, memory.overdue),
        (None, None, false)
    );
}
