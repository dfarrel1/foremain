// Times and counts here are small whole numbers.
#![allow(clippy::cast_precision_loss)]

use super::watch::{Look, Off, Rule, Sample, Watch};
use super::*;

const T0: i64 = 1_800_000_000;
const M: i64 = 60;
const H: i64 = 3600;

fn machine(free: f64) -> Machine {
    Machine {
        name: "host-a".into(),
        free,
        floor: 20.0,
        other: Other::default(),
    }
}

/// `gib` reached at the end of the run and kept, cleaned up `after` seconds
/// later.
fn disk(gib: f64, after: Option<f64>) -> Shape {
    Shape {
        peak: Size::Fixed(gib),
        rise: 1.0,
        stays: 1.0,
        cleanup: after.map(|s| Cleanup {
            after: Size::Fixed(s),
            leaves: 0.0,
        }),
    }
}

fn work(id: &str, shape: Option<Shape>) -> Work {
    Work {
        id: id.into(),
        on: "host-a".into(),
        shape,
        used: None,
    }
}

/// Each node's start and end, seconds from now, the same in every pass.
fn spans(v: &[(&str, i64, i64)]) -> BTreeMap<String, Vec<Span>> {
    v.iter()
        .map(|&(id, a, b)| {
            let s = Span {
                start: T0 + a,
                end: T0 + b,
            };
            (id.to_owned(), vec![s])
        })
        .collect()
}

fn plan(m: &Machine, w: &[Work], h: &[Hold], s: &BTreeMap<String, Vec<Span>>) -> Curve {
    curve(m, w, h, s, T0, Grid::default())
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

/// 40 GiB free over a floor of 20. The first node takes 15 and ends after
/// one hour; the second takes 12 between hours two and three.
fn two_nodes(first_cleanup: f64) -> Curve {
    let w = [
        work("first", Some(disk(15.0, Some(first_cleanup)))),
        work("second", Some(disk(12.0, None))),
    ];
    plan(
        &machine(40.0),
        &w,
        &[],
        &spans(&[("first", 0, H), ("second", 2 * H, 3 * H)]),
    )
}

#[test]
fn a_cleanup_after_the_floor_is_crossed_does_not_hide_the_crossing() {
    let c = two_nodes((4 * H) as f64);
    // 25 left after the first; the second passes 5 of its 12 at 25 min.
    let at = c.crossing.likely.unwrap();
    assert!((T0 + 2 * H + 25 * M..=T0 + 2 * H + 30 * M).contains(&at));
    assert_eq!(c.crossing.early, Some(at));
    assert_eq!(c.returns.len(), 1);
    assert!(c.returns[0].at > at, "the room comes back too late");
    assert!(near(c.returns[0].amount, 15.0));
}

#[test]
fn a_cleanup_before_the_second_node_leaves_no_crossing() {
    let c = two_nodes((30 * M) as f64);
    assert_eq!(c.crossing, Crossing::default());
    assert_eq!(c.returns[0].at, T0 + 90 * M);
    assert!(near(c.at(T0 + H).unwrap().p50, 25.0));
    assert!(near(c.at(T0 + 5 * H).unwrap().p50, 28.0));
}

#[test]
fn a_running_node_goes_on_from_what_it_holds() {
    // Half way, 9 of 10 already written: 1 more, not 5.
    let mut w = work("a", Some(disk(10.0, None)));
    w.used = Some(9.0);
    let s = spans(&[("a", -H, H)]);
    let c = plan(&machine(40.0), &[w.clone()], &[], &s);
    assert!(near(c.points[0].p50, 40.0));
    assert!(near(c.at(T0 + H).unwrap().p50, 39.0));
    // Over its peak already: it stays there.
    w.used = Some(13.0);
    let c = plan(&machine(40.0), &[w], &[], &s);
    assert!(near(c.at(T0 + H).unwrap().p50, 40.0));
}

#[test]
fn an_overdue_cleanup_is_not_counted_until_it_is_measured() {
    let mut w = work("a", Some(disk(10.0, Some((10 * M) as f64))));
    w.used = Some(10.0);
    let c = plan(&machine(25.0), &[w], &[], &spans(&[("a", -2 * H, -H)]));
    assert_eq!(c.returns, Vec::new());
    assert!(c.points.iter().all(|p| near(p.p50, 25.0)));
}

#[test]
fn a_spread_makes_the_pessimistic_crossing_the_earlier_one() {
    let shape = Shape {
        peak: Size::Fitted(Fit::prior(18.0, 30.0, 10.0)),
        ..disk(0.0, None)
    };
    let c = plan(
        &machine(40.0),
        &[work("a", Some(shape))],
        &[],
        &spans(&[("a", 0, 4 * H)]),
    );
    // The median ends at 22; one pass in ten needs 30 and ends under 20.
    assert_eq!(c.crossing.likely, None);
    let early = c.crossing.early.unwrap();
    assert!(early > T0 + 2 * H && early < T0 + 4 * H, "{}", early - T0);
}

#[test]
fn a_node_without_a_prior_is_named_or_takes_its_leases_promise() {
    let m = machine(40.0);
    let s = spans(&[("new", 0, H)]);
    let c = plan(&m, &[work("new", None)], &[], &s);
    assert_eq!(c.not_counted, ["new"]);
    assert_eq!(c.crossing, Crossing::default());

    let lease = Hold {
        id: "room-new".into(),
        on: "host-a".into(),
        node: Some("new".into()),
        used: 1.0,
        still: 24.0,
        ends: Some(T0 + 2 * H),
    };
    let c = plan(&m, &[work("new", None)], std::slice::from_ref(&lease), &s);
    assert_eq!(c.not_counted, Vec::<String>::new());
    assert_eq!(c.crossing.early, Some(T0 + 5 * M));
    assert!(near(c.at(T0 + 3 * H).unwrap().p50, 41.0));

    // With a shape, the lease is not counted a second time.
    let c = plan(&m, &[work("new", Some(disk(5.0, None)))], &[lease], &s);
    assert!(near(c.at(T0 + 3 * H).unwrap().p50, 35.0));
    assert_eq!(c.returns, Vec::new());
}

#[test]
fn work_on_another_machine_is_not_in_the_sum() {
    let mut w = work("a", Some(disk(30.0, None)));
    w.on = "host-b".into();
    let c = plan(&machine(40.0), &[w], &[], &spans(&[("a", 0, H)]));
    assert!(c.points.iter().all(|p| near(p.p50, 40.0)));
}

fn reading(at: i64, free: f64, used: &[(&str, Option<f64>)]) -> Reading {
    Reading {
        at,
        free,
        used: used.iter().map(|&(k, v)| (k.to_owned(), v)).collect(),
    }
}

#[test]
fn growth_no_node_explains_is_its_own_line_and_is_planned_for() {
    let before = reading(T0 - H, 50.0, &[("a", Some(2.0))]);
    let after = reading(T0, 40.0, &[("a", Some(4.0))]);
    let g = growth(&before, &after);
    assert!(near(g.owned["a"], 2.0));
    assert!(near(g.other, 8.0));
    assert_eq!(g.unread, Vec::<String>::new());

    let mut m = machine(40.0);
    m.other = Other {
        per_hour: g.other,
        lasted: H as f64,
    };
    let c = plan(&m, &[], &[], &BTreeMap::new());
    // 20 to lose at 8 an hour is 2.5 hours. Growth of one hour has an even
    // chance to last one more, so only the pessimistic curve gets there.
    assert_eq!(c.crossing.likely, None);
    let early = c.crossing.early.unwrap();
    assert!((T0 + 150 * M..=T0 + 160 * M).contains(&early));
}

#[test]
fn an_owner_that_was_not_read_is_named() {
    let g = growth(
        &reading(T0 - H, 50.0, &[("a", Some(2.0)), ("gone", Some(3.0))]),
        &reading(T0, 47.0, &[("a", None)]),
    );
    assert_eq!(g.unread, ["a"]);
    assert!(near(g.owned["gone"], -3.0));
    assert!(near(g.other, 6.0));
}

/// A curve that stays at `free`, and one look a minute at `seen`.
fn looks(free: f64, seen: &[f64]) -> Vec<Look> {
    let c = plan(&machine(free), &[], &[], &BTreeMap::new());
    let mut w = Watch::default();
    let mut samples = Vec::new();
    seen.iter()
        .zip(0i64..)
        .map(|(&free, i)| {
            let at = T0 + i * M;
            samples.push(Sample { at, free });
            w.look(&c, &samples, at, &Rule::default())
        })
        .collect()
}

#[test]
fn a_deviation_that_returns_within_the_hysteresis_raises_nothing() {
    let l = looks(60.0, &[60.0, 57.0, 57.0, 60.0, 57.0, 57.0, 59.5, 60.0]);
    assert!(l.iter().all(|x| *x == Look::Quiet), "{l:?}");
}

#[test]
fn a_level_under_the_plan_raises_once_and_ends_after_ten_good_readings() {
    let mut seen = vec![57.0; 5];
    seen.push(59.5); // between the plan and the margin: ends nothing
    seen.extend([60.0; 10]);
    let l = looks(60.0, &seen);
    assert_eq!(l[..2], [Look::Quiet; 2]);
    assert_eq!(l[2], Look::Raised(Off::Level { short: 3.0 }));
    assert!(l[3..15].iter().all(|x| *x == Look::Still), "{l:?}");
    assert_eq!(l[15], Look::Ended);
}

#[test]
fn a_leak_is_caught_by_its_slope_while_the_level_still_looks_right() {
    // The plan loses 4 in half an hour, 12 in one pass of ten. Measured is
    // 0.3 a minute, above the pessimistic plan all the while.
    let shape = Shape {
        peak: Size::Fitted(Fit::prior(4.0, 12.0, 10.0)),
        ..disk(0.0, None)
    };
    let c = plan(
        &machine(45.0),
        &[work("a", Some(shape))],
        &[],
        &spans(&[("a", 0, 30 * M)]),
    );
    let mut w = Watch::default();
    let mut samples = Vec::new();
    for i in 0..=12i64 {
        let at = T0 + i * M;
        let free = 45.0 - 0.3 * i as f64;
        assert!(free > c.at(at).unwrap().p10 - 1e-9);
        samples.push(Sample { at, free });
        let look = w.look(&c, &samples, at, &Rule::default());
        if i < 12 {
            // Ten minutes of readings first, then three in a row.
            assert_eq!(look, Look::Quiet, "minute {i}");
        } else {
            let Look::Raised(Off::Slope { floor_at }) = look else {
                panic!("{look:?}");
            };
            // About 0.17 a minute beyond the plan, with 21 left.
            assert!(
                (T0 + 115 * M..=T0 + 140 * M).contains(&floor_at),
                "{}",
                floor_at - T0
            );
        }
    }
}

#[test]
fn a_planned_rise_is_not_a_deviation() {
    // 15 GiB in 30 minutes, as planned, then flat.
    let c = plan(
        &machine(40.0),
        &[work("a", Some(disk(15.0, None)))],
        &[],
        &spans(&[("a", 0, 30 * M)]),
    );
    let mut w = Watch::default();
    let mut samples = Vec::new();
    for i in 0..60i64 {
        let at = T0 + i * M;
        samples.push(Sample {
            at,
            free: 40.0 - 0.5 * i.min(30) as f64,
        });
        assert_eq!(w.look(&c, &samples, at, &Rule::default()), Look::Quiet);
    }
}

#[test]
fn an_old_reading_is_blind_and_a_repeated_one_counts_once() {
    let c = plan(&machine(60.0), &[], &[], &BTreeMap::new());
    let rule = Rule::default();
    let mut w = Watch::default();
    let s = [Sample { at: T0, free: 50.0 }];
    assert_eq!(w.look(&c, &[], T0, &rule), Look::Blind);
    assert_eq!(w.look(&c, &s, T0 + 11 * M, &rule), Look::Blind);
    for _ in 0..5 {
        assert_eq!(w.look(&c, &s, T0, &rule), Look::Quiet);
    }
}

#[test]
fn a_ready_node_that_nobody_measured_plans_its_whole_peak() {
    // Ready for an hour, an hour of work left: nothing says it has begun.
    for rise in [1.0, 0.4, 0.0] {
        let shape = Shape {
            rise,
            ..disk(10.0, None)
        };
        for used in [None, Some(0.0)] {
            let w = Work {
                used,
                ..work("a", Some(shape.clone()))
            };
            let c = plan(&machine(40.0), &[w], &[], &spans(&[("a", -H, H)]));
            assert!(near(c.points[0].p50, 40.0), "{rise} {used:?}");
            let end = c.at(T0 + H).unwrap().p50;
            assert!(near(end, 30.0), "{rise} {used:?}: {end}");
        }
    }
}

#[test]
fn a_reading_ahead_of_the_clock_is_refused_and_does_not_silence_the_watch() {
    let c = plan(&machine(60.0), &[], &[], &BTreeMap::new());
    let rule = Rule::default();
    let mut w = Watch::default();
    let ahead = Sample {
        at: T0 + 10 * H,
        free: 60.0,
    };
    assert_eq!(w.look(&c, &[ahead], T0, &rule), Look::Blind);
    let mut raised = false;
    for i in 1..=4 {
        let at = T0 + i * M;
        let s = Sample { at, free: 30.0 };
        // Also when it stands behind the good reading in the list.
        raised |= matches!(w.look(&c, &[s, ahead], at, &rule), Look::Raised(_));
    }
    assert!(raised);
    // A few seconds between two clocks are no fault.
    let near = Sample {
        at: T0 + 5 * M + 20,
        free: 30.0,
    };
    assert_eq!(w.look(&c, &[near], T0 + 5 * M, &rule), Look::Still);
}
