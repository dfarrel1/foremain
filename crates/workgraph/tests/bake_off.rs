//! The bake-off on a frozen snapshot (docs/predict.md): this repository's
//! own merged pull requests and successful CI runs, with the priors of the
//! example in docs/workgraph.md. The same snapshot gives the same report.

use foremain_workgraph::predict::{
    Empirical, PRIORS, Predictor, Recent, Report, Rules, Snapshot, bake_off,
};

const SNAPSHOT: &str = include_str!("fixtures/predict-snapshot.json");
const REPORT: &str = "tests/fixtures/predict-report.txt";

fn run() -> Report {
    let snap: Snapshot = serde_json::from_str(SNAPSHOT).expect("the snapshot parses");
    let mut candidates: Vec<Box<dyn Predictor>> =
        vec![Box::new(Empirical), Box::new(Recent::default())];
    bake_off(&snap, &mut candidates, &Rules::default()).expect("the snapshot verifies")
}

#[test]
fn the_frozen_snapshot_gives_the_committed_report() {
    let report = run();
    assert_eq!(report, run(), "two runs differ");
    let text = report.text();
    if std::env::var_os("FOREMAIN_UPDATE_GOLDEN").is_some() {
        std::fs::write(REPORT, &text).expect("write the report");
    }
    let want = std::fs::read_to_string(REPORT)
        .unwrap_or_else(|e| panic!("{REPORT}: {e}; run with FOREMAIN_UPDATE_GOLDEN=1"));
    assert_eq!(
        text, want,
        "run with FOREMAIN_UPDATE_GOLDEN=1 to accept a deliberate change"
    );
}

#[test]
fn the_report_scores_the_latest_rows_and_reads_back() {
    let report = run();
    assert_eq!(report.scored, (report.rows * 3).div_ceil(10));
    assert_eq!(report.predictors[0].name, PRIORS);
    assert_eq!(report.predictors[0].overall.fallbacks, 0);
    let kinds: usize = report.predictors[1].kinds.values().map(|s| s.rows).sum();
    assert_eq!(kinds, report.scored);
    let json = serde_json::to_string(&report).expect("the report serializes");
    let back: Report = serde_json::from_str(&json).expect("and parses");
    assert_eq!(back.text(), report.text());
    assert_eq!(back.verdict, report.verdict);
}
