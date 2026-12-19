use std::cell::RefCell;
use std::path::Path;

use foremain_workgraph::reconcile::{NodeStatus, Outcome};

use super::super::config::HoldMode;
use super::*;

const H: i64 = 3600;
const T0: i64 = 1_800_000_000;
const LOCK_A: &str = "app/a > lock:deploy";
const LOCK_B: &str = "app/b > lock:deploy";

struct Offline;

impl GhApi for Offline {
    fn call(&mut self, args: &[String]) -> Result<Option<String>, String> {
        Err(format!("offline: {}", args.join(" ")))
    }
}

/// Two nodes of one program that take the same lock; `a` may have a pull
/// request.
fn passes(pr: bool) -> Vec<(WorkGraph, Status)> {
    let g = WorkGraph::parse(
        r"
schema_version: 1
program: app
nodes:
  - {id: a, owner: 'session:one', uses: ['lock:deploy']}
  - {id: b, owner: 'session:two', uses: ['lock:deploy']}
",
    )
    .unwrap();
    let node = |id: &str, owner: &str| NodeStatus {
        id: id.into(),
        owner: owner.into(),
        outcome: Outcome::OnTrack,
        finish: T0 + 30 * H,
        ..NodeStatus::default()
    };
    let mut a = node("a", "session:one");
    if pr {
        a.pr = Some(foremain_workgraph::actual::PrFacts {
            pr: "acme/app#1".into(),
            state: "OPEN".into(),
            base: "main".into(),
            ..Default::default()
        });
    }
    let status = Status {
        at: T0,
        nodes: vec![a, node("b", "session:two")],
        ..Status::default()
    };
    vec![(g, status)]
}

/// A state folder after the program's pass: its `status.json`, and the
/// step's own folder, which `path` gives.
struct State {
    _root: tempfile::TempDir,
    dir: std::path::PathBuf,
}

impl State {
    fn new() -> State {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("coupling");
        for d in [&dir, &root.path().join("app")] {
            std::fs::create_dir_all(d).unwrap();
        }
        write_json(&root.path().join("app/status.json"), &passes(false)[0].1).unwrap();
        State { _root: root, dir }
    }

    fn path(&self) -> &Path {
        &self.dir
    }
}

fn msg(at: i64, from: &str, text: &str) -> Msg {
    Msg {
        at,
        from: vec![from.into()],
        to: Vec::new(),
        topic: "update".into(),
        text: text.into(),
    }
}

/// A bus whose offsets are message indexes; every read is recorded.
#[derive(Default)]
struct Bus {
    msgs: RefCell<Vec<Msg>>,
    down: RefCell<bool>,
    reads: RefCell<Vec<(Option<u64>, i64)>>,
}

impl Bus {
    fn read(&self, off: Option<u64>, since: i64) -> Result<Option<(Vec<Msg>, u64)>, String> {
        self.reads.borrow_mut().push((off, since));
        if *self.down.borrow() {
            return Err("bus: cannot open".into());
        }
        let msgs = self.msgs.borrow();
        let from = off.map_or_else(
            || {
                msgs.iter()
                    .position(|m| m.at >= since)
                    .unwrap_or(msgs.len())
            },
            |o| usize::try_from(o).unwrap(),
        );
        Ok(Some((msgs[from..].to_vec(), msgs.len() as u64)))
    }

    fn post(&self, m: Msg) {
        self.msgs.borrow_mut().push(m);
    }
}

fn run_with(
    dir: &Path,
    cfg: &Config,
    passes: &[(WorkGraph, Status)],
    bus: &Bus,
    limit: Duration,
    now: i64,
) -> Vec<String> {
    let reader = |off: Option<u64>, since: i64| bus.read(off, since);
    let mut api = Offline;
    let mut w = World {
        api: &mut api,
        budget: 10,
        limit,
        bus: &reader,
        sessions: Vec::new(),
        token: None,
        merge: &|_| {},
        every: 300,
        now,
    };
    step(dir, cfg, passes, &mut w).unwrap()
}

fn run(dir: &Path, cfg: &Config, bus: &Bus, now: i64) -> Vec<String> {
    run_with(dir, cfg, &passes(false), bus, TIME_LIMIT, now)
}

/// One block, decayed for at most a few hours (half-life 30 days).
fn once(blocks: f64) -> bool {
    (0.99..=1.0).contains(&blocks)
}

fn model(dir: &Path) -> Model {
    let t = std::fs::read_to_string(dir.join("model.json")).unwrap();
    serde_json::from_str(&t).unwrap()
}

fn edge<'m>(m: &'m Model, key: &str) -> &'m foremain_workgraph::observe::EdgeState {
    m.edges
        .get(key)
        .unwrap_or_else(|| panic!("no edge {key}: {:?}", m.edges.keys()))
}

#[test]
fn the_first_step_counts_nothing_already_there() {
    let t = State::new();
    let bus = Bus::default();
    bus.post(msg(T0 - 600, "one", "HOLD b lock:deploy"));
    run(t.path(), &Config::default(), &bus, T0);
    let m = model(t.path());
    assert_eq!(bus.reads.borrow()[0], (None, T0 + 1));
    assert!(
        m.edges
            .values()
            .all(|e| e.open.is_none() && e.counts.blocks == 0.0)
    );
    assert_eq!(m.readers.bus_next, Some(1));
}

#[test]
fn a_bus_hold_is_counted_once_and_its_offset_kept() {
    let t = State::new();
    let cfg = Config::default();
    let bus = Bus::default();
    run(t.path(), &cfg, &bus, T0);
    bus.post(msg(T0 + 600, "one", "HOLD b lock:deploy"));
    run(t.path(), &cfg, &bus, T0 + H);
    let m = model(t.path());
    let b = edge(&m, LOCK_B);
    assert_eq!(b.open.as_ref().map(|o| o.at), Some(T0 + 600));
    assert!(once(b.counts.blocks));
    // The other node waited on nothing and was watched for the hour.
    assert!(edge(&m, LOCK_A).counts.hours > 0.9);
    assert_eq!(m.readers.bus_next, Some(1));

    run(t.path(), &cfg, &bus, T0 + 2 * H);
    assert_eq!(bus.reads.borrow()[2], (Some(1), T0 + H + 1));
    assert!(once(edge(&model(t.path()), LOCK_B).counts.blocks));
}

#[test]
fn a_lost_model_is_rebuilt_and_its_messages_are_not_read_again() {
    let t = State::new();
    let cfg = Config::default();
    let bus = Bus::default();
    run(t.path(), &cfg, &bus, T0);
    bus.post(msg(T0 + 600, "one", "HOLD b lock:deploy"));
    bus.post(msg(T0 + 1200, "one", "GO b"));
    run(t.path(), &cfg, &bus, T0 + H);
    assert!(edge(&model(t.path()), LOCK_B).open.is_none());

    std::fs::remove_file(t.path().join("model.json")).unwrap();
    let lines = run(t.path(), &cfg, &bus, T0 + 2 * H);
    assert!(
        lines.iter().any(|l| l.starts_with("model rebuilt from")),
        "{lines:?}"
    );
    // Read again from after the last event, so the HOLD is not reopened.
    assert_eq!(bus.reads.borrow()[2], (None, T0 + 1201));
    assert!(edge(&model(t.path()), LOCK_B).open.is_none());
}

fn git(dir: &Path, at: i64, args: &[&str]) {
    let o = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.org"])
        .args([
            "-c",
            "commit.gpgsign=false",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_DATE", format!("@{at} +0000"))
        .env("GIT_COMMITTER_DATE", format!("@{at} +0000"))
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
}

#[test]
fn a_lock_history_in_a_local_repository_is_read_from_its_last_commit() {
    let t = State::new();
    let locks = t.path().join("locks");
    std::fs::create_dir(&locks).unwrap();
    git(&locks, T0, &["init", "-q"]);
    let commit = |at: i64, subject: &str| {
        git(
            &locks,
            at,
            &["commit", "-q", "--allow-empty", "-m", subject],
        );
    };
    commit(T0 - 600, "take deploy by one");
    let cfg = Config {
        locks: vec![LockSource {
            repo: locks.display().to_string(),
            branch: "main".into(),
            wait: r"^wait (?P<lock>\S+) by (?P<holder>\S+)$".into(),
            take: r"^take (?P<lock>\S+) by (?P<holder>\S+)$".into(),
        }],
        ..Config::default()
    };
    let dir = t.path().to_owned();
    let bus = Bus::default();
    run(&dir, &cfg, &bus, T0);
    assert!(model(&dir).edges.values().all(|e| e.counts.blocks == 0.0));

    commit(T0 + 600, "wait deploy by two");
    let lines = run(&dir, &cfg, &bus, T0 + H);
    assert!(lines.is_empty(), "{lines:?}");
    let m = model(&dir);
    assert_eq!(edge(&m, LOCK_B).open.as_ref().map(|o| o.at), Some(T0 + 600));
    assert_eq!(m.readers.locks.len(), 1);

    commit(T0 + 1800, "take deploy by two");
    run(&dir, &cfg, &bus, T0 + 2 * H);
    let m = model(&dir);
    assert!(edge(&m, LOCK_B).open.is_none());
    assert!(once(edge(&m, LOCK_B).counts.blocks));
}

#[test]
fn a_feed_skips_a_bad_line_and_leaves_a_partial_one_for_the_next_step() {
    let t = State::new();
    let feed = t.path().join("feed.jsonl");
    std::fs::write(&feed, "").unwrap();
    let cfg = Config {
        events: vec![feed.display().to_string()],
        ..Config::default()
    };
    let dir = t.path().to_owned();
    let bus = Bus::default();
    run(&dir, &cfg, &bus, T0);

    let start =
        r#"{"time":"2027-01-15T08:10:00Z","waiting":"b","substrate":"lock:deploy","mark":"start"}"#;
    let end =
        r#"{"time":"2027-01-15T08:30:00Z","waiting":"b","substrate":"lock:deploy","mark":"end"}"#;
    let (head, tail) = end.split_at(20);
    std::fs::write(&feed, format!("not json\n{start}\n{head}")).unwrap();
    let lines = run(&dir, &cfg, &bus, T0 + H);
    assert!(
        lines.iter().any(|l| l.contains("1 lines skipped")),
        "{lines:?}"
    );
    let m = model(&dir);
    assert_eq!(edge(&m, LOCK_B).open.as_ref().map(|o| o.at), Some(T0 + 600));
    let whole = format!("not json\n{start}\n").len() as u64;
    assert_eq!(m.readers.feeds[&feed.display().to_string()], whole);

    let mut f = std::fs::OpenOptions::new()
        .append(true)
        .open(&feed)
        .unwrap();
    std::io::Write::write_all(&mut f, format!("{tail}\n").as_bytes()).unwrap();
    let lines = run(&dir, &cfg, &bus, T0 + 2 * H);
    assert!(lines.is_empty(), "{lines:?}");
    assert!(edge(&model(&dir), LOCK_B).open.is_none());
}

#[test]
fn a_feed_line_that_is_not_utf8_is_skipped_and_the_next_one_read() {
    let t = State::new();
    let feed = t.path().join("feed.jsonl");
    std::fs::write(&feed, "").unwrap();
    let cfg = Config {
        events: vec![feed.display().to_string()],
        ..Config::default()
    };
    let bus = Bus::default();
    run(t.path(), &cfg, &bus, T0);
    let mut bytes = b"\xff\n".to_vec();
    bytes.extend(
        br#"{"time":"2027-01-15T08:10:00Z","waiting":"b","substrate":"lock:deploy","mark":"start"}"#,
    );
    bytes.push(b'\n');
    std::fs::write(&feed, &bytes).unwrap();
    let lines = run(t.path(), &cfg, &bus, T0 + H);
    assert!(
        lines
            .iter()
            .any(|l| l.contains("1 lines skipped, the first: not UTF-8")),
        "{lines:?}"
    );
    let m = model(t.path());
    assert!(edge(&m, LOCK_B).open.is_some());
    assert!(edge(&m, LOCK_A).counts.hours > 0.0);
    assert_eq!(
        m.readers.feeds[&feed.display().to_string()],
        bytes.len() as u64
    );
}

#[test]
fn a_feed_line_too_long_to_read_is_named_and_its_hours_not_counted() {
    let t = State::new();
    let feed = t.path().join("feed.jsonl");
    std::fs::write(&feed, "").unwrap();
    let cfg = Config {
        events: vec![feed.display().to_string()],
        ..Config::default()
    };
    let bus = Bus::default();
    run(t.path(), &cfg, &bus, T0);
    std::fs::write(&feed, vec![b'x'; usize::try_from(FEED_BYTES).unwrap() + 1]).unwrap();
    let lines = run(t.path(), &cfg, &bus, T0 + H);
    assert!(
        lines
            .iter()
            .any(|l| l.ends_with("the line at byte 0 is over 8 MiB")),
        "{lines:?}"
    );
    assert_eq!(edge(&model(t.path()), LOCK_A).counts.hours, 0.0);
}

#[test]
fn events_a_repeated_step_wrote_twice_are_taken_once() {
    let t = State::new();
    let block = |at, mark| Event::Block {
        at,
        edge: LOCK_B.into(),
        kind: SubKind::Lock,
        mark,
        source: "bus".into(),
        detail: String::new(),
    };
    let scored = |to| {
        Event::Scored(foremain_workgraph::observe::Score {
            key: LOCK_B.into(),
            kind: Some(SubKind::Lock),
            from: T0,
            to,
            observed: 1,
            interval: (0, 1),
            hours: 23.0,
            bits: 0.0,
        })
    };
    let day = 24 * H;
    let first = [
        block(T0 + H, Mark::Start),
        block(T0 + 2 * H, Mark::End),
        scored(T0 + day),
    ];
    let mut twice = first.to_vec();
    twice.extend(first[..2].iter().cloned());
    twice.push(scored(T0 + day + 60));
    append_jsonl(&t.path().join("events.jsonl"), &twice).unwrap();

    let (events, bad) = read_events(t.path()).unwrap();
    assert!(bad.is_empty(), "{bad:?}");
    assert_eq!(events, first);
    let m = learned(t.path(), T0 + day).unwrap().model;
    assert!(once(edge(&m, LOCK_B).counts.blocks));
    assert_eq!(m.waits[&SubKind::Lock].len(), 1);
}

#[test]
fn an_unreadable_bus_leaves_the_hours_uncounted() {
    let t = State::new();
    let cfg = Config::default();
    let bus = Bus::default();
    run(t.path(), &cfg, &bus, T0);
    *bus.down.borrow_mut() = true;
    let lines = run(t.path(), &cfg, &bus, T0 + H);
    assert_eq!(lines, ["bus: cannot open"]);
    let m = model(t.path());
    assert_eq!(edge(&m, LOCK_A).counts.hours, 0.0);
    assert_eq!(edge(&m, LOCK_B).counts.hours, 0.0);
    assert_eq!(m.updated, T0 + H);
}

#[test]
fn with_no_time_left_a_pull_request_is_not_read_and_its_edges_are_blind() {
    let t = State::new();
    let cfg = Config::default();
    let bus = Bus::default();
    let none = Duration::ZERO;
    run_with(t.path(), &cfg, &passes(true), &bus, none, T0);
    let lines = run_with(t.path(), &cfg, &passes(true), &bus, none, T0 + H);
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("not read: app/a: ")
                && l.contains("over the coupling step's 0 s")),
        "{lines:?}"
    );
    let m = model(t.path());
    assert_eq!(edge(&m, LOCK_A).counts.hours, 0.0);
    assert!(edge(&m, LOCK_B).counts.hours > 0.9);
}

#[test]
fn a_long_gap_between_steps_is_not_counted() {
    let t = State::new();
    let cfg = Config::default();
    let bus = Bus::default();
    run(t.path(), &cfg, &bus, T0);
    let lines = run(t.path(), &cfg, &bus, T0 + 3 * H);
    assert!(
        lines
            .iter()
            .any(|l| l == "no step for 3.0 h; those hours are not counted"),
        "{lines:?}"
    );
    assert_eq!(edge(&model(t.path()), LOCK_A).counts.hours, 0.0);
}

fn listing(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut out: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| {
            let p = e.unwrap().path();
            let bytes = std::fs::read(&p).unwrap_or_default();
            (p.display().to_string(), bytes)
        })
        .collect();
    out.sort();
    out
}

#[test]
fn the_view_writes_nothing_and_shows_a_nodes_last_events() {
    let t = State::new();
    let cfg = Config::default();
    let bus = Bus::default();
    run(t.path(), &cfg, &bus, T0);
    bus.post(msg(T0 + 600, "one", "HOLD b lock:deploy"));
    run(t.path(), &cfg, &bus, T0 + H);
    let before = listing(t.path());

    let v =
        super::super::view::View::read(t.path(), &cfg, &passes(false), &mut Offline, 10, T0 + H)
            .unwrap();
    assert_eq!(listing(t.path()), before);
    let b = v.render_node("app/b").unwrap();
    assert!(
        b.contains("blocked app/b > lock:deploy (bus): HOLD b lock:deploy"),
        "{b}"
    );
    let a = v.render_node("app/a").unwrap();
    assert!(!a.contains("last events"), "{a}");
    assert!(v.render_node("app/c").is_none());
    assert!(
        v.render(10).contains("provisional: lock (0 of 10 days)"),
        "{}",
        v.render(10)
    );
}

/// Two deploys under one lock in a state folder with the program's
/// `status.json`; `b` is ready, and locks are proven to block.
fn held_day(state: &Path) -> Vec<(WorkGraph, Status)> {
    use foremain_workgraph::observe::{Counts, Coverage};
    let mut ps = passes(false);
    let s = &mut ps[0].1;
    s.program = "app".into();
    for n in &mut s.nodes {
        n.finish = T0 + 3 * H;
    }
    s.nodes[1].owner = "unassigned".into();
    std::fs::create_dir_all(state.join("app")).unwrap();
    std::fs::create_dir_all(state.join("coupling")).unwrap();
    write_json(&state.join("app/status.json"), s).unwrap();
    let mut m = Model::new(T0 - 300);
    m.coverage.insert(
        SubKind::Lock,
        Coverage {
            scored: 10,
            inside: 10,
            days: 10,
            last_day: 0,
        },
    );
    m.kinds.insert(
        SubKind::Lock,
        Counts {
            blocks: 100.0,
            hours: 200.0,
        },
    );
    write_json(&state.join("coupling/model.json"), &m).unwrap();
    ps
}

fn status(state: &Path) -> Status {
    let t = std::fs::read_to_string(state.join("app/status.json")).unwrap();
    serde_json::from_str(&t).unwrap()
}

#[test]
fn a_step_writes_the_hold_and_the_programs_block() {
    let t = tempfile::tempdir().unwrap();
    let ps = held_day(t.path());
    let dir = t.path().join("coupling");
    let bus = Bus::default();
    let step = |cfg: &Config, now| run_with(&dir, cfg, &ps, &bus, TIME_LIMIT, now);
    let lines = step(&Config::default(), T0);
    let has = |lines: &[String], start: &str| lines.iter().any(|l| l.starts_with(start));
    assert!(
        has(&lines, "would hold app/b: waits for lock:deploy"),
        "{lines:?}"
    );
    let b = status(t.path()).coupling.unwrap();
    assert!(!b.hold && b.at == T0);
    assert_eq!(b.held.len(), 1, "{b:?}");
    assert_eq!(b.held[0].offer_to.as_deref(), Some("session:one"));
    assert_eq!(b.edges[0].on, "lock:deploy");
    assert!(b.edges[0].mv.is_some(), "{b:?}");
    let ledger = std::fs::read_to_string(dir.join("holds.json")).unwrap();
    assert!(ledger.contains("app/b"), "{ledger}");

    // Turned on, the same hold goes on from when it began.
    let on = Config {
        hold: Some(HoldMode::On),
        ..Config::default()
    };
    let lines = step(&on, T0 + 300);
    assert!(has(&lines, "hold app/b:"), "{lines:?}");
    let b = status(t.path()).coupling.unwrap();
    assert!(b.hold);
    assert_eq!(b.held[0].since, T0);
}

#[test]
fn a_status_from_another_pass_is_left_alone() {
    let t = tempfile::tempdir().unwrap();
    let ps = held_day(t.path());
    let mut newer = ps[0].1.clone();
    newer.at = T0 + 60;
    let file = t.path().join("app/status.json");
    write_json(&file, &newer).unwrap();
    let dir = t.path().join("coupling");
    let run = || {
        run_with(
            &dir,
            &Config::default(),
            &ps,
            &Bus::default(),
            TIME_LIMIT,
            T0,
        )
    };
    let lines = run();
    assert!(
        lines.iter().any(|l| l.contains("from another pass")),
        "{lines:?}"
    );
    assert_eq!(status(t.path()), newer);
    std::fs::remove_file(&file).unwrap();
    let lines = run();
    assert!(
        lines.iter().any(|l| l.contains("app: no status.json")),
        "{lines:?}"
    );
    assert!(!file.exists());
}
