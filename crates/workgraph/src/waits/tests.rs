use super::record::{Change, Record, Span, keep, longest_per_day};
use super::*;

const NOW: i64 = 1_800_000_000;

fn lane(name: &str, doing: Doing, ago: i64) -> Lane {
    Lane {
        id: format!("id-{name}"),
        name: name.into(),
        machine: "host-a".into(),
        doing,
        since: NOW - ago,
        holds: true,
    }
}

fn node(id: &str, owner: Option<&str>, after: &[&str]) -> Node {
    Node {
        id: format!("site/{id}"),
        program: "site".into(),
        owner: owner.map(Into::into),
        after: after.iter().map(|a| format!("site/{a}")).collect(),
        free: false,
        since: None,
        deadline: None,
    }
}

fn film(ago: i64, looked: Option<i64>) -> Finished {
    Finished {
        name: "render-1".into(),
        source: "host-a".into(),
        at: NOW - ago,
        looked,
        by: None,
    }
}

fn one(s: &States) -> Wait {
    let w = waits(s, NOW);
    assert_eq!(w.len(), 1, "{w:?}");
    w.into_iter().next().unwrap()
}

fn lanes(l: Vec<Lane>) -> States {
    States {
        lanes: l,
        ..States::default()
    }
}

#[test]
fn a_lane_that_ended_its_turn_waits_for_the_lead_and_is_over_after_its_limit() {
    let w = one(&lanes(vec![lane("a", Doing::Ended, 179)]));
    assert_eq!((w.kind, w.age, w.overdue), (Kind::Turn, Some(179), None));
    assert_eq!(w.resolver, Resolver::Lead);
    assert!(!w.planned);
    let w = one(&lanes(vec![lane("a", Doing::Ended, 240)]));
    assert_eq!(w.overdue, Some(60));
}

#[test]
fn working_finished_and_long_left_sessions_wait_for_nothing() {
    let mut done = lane("done", Doing::Ended, 900);
    done.holds = false;
    let s = lanes(vec![
        lane("busy", Doing::Busy, 9000),
        done,
        lane("old", Doing::Ended, RECENT_SECS + 1),
    ]);
    assert_eq!(waits(&s, NOW), []);
}

#[test]
fn a_question_stays_however_old_it_is() {
    let w = one(&lanes(vec![lane(
        "a",
        Doing::Asks("which colour".into()),
        RECENT_SECS * 3,
    )]));
    assert_eq!((w.kind, w.resolver), (Kind::Answer, Resolver::Person));
}

#[test]
fn a_lane_whose_nodes_all_follow_others_waits_as_planned_until_the_deadline() {
    let mut s = lanes(vec![lane("a", Doing::Ended, 5000)]);
    let mut n = node("join", Some("a"), &["paint"]);
    n.deadline = Some(NOW + 60);
    s.nodes.push(n);
    let turn = |s: &States| {
        waits(s, NOW)
            .into_iter()
            .find(|w| w.kind == Kind::Turn)
            .unwrap()
    };
    let w = turn(&s);
    assert!(w.planned);
    assert_eq!((w.on.as_str(), w.overdue), ("site/paint", None));
    s.nodes[0].deadline = Some(NOW - 60);
    assert_eq!(turn(&s).overdue, Some(60));
    // One node it could work on: the wait is nobody's plan.
    s.nodes.push(node("other", Some("id-a"), &[]));
    let w = turn(&s);
    assert!(!w.planned);
    assert_eq!(w.overdue, Some(4820));
}

#[test]
fn following_something_alive_is_planned_and_something_gone_is_over_at_once() {
    let w = one(&lanes(vec![lane(
        "a",
        Doing::On("job build-1".into()),
        9000,
    )]));
    assert_eq!((w.planned, w.deadline, w.overdue), (true, None, None));
    let w = one(&lanes(vec![lane(
        "a",
        Doing::Dead("job build-1 ended".into()),
        0,
    )]));
    assert_eq!(w.overdue, Some(0));
    assert_eq!(w.resolver, Resolver::Session("id-a".into()));
}

#[test]
fn a_job_waits_for_room_and_a_disk_under_its_floor_is_over_from_the_first_reading() {
    let s = States {
        jobs: vec![Job {
            name: "build-1".into(),
            machine: "host-a".into(),
            since: NOW - 300,
            why: "queued".into(),
        }],
        disks: vec![
            Disk {
                machine: "host-a".into(),
                free: 19,
                floor: 20,
            },
            Disk {
                machine: "host-b".into(),
                free: 20,
                floor: 20,
            },
        ],
        ..States::default()
    };
    let w = waits(&s, NOW);
    assert_eq!(w.len(), 2, "{w:?}");
    assert_eq!((w[0].kind, w[0].overdue), (Kind::Room, Some(60)));
    assert_eq!((w[1].key.as_str(), w[1].age), ("floor:host-a/disk", None));
    assert_eq!(w[1].overdue, Some(0));
}

#[test]
fn a_result_waits_until_looked_at_and_again_when_it_is_made_anew() {
    let s = |looked| States {
        finished: vec![film(700, looked)],
        ..States::default()
    };
    assert_eq!(one(&s(None)).overdue, Some(100));
    assert_eq!(waits(&s(Some(NOW - 10)), NOW), []);
    assert_eq!(one(&s(Some(NOW - 701))).kind, Kind::Look);
}

#[test]
fn ready_work_without_a_lane_waits_and_dependent_work_is_planned() {
    let mut free = node("a", None, &[]);
    free.free = true;
    free.since = Some(NOW - 601);
    let s = States {
        nodes: vec![free, node("b", None, &["a"]), node("c", Some("x"), &[])],
        ..States::default()
    };
    let w = waits(&s, NOW);
    assert_eq!(w.len(), 2, "{w:?}");
    assert_eq!((w[0].kind, w[0].overdue), (Kind::Start, Some(1)));
    assert_eq!(
        (w[1].kind, w[1].planned, w[1].overdue),
        (Kind::Step, true, None)
    );
}

#[test]
fn a_clock_that_runs_ahead_gives_no_negative_age() {
    let w = one(&lanes(vec![lane("a", Doing::Ended, -50)]));
    assert_eq!((w.age, w.overdue), (Some(0), None));
}

fn over(kind: Doing, by: i64) -> Wait {
    let w = one(&lanes(vec![lane("a", kind, 0)]));
    Wait {
        overdue: Some(by),
        ..w
    }
}

#[test]
fn telling_goes_from_the_one_who_can_end_it_to_the_lead_to_the_page() {
    let dead = |by| step(&over(Doing::Dead("x".into()), by));
    assert_eq!(dead(0), Some(Told::Resolver));
    assert_eq!(dead(STEP_SECS), Some(Told::Lead));
    assert_eq!(dead(STEP_SECS * 2), Some(Told::Page));
    assert_eq!(dead(STEP_SECS * 99), Some(Told::Page));
    let turn = |by| step(&over(Doing::Ended, by));
    assert_eq!(
        (turn(0), turn(STEP_SECS)),
        (Some(Told::Lead), Some(Told::Page))
    );
    let ask = |by| step(&over(Doing::Asks("x".into()), by));
    assert_eq!(
        (ask(0), ask(1800)),
        (Some(Told::Resolver), Some(Told::Page))
    );
}

#[derive(Default)]
struct Spy {
    said: Vec<(Told, String)>,
    broken: bool,
}

impl Deliver for Spy {
    fn tell(&mut self, to: Told, w: &Wait) -> Result<(), String> {
        if self.broken {
            return Err("no way there".into());
        }
        self.said.push((to, w.key.clone()));
        Ok(())
    }
}

#[test]
fn each_is_told_once_a_failure_is_tried_again_and_an_ended_wait_is_forgotten() {
    let w = [over(Doing::Ended, 0)];
    let mut told = BTreeMap::new();
    let mut spy = Spy {
        broken: true,
        ..Spy::default()
    };
    assert_eq!(deliver(&w, &mut told, &mut spy).len(), 1);
    assert!(told.is_empty());
    spy.broken = false;
    assert_eq!(deliver(&w, &mut told, &mut spy), Vec::<String>::new());
    deliver(&w, &mut told, &mut spy);
    assert_eq!(spy.said, [(Told::Lead, "turn:host-a/id-a".to_owned())]);
    deliver(&[], &mut told, &mut spy);
    assert!(told.is_empty());
}

#[test]
fn the_record_dates_a_wait_and_ends_it_only_when_its_source_was_read() {
    let s = States {
        disks: vec![Disk {
            machine: "host-a".into(),
            free: 1,
            floor: 20,
        }],
        ..States::default()
    };
    let mut open = BTreeMap::new();
    let none = BTreeSet::new();
    assert_eq!(
        keep(&mut open, &mut waits(&s, NOW), &none, NOW),
        Change::default()
    );
    let mut later = waits(&s, NOW + 700);
    assert_eq!(
        keep(&mut open, &mut later, &none, NOW + 700),
        Change::default()
    );
    assert_eq!((later[0].age, later[0].overdue), (Some(700), Some(700)));
    let unread = BTreeSet::from(["host-a".to_owned()]);
    assert_eq!(
        keep(&mut open, &mut [], &unread, NOW + 800),
        Change::default()
    );
    assert_eq!(open.len(), 1);
    let ended = keep(&mut open, &mut [], &none, NOW + 900).ended;
    assert_eq!((ended[0].from, ended[0].to), (NOW, Some(NOW + 900)));
    assert!(open.is_empty());
}

#[test]
fn a_lane_that_worked_in_between_has_two_waits() {
    let mut open = BTreeMap::new();
    let none = BTreeSet::new();
    let mut first = waits(&lanes(vec![lane("a", Doing::Ended, 500)]), NOW);
    keep(&mut open, &mut first, &none, NOW);
    let mut second = waits(&lanes(vec![lane("a", Doing::Ended, 100)]), NOW);
    let ended = keep(&mut open, &mut second, &none, NOW).ended;
    assert_eq!((ended[0].from, ended[0].to), (NOW - 500, Some(NOW - 100)));
    assert_eq!(open["turn:host-a/id-a"].from, NOW - 100);
}

#[test]
fn the_longest_unplanned_wait_counts_on_each_day_it_lasted() {
    let day = NOW.div_euclid(86_400);
    let start = day * 86_400;
    let span = |key: &str, from, to, planned| Span {
        key: key.into(),
        who: key.into(),
        session: None,
        seen: start,
        deadline: None,
        forecast: None,
        kind: Kind::Turn,
        source: "host-a".into(),
        planned,
        from,
        to,
    };
    let spans = [
        span("night", start - 100, Some(start + 50), false),
        span("short", start - 90, Some(start - 60), false),
        span("open", start + 1000, None, false),
        span("planned", start - 9000, Some(start + 9000), true),
    ];
    let l = longest_per_day(&spans, start + 1100);
    assert_eq!(l[&(day - 1)], (100, "night".to_owned()));
    assert_eq!(l[&day], (150, "night".to_owned()));
    assert_eq!(l.len(), 2);
}

fn all() -> BTreeSet<String> {
    BTreeSet::from(["host-a".to_owned(), "site".to_owned()])
}

#[test]
fn a_restart_between_two_passes_loses_no_start() {
    let s = States {
        disks: vec![Disk {
            machine: "host-a".into(),
            free: 1,
            floor: 20,
        }],
        ..States::default()
    };
    let mut r = Record::default();
    r.pass(&mut waits(&s, NOW), &all(), NOW);
    let text = serde_json::to_string(&r).unwrap();
    let mut r: Record = serde_json::from_str(&text).unwrap();
    let mut later = waits(&s, NOW + 700);
    let c = r.pass(&mut later, &all(), NOW + 700);
    assert_eq!((later[0].age, c), (Some(700), Change::default()));
    assert_eq!(
        r.today().map(|l| (l.secs, l.who.as_str())),
        Some((700, "disk"))
    );
}

#[test]
fn two_sessions_of_one_name_are_two_waits_that_both_last() {
    let mut twin = lane("a", Doing::Ended, 100);
    twin.id = "other".into();
    let s = lanes(vec![lane("a", Doing::Ended, 500), twin]);
    let mut r = Record::default();
    r.pass(&mut waits(&s, NOW), &all(), NOW);
    let c = r.pass(&mut waits(&s, NOW + 60), &all(), NOW + 60);
    assert_eq!((c, r.open.len()), (Change::default(), 2));
}

#[test]
fn a_planned_deadline_stays_as_first_given_and_a_later_forecast_is_reported_once() {
    let at = |deadline| States {
        nodes: vec![Node {
            deadline: Some(deadline),
            ..node("b", None, &["a"])
        }],
        ..States::default()
    };
    let mut r = Record::default();
    let first = NOW + 1000;
    let mut go = |deadline, now| {
        let mut w = waits(&at(deadline), now);
        let c = r.pass(&mut w, &all(), now);
        assert_eq!(w[0].deadline, Some(first));
        (c.moved, w[0].overdue)
    };
    assert_eq!(go(first, NOW), (vec![], None));
    // A forecast trembles; that is no move.
    assert_eq!(go(first + STEP_SECS - 1, NOW + 60), (vec![], None));
    let (moved, _) = go(first + 5000, NOW + 120);
    assert_eq!(
        (moved[0].deadline, moved[0].from, moved[0].to),
        (first, first, first + 5000)
    );
    assert_eq!(go(first + 5000, NOW + 1200), (vec![], Some(200)));
}

#[test]
fn a_source_unread_for_a_day_ends_its_waits_when_they_were_last_seen() {
    let mut r = Record::default();
    let mut w = waits(&lanes(vec![lane("a", Doing::Ended, 500)]), NOW);
    r.pass(&mut w, &all(), NOW);
    let none = BTreeSet::new();
    assert_eq!(r.pass(&mut [], &none, NOW + RECENT_SECS).ended, []);
    let c = r.pass(&mut [], &none, NOW + RECENT_SECS + 1);
    assert_eq!(c.ended[0].to, Some(NOW));
}
