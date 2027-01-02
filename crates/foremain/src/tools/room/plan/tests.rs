use super::*;
use foremain_workgraph::resources::{Crossing, Point};

const NOW: i64 = 1_800_000_000;

fn curve(at: i64, p10: f64, early: Option<i64>) -> Curve {
    Curve {
        machine: "host-a".into(),
        floor: 20.0,
        points: (0..=288)
            .map(|i| Point {
                at: at + i * 300,
                p50: p10 + 5.0,
                p10,
            })
            .collect(),
        crossing: Crossing {
            likely: early,
            early,
        },
        returns: Vec::new(),
        not_counted: Vec::new(),
    }
}

fn lease(until: Until, phase: Phase) -> Lease {
    let mut l: Lease = serde_json::from_value(serde_json::json!({
        "schema": "room-lease.v1", "id": "build-1", "path": "/w/build-1", "device": 1, "inode": 2, "uid": 1000,
        "owner": {"kind": "session", "name": "s"}, "why": "w", "taken_at": NOW - 86_400,
        "gib": 10, "until": {"kind": "keep"}, "phase": "held", "node": "site/build"
    }))
    .unwrap();
    l.until = until;
    l.phase = phase;
    l
}

#[test]
fn a_lease_gives_the_curve_what_it_holds_what_it_may_still_take_and_its_end() {
    let w = Walked {
        gib: Some(4.0),
        at: NOW,
    };
    let h = hold(
        &lease(Until::Days { days: 3 }, Phase::Held),
        Some(&w),
        "host-a",
    );
    assert_eq!(
        (h.used, h.still, h.ends),
        (4.0, 6.0, Some(NOW + 2 * 86_400))
    );
    assert_eq!(h.node.as_deref(), Some("site/build"));
    // One whose removal has begun takes nothing more; one not read holds nothing known.
    let h = hold(&lease(Until::Keep, Phase::Ending), Some(&w), "host-a");
    assert_eq!((h.still, h.ends), (0.0, None));
    let h = hold(&lease(Until::Keep, Phase::Held), None, "host-a");
    assert_eq!((h.used, h.still), (0.0, 10.0));
}

#[test]
fn a_curve_stays_in_force_until_it_is_old_changes_or_a_deviation_is_raised() {
    let rule = Rule::of(Kind::Disk);
    let made = NOW - 600;
    let old = curve(made, 100.0, None);
    let on_plan: Vec<Sample> = (0..10)
        .map(|i| Sample {
            at: made + 60 * i,
            free: 101.0,
        })
        .collect();
    // On plan: the curve in force stays.
    let (look, new) = judge(Some(&old), &curve(NOW, 100.0, None), &on_plan, NOW, &rule);
    assert_eq!((look, new), (Look::Quiet, false));
    // None, or one an hour old: a new one.
    assert!(judge(None, &old, &on_plan, NOW, &rule).1);
    assert!(
        judge(
            Some(&curve(NOW - CURVE_SECS, 100.0, None)),
            &old,
            &on_plan,
            NOW,
            &rule
        )
        .1
    );
    // A new crossing: a new one; the same crossing a few minutes on: not.
    let crossing = curve(made, 100.0, Some(made + 3600));
    assert!(judge(Some(&old), &crossing, &on_plan, NOW, &rule).1);
    let later = curve(NOW, 100.0, Some(made + 3600 + 600));
    assert!(!judge(Some(&crossing), &later, &on_plan, NOW, &rule).1);
    let much_later = curve(NOW, 100.0, Some(made + 3600 + 1800));
    assert!(judge(Some(&crossing), &much_later, &on_plan, NOW, &rule).1);
    // Three readings in a row well under the 10th percentile raise it.
    let mut low = on_plan.clone();
    for s in low.iter_mut().skip(7) {
        s.free = 90.0;
    }
    let (look, new) = judge(Some(&old), &curve(NOW, 100.0, None), &low, NOW, &rule);
    assert!(matches!(look, Look::Raised(Off::Level { .. })), "{look:?}");
    assert!(new);
}

#[test]
fn a_raised_deviation_is_logged_with_the_crossing_of_the_new_curve() {
    let p = |look, new, early| Plan {
        resource: Kind::Disk,
        curve: curve(NOW, 100.0, early),
        look,
        new,
        free: Some(101.0),
        holds: Vec::new(),
        planned: Planned::default(),
        other: plan::Other::default(),
    };
    assert_eq!(log_lines(&p(Look::Quiet, false, None), NOW), []);
    let raised = log_lines(&p(Look::Raised(Off::Level { short: 3.0 }), true, None), NOW);
    assert!(
        matches!(raised[0], Logged::Deviation { early: None, .. }),
        "{raised:?}"
    );
    assert!(matches!(raised[1], Logged::Curve { .. }));
    // What is logged is read back.
    let text = serde_json::to_string(&raised[1]).unwrap();
    assert_eq!(serde_json::from_str::<Logged>(&text).unwrap(), raised[1]);
}

#[test]
fn the_line_of_a_machine_says_when_it_reaches_the_floor_and_what_comes_back() {
    let mut c = curve(NOW, 41.0, Some(NOW + 2 * 3600 + 5 * 60));
    c.crossing.likely = Some(NOW + 3 * 3600 + 10 * 60);
    c.returns.push(plan::Return {
        id: "site/build".into(),
        at: NOW + 80 * 60,
        amount: 9.0,
    });
    c.not_counted = vec!["site/docs".into(), "site/test".into()];
    let p = Plan {
        resource: Kind::Disk,
        curve: c,
        look: Look::Quiet,
        new: false,
        free: Some(41.2),
        holds: Vec::new(),
        planned: Planned::default(),
        other: plan::Other::default(),
    };
    assert_eq!(
        line("host-a", &p, NOW),
        "host-a  disk 41 GiB free, at the floor (20) in 3 h 10 min, as early as 2 h 05 min; \
         in 1 h 20 min the cleanup of site/build returns 9 GiB; 2 nodes not counted"
    );
    let quiet = Plan {
        curve: curve(NOW, 200.0, None),
        free: Some(212.0),
        ..p
    };
    assert_eq!(
        line("host-a", &quiet, NOW),
        "host-a  disk 212 GiB free, no crossing in 24 h"
    );
    let unread = Plan {
        free: None,
        ..quiet
    };
    assert_eq!(
        line("host-a", &unread, NOW),
        "host-a  disk not measured: its free room cannot be read"
    );
}

#[test]
fn readings_give_each_resource_its_free_room_and_what_each_lease_held() {
    let r = |at, disk: f64, held: f64| Read {
        at,
        disk: Some(disk),
        memory: Some(8.0),
        leases: [(
            "build-1".to_owned(),
            Walked {
                gib: Some(held),
                at,
            },
        )]
        .into(),
    };
    let reads = [r(NOW - 3600, 50.0, 1.0), r(NOW, 40.0, 6.0)];
    let disk = readings(&reads, Kind::Disk);
    assert_eq!(disk[1].used["build-1"], Some(6.0));
    // Of the 10 GiB lost, the lease took 5: the rest is other use, 5 an hour.
    let other = other_use(&disk);
    assert!((other.per_hour - 5.0).abs() < 1e-9, "{other:?}");
    assert!(readings(&reads, Kind::Memory)[0].used.is_empty());
}
