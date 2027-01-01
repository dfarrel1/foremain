// Times and counts here are small whole numbers.
#![allow(clippy::cast_precision_loss, clippy::cast_possible_wrap)]

use super::*;
use crate::resources::measured::{By, Measure};

const T0: i64 = 1_800_000_000;
const M: i64 = 60;
const H: i64 = 3600;
const DAY: i64 = 86_400;

fn graph() -> WorkGraph {
    WorkGraph::parse(
        "
schema_version: 1
program: site
kinds:
  build:
    prior: {median: 40m, p90: 90m, weight: 4}
    takes:
      disk: {median: 9, p90: 14, rise: 0.8, cleanup: {median: 10m, p90: 1h}}
  new: {prior: {median: 1h, p90: 2h}}
nodes:
  - {id: a, owner: unassigned, kind: build}
  - {id: b, owner: unassigned, kind: build}
  - {id: c, owner: unassigned, kind: new}
  - {id: d, owner: unassigned}
",
    )
    .unwrap()
}

/// One reading every ten minutes: `during` the run, then `after` it.
fn day(node: &str, r: Resource, during: &[Option<f64>], after: &[Option<f64>]) -> Vec<Measure> {
    let end = T0 + 10 * M * during.len() as i64;
    during
        .iter()
        .chain(after)
        .zip(0..)
        .map(|(&amount, i)| {
            let at = T0 + 10 * M * i;
            Measure {
                of: format!("dir-{node}"),
                by: By::Lease,
                node: Some(format!("site/{node}")),
                resource: r,
                amount,
                at,
                after_end: (at >= end).then_some(at - end),
            }
        })
        .collect()
}

fn some(v: &[f64]) -> Vec<Option<f64>> {
    v.iter().copied().map(Some).collect()
}

fn none() -> BTreeMap<String, String> {
    BTreeMap::new()
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

#[test]
fn a_run_gives_its_peak_rise_stays_and_cleanup() {
    for r in Resource::ALL {
        let rows = day(
            "a",
            r,
            &some(&[0.0, 2.0, 4.0, 6.0, 8.0, 8.0, 8.0, 8.0]),
            &some(&[4.0, 4.0, 4.0, 1.0, 1.0]),
        );
        let got = runs(&graph(), &Measured::new(&rows), &none());
        assert_eq!(got.left_out, BTreeMap::new());
        let [run] = got.runs.as_slice() else {
            panic!("{got:?}")
        };
        assert_eq!((run.kind.as_str(), run.node.as_str()), ("build", "site/a"));
        assert_eq!((run.resource, run.ended), (r, T0 + 80 * M));
        assert!(near(run.peak, 8.0) && near(run.rise, 0.5) && near(run.stays, 0.5));
        let c = run.cleanup.unwrap();
        assert!(near(c.after, 1800.0) && near(c.leaves, 0.25), "{c:?}");
    }
}

#[test]
fn a_failed_thin_or_open_run_is_named_and_teaches_nothing() {
    let five = some(&[1.0, 2.0, 3.0, 4.0, 5.0]);
    let mut failed = five.clone();
    failed[2] = None;
    let mut late = day("a", Resource::Disk, &five, &some(&[5.0]));
    late[5].at += 3 * H;
    late[5].after_end = Some(3 * H);
    for (name, rows, why) in [
        (
            "no end",
            day("a", Resource::Disk, &five, &[]),
            LeftOut::Running,
        ),
        (
            "a failed reading",
            day("a", Resource::Disk, &failed, &some(&[5.0])),
            LeftOut::Failed,
        ),
        (
            "a failed reading after the end",
            day("a", Resource::Disk, &five, &[Some(5.0), None]),
            LeftOut::Failed,
        ),
        (
            "four readings",
            day("a", Resource::Disk, &five[..4], &some(&[5.0])),
            LeftOut::Thin,
        ),
        ("its end read hours later", late, LeftOut::Thin),
        (
            "nothing held",
            day("a", Resource::Disk, &some(&[0.0; 5]), &some(&[0.0])),
            LeftOut::Nothing,
        ),
        (
            "no kind",
            day("d", Resource::Disk, &five, &some(&[5.0])),
            LeftOut::NoKind,
        ),
    ] {
        let g = graph();
        let got = runs(&g, &Measured::new(&rows), &none());
        assert_eq!(got.runs, Vec::new(), "{name}");
        assert_eq!(got.left_out.values().collect::<Vec<_>>(), [&why], "{name}");
        assert_eq!(
            learn(&g, &got.runs, &none(), T0),
            learn(&g, &[], &none(), T0)
        );
    }
}

#[test]
fn the_same_recorded_day_gives_the_same_priors_on_every_run() {
    let g = graph();
    let mut rows = Vec::new();
    for (node, top) in [("a", 20.0), ("b", 24.0), ("c", 3.0)] {
        for r in [Resource::Disk, Resource::Memory] {
            let during: Vec<Option<f64>> =
                (1..=6).map(|i| Some(top * f64::from(i) / 6.0)).collect();
            rows.extend(day(node, r, &during, &some(&[top, top, 0.0])));
        }
    }
    let tools = BTreeMap::from([("build".to_owned(), "1.2".to_owned())]);
    let learned = |rows: &[Measure]| {
        let mut r = runs(&g, &Measured::new(rows), &tools).runs;
        assert_eq!(r.len(), 6);
        let first = learn(&g, &r, &tools, T0 + DAY);
        r.reverse();
        assert_eq!(learn(&g, &r, &tools, T0 + DAY), first);
        first
    };
    let first = learned(&rows);
    assert_eq!(learned(&rows), first);
    rows.reverse();
    assert_eq!(learned(&rows), first);

    // And it has learned: the stated median of 9 moves towards 20 and 24.
    let disk = first.get("build", Resource::Disk).unwrap();
    assert_eq!(disk.runs, 2);
    let median = disk.peak.unwrap().quantile(0.5);
    assert!(median > 9.0 && median < 20.0, "{median}");
}

fn run(i: i64, peak: f64, cleanup: Option<(f64, f64)>) -> Run {
    Run {
        kind: "build".into(),
        node: format!("site/n{i}"),
        resource: Resource::Disk,
        ended: T0 + i,
        tool: Some("1.0".into()),
        peak,
        rise: 0.5,
        stays: 1.0,
        cleanup: cleanup.map(|(after, leaves)| Cleaned { after, leaves }),
    }
}

#[test]
fn a_kind_without_a_prior_takes_its_first_run_as_one() {
    let g = graph();
    assert_eq!(learn(&g, &[], &none(), T0).get("new", Resource::Disk), None);
    let first = Run {
        kind: "new".into(),
        ..run(0, 0.5, Some((600.0, 0.0)))
    };
    let p = learn(&g, std::slice::from_ref(&first), &none(), T0);
    let k = p.get("new", Resource::Disk).unwrap();
    let peak = k.peak.unwrap();
    assert!((peak.quantile(0.5) - 0.5).abs() < 1e-6, "{peak:?}");
    assert!(near(peak.kappa, 1.0));
    assert!((k.after.unwrap().quantile(0.5) - 600.0).abs() < 1e-3);
    // The next one is laid on it.
    let second = Run {
        node: "site/x".into(),
        ended: T0 + 1,
        peak: 2.0,
        ..first.clone()
    };
    let p = learn(&g, &[second, first], &none(), T0);
    let peak = p.get("new", Resource::Disk).unwrap().peak.unwrap();
    assert!(
        (peak.quantile(0.5) - 1.0).abs() < 1e-6,
        "the middle of 0.5 and 2"
    );
}

#[test]
fn a_run_weighs_less_with_age_and_after_a_new_tool() {
    let g = graph();
    let kappa = |days: i64, tool: &str| {
        let tools = BTreeMap::from([("build".to_owned(), tool.to_owned())]);
        let p = learn(&g, &[run(0, 20.0, None)], &tools, T0 + days * DAY);
        p.get("build", Resource::Disk).unwrap().peak.unwrap().kappa
    };
    // The stated prior counts as the kind's weight, 4.
    assert!(near(kappa(0, "1.0"), 5.0));
    assert!(near(kappa(30, "1.0"), 4.5));
    assert!(near(kappa(30, "2.0"), 4.125));
}

#[test]
fn the_shares_are_the_medians_of_the_last_twenty_runs() {
    let g = graph();
    let mut v: Vec<Run> = (0..40).map(|i| run(i, 10.0, Some((600.0, 0.0)))).collect();
    for r in &mut v[20..] {
        r.rise = 0.3;
        r.stays = 0.9;
        r.cleanup = Some(Cleaned {
            after: 600.0,
            leaves: 0.2,
        });
    }
    // One odd run moves no median.
    v[39].rise = 1.0;
    let p = learn(&g, &v, &none(), T0);
    let k = p.get("build", Resource::Disk).unwrap();
    assert_eq!(k.runs, 40);
    assert_eq!(
        (k.rise, k.stays, k.leaves),
        (Some(0.3), Some(0.9), Some(0.2))
    );
}

#[test]
fn a_cleanup_nobody_stated_is_planned_when_most_runs_had_one() {
    let g = graph();
    for (cleaned, of, planned) in [(1, 3, false), (2, 3, true), (0, 1, false)] {
        let v: Vec<Run> = (0..of)
            .map(|i| Run {
                kind: "new".into(),
                ..run(i, 5.0, (i < cleaned).then_some((600.0, 0.0)))
            })
            .collect();
        let p = learn(&g, &v, &none(), T0);
        let k = p.get("new", Resource::Disk).unwrap();
        assert_eq!(k.after.is_some(), planned, "{cleaned} of {of}");
    }
}

#[test]
fn a_run_recorded_again_after_its_cleanup_counts_once() {
    let g = graph();
    let v = [run(0, 20.0, None), run(0, 20.0, Some((900.0, 0.0)))];
    let p = learn(&g, &v, &none(), T0);
    let k = p.get("build", Resource::Disk).unwrap();
    assert_eq!(k.runs, 1);
    assert!(near(k.after.unwrap().kappa, 5.0), "its cleanup is learned");
}
