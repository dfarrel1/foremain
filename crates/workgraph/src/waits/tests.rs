use super::config::Config;
use super::record::{Change, Doubt, Record, Span, keep, longest_per_day};
use super::tell::{Deliver, Moment, News, To, tell};
use super::*;
use std::collections::BTreeMap;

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
        at: Some(NOW - ago),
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
    let w = one(&lanes(vec![lane("a", dead("job build-1 ended"), 0)]));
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

/// A sender that keeps what it was given.
#[derive(Default)]
struct Spy {
    said: Vec<(To, Moment, String)>,
    broken: bool,
    /// The record cannot be saved.
    full: bool,
    saved: Vec<Record>,
}

impl Deliver for Spy {
    fn save(&mut self, record: &Record) -> Result<(), String> {
        if self.full {
            return Err("no space".into());
        }
        self.saved.push(record.clone());
        Ok(())
    }

    fn tell(&mut self, to: &To, news: &[News]) -> Result<(), String> {
        if self.broken {
            return Err("no way there".into());
        }
        self.said
            .extend(news.iter().map(|n| (to.clone(), n.moment, n.who.clone())));
        Ok(())
    }
}

/// One pass over `s` at `now`, and what it told.
fn round(r: &mut Record, s: &States, now: i64) -> Vec<(To, Moment, String)> {
    let mut spy = Spy::default();
    let mut w = waits(s, now);
    r.pass(&mut w, &all(), &Doubt::new(), now);
    let idle = s.lanes.iter().filter(|l| l.doing != Doing::Busy);
    let idle = idle.map(|l| l.id.clone()).collect();
    assert_eq!(tell(r, &w, &idle, &mut spy), Vec::<String>::new());
    spy.said
}

#[test]
fn a_wait_is_told_at_its_limit_at_its_double_and_at_its_end_and_never_between() {
    let mut r = Record::default();
    let still = lanes(vec![lane("a", Doing::Ended, 0)]);
    let a = |m| vec![(To::Lead, m, "a".to_owned())];
    assert_eq!(round(&mut r, &still, NOW + 179), []);
    assert_eq!(round(&mut r, &still, NOW + 180), a(Moment::Limit));
    assert_eq!(round(&mut r, &still, NOW + 359), []);
    assert_eq!(round(&mut r, &still, NOW + 360), a(Moment::Doubled));
    assert_eq!(round(&mut r, &still, NOW + 9000), []);
    let busy = lanes(vec![lane("a", Doing::Busy, 0)]);
    assert_eq!(round(&mut r, &busy, NOW + 9060), a(Moment::Ended));
    assert_eq!(round(&mut r, &busy, NOW + 9120), []);
}

#[test]
fn a_wait_that_ends_within_its_limit_is_never_told() {
    let mut r = Record::default();
    round(&mut r, &lanes(vec![lane("a", Doing::Ended, 0)]), NOW + 60);
    assert_eq!(round(&mut r, &States::default(), NOW + 120), []);
    assert_eq!(r.ending, []);
}

#[test]
fn a_session_hears_that_its_usage_limit_is_over_and_the_lead_when_it_is_gone() {
    let limit = lanes(vec![lane("a", Doing::Limit("week".into()), 0)]);
    let mut r = Record::default();
    round(&mut r, &limit, NOW + 60);
    let mut idle = lanes(vec![lane("a", Doing::Ended, 0)]);
    idle.lanes[0].holds = false;
    assert_eq!(
        round(&mut r, &idle, NOW + 120),
        [(To::Session("id-a".into()), Moment::Ended, "a".into())]
    );
    let mut r = Record::default();
    round(&mut r, &limit, NOW + 700);
    assert_eq!(
        round(&mut r, &States::default(), NOW + 800),
        [(To::Lead, Moment::Ended, "a".into())]
    );
}

#[test]
fn a_disk_is_told_to_its_keeper_and_trembling_about_the_floor_is_one_wait() {
    let disk = |free| States {
        disks: vec![Disk {
            machine: "host-a".into(),
            free,
            floor: 20,
        }],
        ..States::default()
    };
    let to = |m| vec![(To::Keeper("host-a".into()), m, "disk".to_owned())];
    let mut r = Record::default();
    assert_eq!(round(&mut r, &disk(19), NOW), to(Moment::Limit));
    assert_eq!(round(&mut r, &disk(20), NOW + 180), []);
    assert_eq!(round(&mut r, &disk(19), NOW + 360), []);
    assert_eq!(round(&mut r, &disk(19), NOW + 600), to(Moment::Doubled));
    assert_eq!(round(&mut r, &disk(20), NOW + 700), []);
    assert_eq!(round(&mut r, &disk(20), NOW + 1300), to(Moment::Ended));
}

#[test]
fn what_could_not_be_told_is_tried_again() {
    let mut r = Record::default();
    let s = lanes(vec![lane("a", dead("job b ended 1m ago"), 0)]);
    let mut w = waits(&s, NOW);
    r.pass(&mut w, &all(), &Doubt::new(), NOW);
    let mut spy = Spy {
        broken: true,
        ..Spy::default()
    };
    assert_eq!(tell(&mut r, &w, &BTreeSet::new(), &mut spy).len(), 1);
    assert_eq!(r.told_all, 0);
    spy.broken = false;
    tell(&mut r, &w, &BTreeSet::new(), &mut spy);
    assert_eq!(r.told_all, NOW);
    tell(&mut r, &w, &BTreeSet::new(), &mut spy);
    let to = To::Session("id-a".into());
    assert_eq!(spy.said, [(to, Moment::Limit, "a".into())]);
}

#[test]
fn telling_needs_a_lead_and_addresses_the_bus_knows() {
    let mut c = Config::default();
    assert_eq!(c.check(), Ok(()));
    c.tell = true;
    assert!(c.check().unwrap_err().contains("waits.lead"));
    c.lead = Some("track:lead".into());
    assert!(c.check().unwrap_err().contains("waits.keeper"));
    c.keeper = true;
    assert_eq!(c.check(), Ok(()));
    c.keepers.insert("host-b".into(), "somebody".into());
    assert!(c.check().unwrap_err().contains("waits.keepers.host-b"));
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
    let unread = Doubt::from([(Kind::Floor, "host-a".to_owned())]);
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
        by: None,
        cause: None,
        told: None,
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

#[test]
fn two_sources_of_one_name_are_refused() {
    let c: Config = serde_json::from_str(
        r#"{"looks":[{"name":"x","folder":"a","looked":"b"}],
            "queues":[{"name":"x","list":"c","results":"d"}]}"#,
    )
    .unwrap();
    assert!(c.check().unwrap_err().contains("two sources"));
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
    r.pass(&mut waits(&s, NOW), &all(), &Doubt::new(), NOW);
    let text = serde_json::to_string(&r).unwrap();
    let mut r: Record = serde_json::from_str(&text).unwrap();
    let mut later = waits(&s, NOW + 700);
    let c = r.pass(&mut later, &all(), &Doubt::new(), NOW + 700);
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
    r.pass(&mut waits(&s, NOW), &all(), &Doubt::new(), NOW);
    let c = r.pass(&mut waits(&s, NOW + 60), &all(), &Doubt::new(), NOW + 60);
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
        let c = r.pass(&mut w, &all(), &Doubt::new(), now);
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
    r.pass(&mut w, &all(), &Doubt::new(), NOW);
    let none = BTreeSet::new();
    assert_eq!(
        r.pass(&mut [], &none, &Doubt::new(), NOW + RECENT_SECS)
            .ended,
        []
    );
    let c = r.pass(&mut [], &none, &Doubt::new(), NOW + RECENT_SECS + 1);
    assert_eq!(c.ended[0].to, Some(NOW));
}

#[test]
fn nothing_is_told_before_the_record_says_so() {
    let s = lanes(vec![lane("a", Doing::Ended, 200)]);
    let mut r = Record::default();
    let mut w = waits(&s, NOW);
    r.pass(&mut w, &all(), &Doubt::new(), NOW);
    let mut spy = Spy {
        full: true,
        ..Spy::default()
    };
    for _ in 0..3 {
        let failed = tell(&mut r, &w, &BTreeSet::new(), &mut spy);
        assert!(failed[0].contains("no space"), "{failed:?}");
    }
    assert_eq!(spy.said, []);
    assert_eq!(r.open[&w[0].key].told, None);

    spy.full = false;
    tell(&mut r, &w, &BTreeSet::new(), &mut spy);
    assert_eq!(spy.said.len(), 1);
    // A pass cut short after the message finds it told.
    assert_eq!(spy.saved[0].open[&w[0].key].told, Some(Moment::Limit));
}

/// Dead with `why`; what was waited for is always job b.
fn dead(why: &str) -> Doing {
    Doing::Dead {
        why: why.into(),
        what: "job b".into(),
    }
}

#[test]
fn one_dead_cause_is_told_three_times_at_most_however_the_session_moves() {
    let mut r = Record::default();
    let mut said = Vec::new();
    // Each message wakes the session: it works, then stands again.
    for i in 0..40 {
        let now = NOW + i * 1200;
        let why = format!("job b ended {i}m ago");
        let mut l = lane("a", dead(&why), 0);
        l.since = now - 5;
        said.extend(round(&mut r, &lanes(vec![l.clone()]), now));
        l.since = now + 300;
        said.extend(round(&mut r, &lanes(vec![l.clone()]), now + 600));
        if i % 2 == 0 {
            l.doing = Doing::Busy;
            said.extend(round(&mut r, &lanes(vec![l]), now + 900));
        }
    }
    assert_eq!(said.len(), 3, "{said:?}");
    // Another cause is another wait.
    let mut l = lane("a", dead("job c ended"), 0);
    l.doing = Doing::Dead {
        why: "job c ended".into(),
        what: "job c".into(),
    };
    let now = NOW + 50_000;
    l.since = now;
    assert_eq!(round(&mut r, &lanes(vec![l]), now).len(), 1);
}

#[test]
fn a_dead_wait_keeps_its_start_while_its_cause_is_the_same() {
    let mut r = Record::default();
    let mut l = lane("a", dead("job b ended 1m ago"), 0);
    let mut w = waits(&lanes(vec![l.clone()]), NOW);
    r.pass(&mut w, &all(), &Doubt::new(), NOW);
    l.since = NOW + 500;
    let mut w = waits(&lanes(vec![l]), NOW + 600);
    let c = r.pass(&mut w, &all(), &Doubt::new(), NOW + 600);
    assert_eq!((c.ended, w[0].age), (vec![], Some(600)));
}

#[test]
fn a_kind_in_doubt_keeps_its_waits_open_and_the_others_end() {
    let mut s = lanes(vec![lane("a", Doing::Ended, 500)]);
    s.disks = vec![Disk {
        machine: "host-a".into(),
        free: 1,
        floor: 20,
    }];
    let mut r = Record::default();
    r.pass(&mut waits(&s, NOW), &all(), &Doubt::new(), NOW);
    let doubt = Doubt::from([(Kind::Floor, "host-a".to_owned())]);
    let c = r.pass(&mut [], &all(), &doubt, NOW + 60);
    let ended: Vec<Kind> = c.ended.iter().map(|s| s.kind).collect();
    assert_eq!(ended, [Kind::Turn]);
    assert_eq!(r.open["floor:host-a/disk"].from, NOW);
    let c = r.pass(&mut [], &all(), &Doubt::new(), NOW + 120);
    assert_eq!(c.ended[0].kind, Kind::Floor);
}

#[test]
fn an_open_wait_does_not_end_because_it_is_a_day_old() {
    let mut s = lanes(vec![lane("a", Doing::Ended, 600)]);
    let mut r = Record::default();
    r.pass(&mut waits(&s, NOW), &all(), &Doubt::new(), NOW);
    let later = NOW + RECENT_SECS + 60;
    s.waiting = r.waiting();
    let c = r.pass(&mut waits(&s, later), &all(), &Doubt::new(), later);
    assert_eq!(c, Change::default());
    assert_eq!(r.open.len(), 1);
    // It ends when the session works again.
    s.lanes[0].doing = Doing::Busy;
    let c = r.pass(&mut waits(&s, later), &all(), &Doubt::new(), later);
    assert_eq!(c.ended.len(), 1);
}
