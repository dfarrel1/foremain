use super::*;
use crate::resources::resource;
use crate::resources::{Grid, Machine, curve};

const T0: i64 = 1_800_000_000;
const M: i64 = 60;
const H: i64 = 3600;
const D: Kind = Kind::Disk;

fn row(of: &str, by: By, node: Option<&str>, amount: impl Into<Option<f64>>, at: i64) -> Measure {
    Measure {
        of: of.into(),
        by,
        node: node.map(Into::into),
        resource: D,
        amount: amount.into(),
        at,
        after_end: None,
    }
}

fn used(rows: &[Measure], at: i64) -> BTreeMap<String, Option<f64>> {
    Measured::new(rows).reading(D, at, 50.0).used
}

fn is(v: &[(&str, Option<f64>)]) -> BTreeMap<String, Option<f64>> {
    v.iter().map(|&(k, a)| (k.to_owned(), a)).collect()
}

#[test]
fn use_goes_to_the_lease_then_the_job_then_the_lane() {
    use By::{Job, Lane, Lease};
    let (a, b, c) = (Some("p/a"), Some("p/b"), Some("p/c"));
    for (name, rows, owner) in [
        ("all three", vec![(Lane, c), (Job, b), (Lease, a)], "p/a"),
        ("job and lane", vec![(Lane, c), (Job, b)], "p/b"),
        ("lane only", vec![(Lane, c)], "p/c"),
        (
            "a lease without a node",
            vec![(Lease, None), (Job, b)],
            "p/b",
        ),
        (
            "nobody names a node",
            vec![(Lease, None), (Lane, None)],
            "dir",
        ),
    ] {
        for apart in [0, 20] {
            // Read together, or one after the other.
            let rows: Vec<Measure> = rows
                .iter()
                .zip(0..)
                .map(|(&(by, node), i)| row("dir", by, node, 4.0, T0 + i * apart))
                .collect();
            let m = Measured::new(&rows);
            assert_eq!(m.owner(D, "dir", T0 + M), Some(owner), "{name}");
            // The same thing named three times is held once.
            assert_eq!(used(&rows, T0 + M), is(&[(owner, Some(4.0))]), "{name}");
        }
    }
}

#[test]
fn a_node_holds_the_sum_of_its_things() {
    let rows = [
        row("tree", By::Lease, Some("p/a"), 4.0, T0),
        row("cache", By::Lease, Some("p/a"), 3.0, T0 + M),
        row("other", By::Lease, None, 2.0, T0),
    ];
    assert_eq!(
        used(&rows, T0 + M),
        is(&[("other", Some(2.0)), ("p/a", Some(7.0))])
    );
    // What is read later is not known yet.
    assert_eq!(used(&rows, T0)["p/a"], Some(4.0));
    assert_eq!(used(&rows, T0 - 1), is(&[]));
}

#[test]
fn a_folder_that_serves_the_next_node_moves_to_it() {
    let rows = [
        row("lane-1", By::Lease, Some("p/a"), 4.0, T0),
        row("lane-1", By::Lease, Some("p/b"), 5.0, T0 + M),
    ];
    assert_eq!(used(&rows, T0), is(&[("p/a", Some(4.0))]));
    assert_eq!(used(&rows, T0 + M), is(&[("p/b", Some(5.0))]));
}

#[test]
fn what_was_not_read_or_is_too_old_is_unread_and_what_is_gone_is_nothing() {
    let rows = [
        row("old", By::Job, Some("p/old"), 4.0, T0),
        row("gone", By::Job, Some("p/gone"), 4.0, T0 - M),
        row("gone", By::Job, Some("p/gone"), 0.0, T0),
        row("bad", By::Job, Some("p/bad"), 4.0, T0),
        row("bad", By::Job, Some("p/bad"), None, T0 + 30 * M),
        row("nan", By::Job, Some("p/nan"), f64::NAN, T0 + 30 * M),
    ];
    assert_eq!(
        used(&rows, T0 + 30 * M),
        is(&[
            ("p/bad", None),
            ("p/gone", Some(0.0)),
            ("p/nan", None),
            ("p/old", None),
        ])
    );
}

#[test]
fn the_order_of_the_list_changes_nothing() {
    let mut rows = vec![
        row("x", By::Lane, Some("p/b"), 1.0, T0),
        row("x", By::Lease, Some("p/a"), 4.0, T0),
        row("x", By::Job, None, None, T0),
        row("y", By::Job, Some("p/a"), 2.0, T0 - M),
    ];
    let first = Measured::new(&rows);
    assert_eq!(used(&rows, T0), is(&[("p/a", Some(6.0))]));
    rows.reverse();
    assert_eq!(Measured::new(&rows), first);
}

/// Free room every ten minutes, with one node that holds `own`.
#[allow(clippy::cast_possible_wrap)]
fn readings(r: Kind, free: &[f64], own: &[f64]) -> Vec<Reading> {
    let times = || (0..).map(|i| T0 - 10 * M * (free.len() as i64 - 1 - i));
    let rows: Vec<Measure> = own
        .iter()
        .zip(times())
        .map(|(&a, at)| Measure {
            resource: r,
            ..row("dir", By::Lease, Some("p/a"), a, at)
        })
        .collect();
    let m = Measured::new(&rows);
    free.iter()
        .zip(times())
        .map(|(&f, at)| m.reading(r, at, f))
        .collect()
}

#[test]
fn growth_nobody_owns_has_a_rate_and_an_age_for_every_resource() {
    for r in resource::IN_GRAPH {
        // The node takes 1 each time, and after two quiet readings someone
        // else takes 2 each time.
        let v = readings(
            r,
            &[50.0, 49.0, 48.0, 45.0, 42.0, 39.0],
            &[1.0, 2.0, 3.0, 4.0, 5.0, 6.0],
        );
        let o = other_use(&v);
        assert!((o.per_hour - 12.0).abs() < 1e-9, "{o:?}");
        assert!((o.lasted - 1800.0).abs() < 1e-9, "{o:?}");

        // It is planned on, and brings the machine to its floor.
        let machine = Machine {
            name: "host-a".into(),
            free: 39.0,
            floor: 36.0,
            other: o,
        };
        let c = curve(&machine, &[], &[], &BTreeMap::new(), T0, Grid::default());
        assert_eq!(c.crossing.likely, Some(T0 + 20 * M));
    }
}

#[test]
fn a_use_that_its_owner_explains_or_room_that_came_back_is_no_growth() {
    let own = readings(D, &[50.0, 45.0, 40.0], &[0.0, 5.0, 10.0]);
    assert_eq!(other_use(&own), Other::default());
    let back = readings(D, &[40.0, 45.0, 50.0], &[1.0; 3]);
    assert_eq!(other_use(&back), Other::default());
    assert_eq!(other_use(&[]), Other::default());
    assert_eq!(other_use(&own[..1]), Other::default());
}

#[test]
fn the_end_of_a_run_is_taken_from_its_rows() {
    let mut rows: Vec<Measure> = (0..3)
        .map(|i| row("dir", By::Lease, Some("p/a"), 2.0, T0 + i * M))
        .collect();
    let end = |rows: &[Measure]| Measured::new(rows).series(D, "p/a").unwrap().end;
    assert_eq!(end(&rows), None);
    rows[2].after_end = Some(30);
    assert_eq!(end(&rows), Some(T0 + 90));
    // Begun again.
    rows.push(row("dir", By::Lease, Some("p/a"), 2.0, T0 + H));
    assert_eq!(end(&rows), None);
    assert_eq!(Measured::new(&rows).series(D, "p/b"), None);
}
