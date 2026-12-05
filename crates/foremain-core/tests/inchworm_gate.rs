//! The inchworm gate for long runs (design 38): the four steps over fixture
//! records and a fake git.

use std::collections::HashMap;
use std::time::Instant;

use foremain_core::inchworm_gate::{
    self as g, Approval, Decision, Fix, Git, Job, Opts, Records, Run,
};
use foremain_core::resubmit::{FailedJob, parse_ledger};

/// A linear history c0 <- c1 <- c2 ...; `touches` maps a commit to the paths
/// its own change touched.
struct Line {
    order: Vec<&'static str>,
    touches: HashMap<&'static str, Vec<&'static str>>,
}

impl Line {
    fn new(order: &[&'static str]) -> Self {
        Line {
            order: order.to_vec(),
            touches: HashMap::new(),
        }
    }
    fn touch(mut self, c: &'static str, paths: &[&'static str]) -> Self {
        self.touches.insert(c, paths.to_vec());
        self
    }
    fn pos(&self, c: &str) -> Option<usize> {
        self.order.iter().position(|o| *o == c)
    }
}

impl Git for Line {
    fn is_ancestor(&self, a: &str, b: &str) -> Option<bool> {
        Some(self.pos(a)? <= self.pos(b)?)
    }
    fn behind(&self, a: &str, b: &str) -> Option<u64> {
        let (pa, pb) = (self.pos(a)?, self.pos(b)?);
        (pa <= pb).then(|| (pb - pa) as u64)
    }
    fn unchanged(&self, a: &str, b: &str, paths: &[String]) -> Option<bool> {
        let (pa, pb) = (self.pos(a)?, self.pos(b)?);
        let (lo, hi) = if pa <= pb { (pa, pb) } else { (pb, pa) };
        for c in &self.order[lo + 1..=hi] {
            for t in self.touches.get(c).into_iter().flatten() {
                if paths.iter().any(|p| g::glob_match(p, t)) {
                    return Some(false);
                }
            }
        }
        Some(true)
    }
}

const C: [&str; 6] = [
    "c000000000000000000000000000000000000000",
    "c111111111111111111111111111111111111111",
    "c222222222222222222222222222222222222222",
    "c333333333333333333333333333333333333333",
    "c444444444444444444444444444444444444444",
    "c555555555555555555555555555555555555555",
];

fn history() -> Line {
    Line::new(&C)
}

fn script(commit: &str, expect: Option<&str>) -> String {
    let mut s = String::from("#!/usr/bin/env bash\n");
    if let Some(e) = expect {
        s.push_str(&format!("# inchworm-expect: {e}\n"));
    }
    s.push_str(&format!(
        "git clone https://github.com/o/r.git r\ngit -C r checkout {commit}\n./founder.sh --phase all\n"
    ));
    s
}

fn run(end: &str, name: &str, commit: &str, exit: &str, secs: u64) -> Run {
    Run {
        end: end.into(),
        name: name.into(),
        class: g::class_of(name),
        key: "k".into(),
        commits: vec![commit.into()],
        exit: exit.into(),
        secs: Some(secs),
    }
}

fn failed(time: &str, name: &str, commit: &str, fp: &str, lines: &[&str]) -> FailedJob {
    FailedJob {
        time: time.into(),
        name: name.into(),
        key: "k".into(),
        commits: vec![commit.into()],
        failure_fp: fp.into(),
        exit: "1".into(),
        line_fps: lines.iter().map(|s| (*s).to_owned()).collect(),
        ..FailedJob::default()
    }
}

fn opts() -> Opts {
    Opts {
        now: "2026-12-05T12:00:00Z".into(),
        ..Opts::default()
    }
}

fn check(name: &str, script: &str, r: &Records, git: &dyn Git) -> Decision {
    g::check(&Job { name, script }, r, git, &opts())
}

#[test]
fn class_is_the_name_without_its_run_counter() {
    assert_eq!(g::class_of("a-j15-founder-full-11"), "a-j15-founder-full");
    assert_eq!(g::class_of("gj-i4-c35-probe-r1"), "gj-i4-c35-probe-r1");
    assert_eq!(g::class_of("plain"), "plain");
}

#[test]
fn commits_are_read_from_the_lines_that_check_out() {
    let s = "git -C r checkout ABCDEF1234567\nAPP_REF=0123456789abcdef0123456789abcdef01234567\n+git checkout deadbeef00\necho 1234567\n";
    assert_eq!(
        g::script_commits(s),
        vec![
            "0123456789abcdef0123456789abcdef01234567".to_owned(),
            "abcdef1234567".to_owned()
        ]
    );
}

#[test]
fn durations_parse() {
    assert_eq!(g::parse_duration("90s"), Some(90));
    assert_eq!(g::parse_duration("25m"), Some(1500));
    assert_eq!(g::parse_duration("3h"), Some(10800));
    assert_eq!(g::parse_duration("1h30m"), Some(5400));
    assert_eq!(g::parse_duration("soon"), None);
}

#[test]
fn a_probe_is_never_gated() {
    let r = Records {
        failures: vec![failed(
            "2026-12-05T01:00:00Z",
            "a-p13-probe-3",
            C[1],
            "f1",
            &["l1"],
        )],
        ..Records::default()
    };
    let d = check("a-p13-probe-4", &script(C[2], Some("3h")), &r, &history());
    assert!(matches!(d, Decision::Probe), "{d:?}");
    assert_eq!(d.exit_code(), 0);
}

#[test]
fn a_short_job_is_not_gated_and_an_unknown_class_counts_as_long() {
    let r = Records::default();
    let d = check("unit-1", &script(C[2], Some("10m")), &r, &history());
    assert!(matches!(d, Decision::Short { .. }), "{d:?}");
    // No declaration, no history: long, and a first run goes to step 3.
    let d = check("new-class-1", &script(C[2], None), &r, &history());
    assert!(matches!(d, Decision::Hold { .. }), "{d:?}");
    assert_eq!(d.exit_code(), 3);
    // The median of the class's runs decides when nothing is declared.
    let r = Records {
        runs: vec![
            run("2026-12-04T01:00:00Z", "lint-1", C[0], "0", 300),
            run("2026-12-04T02:00:00Z", "lint-2", C[0], "0", 400),
            run("2026-12-04T03:00:00Z", "lint-3", C[0], "1", 9000),
        ],
        ..Records::default()
    };
    let d = check("lint-4", &script(C[2], None), &r, &history());
    assert!(matches!(d, Decision::Short { expected: 400 }), "{d:?}");
    // A killed run (exit 143) does not count toward the median.
    let r = Records {
        runs: vec![
            run("2026-12-04T01:00:00Z", "full-1", C[0], "143", 60),
            run("2026-12-04T02:00:00Z", "full-2", C[0], "0", 7200),
        ],
        ..Records::default()
    };
    assert_eq!(
        g::expected_secs(&script(C[2], None), &r.runs, "full"),
        Some(7200)
    );
}

#[test]
fn a_never_failed_class_is_approved_and_then_found_approved() {
    let mut r = Records {
        runs: vec![run("2026-12-04T01:00:00Z", "a-b10-full-1", C[1], "0", 7200)],
        ..Records::default()
    };
    let d = check("a-b10-full-2", &script(C[3], None), &r, &history());
    let Decision::Approve { approval, .. } = &d else {
        panic!("{d:?}")
    };
    assert_eq!(approval.class, "a-b10-full");
    assert_eq!(approval.commits, vec![C[3].to_owned()]);
    assert_eq!(approval.by, "step2");
    assert_eq!(d.exit_code(), 0);
    // Written, then read back: step 1 answers.
    let text = g::approval_text(approval);
    let back = g::parse_approval(&text).expect("parses");
    assert_eq!(&back, approval);
    r.approvals
        .push((g::approval_file_name(&approval.commits), back));
    let d = check("a-b10-full-3", &script(C[3], None), &r, &history());
    assert!(matches!(d, Decision::Approved { .. }), "{d:?}");
    assert!(d.line().starts_with("inchworm: approved ("), "{}", d.line());
}

#[test]
fn a_never_failed_class_too_far_behind_is_held() {
    let r = Records {
        runs: vec![run("2026-12-04T01:00:00Z", "a-b10-full-1", C[0], "0", 7200)],
        ..Records::default()
    };
    let o = Opts {
        max_behind: 2,
        ..opts()
    };
    let d = g::check(
        &Job {
            name: "a-b10-full-2",
            script: &script(C[4], None),
        },
        &r,
        &history(),
        &o,
    );
    assert!(matches!(d, Decision::Hold { .. }), "{d:?}");
}

fn step13() -> Records {
    Records {
        runs: vec![
            run(
                "2026-12-04T20:00:00Z",
                "a-j15-founder-full-9",
                C[0],
                "0",
                10800,
            ),
            run(
                "2026-12-05T01:00:00Z",
                "a-j15-founder-full-10",
                C[1],
                "1",
                10800,
            ),
        ],
        failures: vec![failed(
            "2026-12-05T01:00:00Z",
            "a-j15-founder-full-10",
            C[1],
            "aaaaaaaaaaaa",
            &["bbbbbbbbbbbb", "cccccccccccc"],
        )],
        ..Records::default()
    }
}

#[test]
fn a_class_failing_at_step_13_is_held_and_names_what_it_needs() {
    let d = check(
        "a-j15-founder-full-11",
        &script(C[2], None),
        &step13(),
        &history(),
    );
    let Decision::Hold { needs } = &d else {
        panic!("{d:?}")
    };
    assert_eq!(needs.len(), 1);
    assert_eq!(needs[0].fingerprint, "aaaaaaaaaaaa");
    assert!(needs[0].why.contains("no fix named"), "{:?}", needs[0]);
    assert_eq!(d.exit_code(), 3);
    let held = g::held_text(
        &Job {
            name: "a-j15-founder-full-11",
            script: &script(C[2], None),
        },
        needs,
        "2026-12-05T12:00:00Z",
    );
    assert!(held.contains("class: a-j15-founder-full\n"), "{held}");
    assert!(held.contains("step: 3\n"), "{held}");
    assert!(held.contains("need: aaaaaaaaaaaa"), "{held}");
}

fn fix13() -> Fix {
    Fix {
        time: "2026-12-05T02:00:00Z".into(),
        fingerprint: "cccccccccccc".into(),
        class: "a-j15-founder-full".into(),
        step: "join-13".into(),
        fix: C[2].into(),
        probe_class: "a-j15-step13-probe".into(),
        paths: vec!["roles/join/**".into()],
        by: "gj-j15".into(),
    }
}

#[test]
fn a_fix_without_a_passing_probe_still_holds_and_names_the_probe() {
    let mut r = step13();
    r.fixes.push(fix13());
    let d = check("a-j15-founder-full-11", &script(C[3], None), &r, &history());
    let Decision::Hold { needs } = &d else {
        panic!("{d:?}")
    };
    assert_eq!(needs[0].step, "join-13");
    assert_eq!(needs[0].probe_class.as_deref(), Some("a-j15-step13-probe"));
    // A failed probe does not count.
    r.runs.push(run(
        "2026-12-05T03:00:00Z",
        "a-j15-step13-probe-1",
        C[3],
        "1",
        600,
    ));
    let d = check("a-j15-founder-full-11", &script(C[3], None), &r, &history());
    assert!(matches!(d, Decision::Hold { .. }), "{d:?}");
}

#[test]
fn the_same_class_is_released_after_a_fix_commit_and_a_passing_step_13_probe() {
    let mut r = step13();
    r.fixes.push(fix13());
    r.runs.push(run(
        "2026-12-05T03:00:00Z",
        "a-j15-step13-probe-1",
        C[3],
        "0",
        600,
    ));
    let d = check("a-j15-founder-full-11", &script(C[3], None), &r, &history());
    let Decision::Approve { approval, .. } = &d else {
        panic!("{d:?}")
    };
    assert_eq!(approval.paths, vec!["roles/join/**".to_owned()]);
    assert_eq!(
        approval.probes,
        vec![format!("a-j15-step13-probe-1 {}", C[3])]
    );
    // A probe on an earlier commit counts when nothing in the fix's paths
    // changed since; a change there needs a new probe.
    let mut r2 = step13();
    r2.fixes.push(fix13());
    r2.runs.push(run(
        "2026-12-05T03:00:00Z",
        "a-j15-step13-probe-1",
        C[2],
        "0",
        600,
    ));
    let d = check(
        "a-j15-founder-full-11",
        &script(C[4], None),
        &r2,
        &history(),
    );
    assert!(matches!(d, Decision::Approve { .. }), "{d:?}");
    let touched = history().touch(C[4], &["roles/join/tasks/main.yml"]);
    let d = check("a-j15-founder-full-11", &script(C[4], None), &r2, &touched);
    assert!(matches!(d, Decision::Hold { .. }), "{d:?}");
}

#[test]
fn a_fix_that_is_not_in_the_jobs_commit_holds() {
    let mut r = step13();
    let mut f = fix13();
    f.fix = C[4].into();
    r.fixes.push(f);
    r.runs.push(run(
        "2026-12-05T03:00:00Z",
        "a-j15-step13-probe-1",
        C[3],
        "0",
        600,
    ));
    let d = check("a-j15-founder-full-11", &script(C[3], None), &r, &history());
    let Decision::Hold { needs } = &d else {
        panic!("{d:?}")
    };
    assert!(needs[0].why.contains("not an ancestor"), "{:?}", needs[0]);
}

#[test]
fn an_approval_is_valid_for_a_later_commit_outside_its_paths_until_a_new_failure() {
    let approval = Approval {
        class: "a-j15-founder-full".into(),
        commits: vec![C[2].into()],
        approved: "2026-12-05T04:00:00Z".into(),
        by: "step2".into(),
        probes: vec![],
        paths: vec!["roles/join/**".into()],
    };
    let mut r = step13();
    r.approvals
        .push((g::approval_file_name(&approval.commits), approval));
    let d = check("a-j15-founder-full-12", &script(C[4], None), &r, &history());
    assert!(matches!(d, Decision::Approved { .. }), "{d:?}");
    let touched = history().touch(C[3], &["roles/join/defaults/main.yml"]);
    let d = check("a-j15-founder-full-12", &script(C[4], None), &r, &touched);
    assert!(!matches!(d, Decision::Approved { .. }), "{d:?}");
    // A failure of the class after the approval voids it.
    r.failures.push(failed(
        "2026-12-05T05:00:00Z",
        "a-j15-founder-full-11",
        C[2],
        "dddddddddddd",
        &["dddddddddddd"],
    ));
    let d = check("a-j15-founder-full-12", &script(C[2], None), &r, &history());
    assert!(matches!(d, Decision::Hold { .. }), "{d:?}");
}

#[test]
fn an_override_passes_and_is_recorded() {
    let s = format!(
        "{}# inchworm: override coordinator measuring run after probe a-x-probe-2\n",
        script(C[2], None)
    );
    let d = check("a-j15-founder-full-11", &s, &step13(), &history());
    let Decision::Override { reason, approval } = &d else {
        panic!("{d:?}")
    };
    assert!(reason.starts_with("coordinator measuring run"));
    assert_eq!(approval.by, "override");
    assert_eq!(d.exit_code(), 0);
}

#[test]
fn records_round_trip() {
    let r = run(
        "2026-12-05T03:00:00Z",
        "a-j15-step13-probe-1",
        C[3],
        "0",
        600,
    );
    assert_eq!(g::parse_runs(&g::run_line(&r)), vec![r]);
    let f = fix13();
    assert_eq!(g::parse_fixes(&g::fix_line(&f)), vec![f]);
    assert_eq!(
        g::parse_runs("# comment\n\nshort\tline\n"),
        Vec::<Run>::new()
    );
}

/// Steps 1 and 2 over a record set ten times the relay's on 5 Dec 2026
/// (178 failures, 739 finished jobs) stay far under 5 seconds.
#[test]
fn steps_1_and_2_are_fast_on_a_large_record_set() {
    let mut ledger = String::new();
    let mut runs = Vec::new();
    for i in 0..7390 {
        let class = format!("class-{}", i % 300);
        runs.push(run(
            "2026-12-04T00:00:00Z",
            &format!("{class}-{i}"),
            C[i % 3],
            if i % 4 == 0 { "1" } else { "0" },
            3600,
        ));
        if i < 1780 {
            ledger.push_str(&format!(
                "2026-12-04T00:00:01Z\t{class}-{i}\tk\t{}\tfp{i:010}\t1\t\t\tl{i:011}\n",
                C[i % 3]
            ));
        }
    }
    let r = Records {
        failures: parse_ledger(&ledger),
        runs,
        ..Records::default()
    };
    let t = Instant::now();
    for i in 0..300 {
        let _ = check(
            &format!("class-{i}-9999"),
            &script(C[2], None),
            &r,
            &history(),
        );
    }
    assert!(t.elapsed().as_secs_f64() < 5.0, "{:?}", t.elapsed());
}

#[test]
fn a_failed_probe_holds_at_step_4() {
    let mut r = step13();
    r.fixes.push(fix13());
    r.runs.push(run(
        "2026-12-05T03:00:00Z",
        "a-j15-step13-probe-1",
        C[3],
        "1",
        600,
    ));
    let job = Job {
        name: "a-j15-founder-full-11",
        script: &script(C[3], None),
    };
    let d = g::check(&job, &r, &history(), &opts());
    let Decision::Hold { needs } = &d else {
        panic!("{d:?}")
    };
    assert!(needs[0].probe_failed, "{:?}", needs[0]);
    assert!(
        needs[0].why.contains("probe failed: pre-run fix"),
        "{:?}",
        needs[0]
    );
    let held = g::held_text(&job, needs, "2026-12-05T12:00:00Z");
    assert!(held.contains("step: 4\n"), "{held}");
    // The views read it back: the step, since when, and what answers each need.
    let h = g::parse_held(&held);
    assert_eq!(
        (h.step.as_str(), h.since.as_str()),
        ("4", "2026-12-05T12:00:00Z")
    );
    assert_eq!(h.needs.len(), needs.len());
    assert!(
        h.needs.iter().all(|n| !n.is_empty() && !n.contains('"')),
        "{h:?}"
    );
}

#[test]
fn a_fix_for_another_class_does_not_count_unless_it_names_every_class() {
    let mut r = step13();
    let mut f = fix13();
    f.class = "a-i5-two-site-full".into();
    r.fixes.push(f.clone());
    r.runs.push(run(
        "2026-12-05T03:00:00Z",
        "a-j15-step13-probe-1",
        C[3],
        "0",
        600,
    ));
    let d = check("a-j15-founder-full-11", &script(C[3], None), &r, &history());
    assert!(matches!(d, Decision::Hold { .. }), "{d:?}");
    r.fixes[0].class = "*".into();
    let d = check("a-j15-founder-full-11", &script(C[3], None), &r, &history());
    assert!(matches!(d, Decision::Approve { .. }), "{d:?}");
}

#[test]
fn a_first_run_is_approved_once_the_probes_it_names_passed_on_its_commit() {
    let s = format!(
        "{}# inchworm-probes: c-first-boot-probe c-first-join-probe\n",
        script(C[3], None)
    );
    let mut r = Records {
        runs: vec![run(
            "2026-12-05T03:00:00Z",
            "c-first-boot-probe-1",
            C[3],
            "0",
            300,
        )],
        ..Records::default()
    };
    let d = check("c-first-full-1", &s, &r, &history());
    let Decision::Hold { needs } = &d else {
        panic!("{d:?}")
    };
    assert!(
        needs[0].why.contains("c-first-join-probe"),
        "{:?}",
        needs[0]
    );
    r.runs.push(run(
        "2026-12-05T03:10:00Z",
        "c-first-join-probe-2",
        C[3],
        "0",
        300,
    ));
    let d = check("c-first-full-1", &s, &r, &history());
    let Decision::Approve { approval, .. } = &d else {
        panic!("{d:?}")
    };
    assert_eq!(approval.probes.len(), 2);
}
