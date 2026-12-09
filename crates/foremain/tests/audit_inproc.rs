//! The Audit commands run in process: they read the supplied `Ctx` and
//! write to the supplied `Io` (refactor plan step C6b).

mod inproc;

use inproc::{Fixture, run_env};

#[test]
fn retention_reads_its_directories_from_the_ctx() {
    let f = Fixture::new();
    let state = f.root.join("state");
    let config = f.root.join("config");
    let env = [
        ("XDG_STATE_HOME", state.to_str().unwrap()),
        ("XDG_CONFIG_HOME", config.to_str().unwrap()),
    ];
    let r = run_env(&f.root, &env, &["retention", "--days", "7", "--json"]);
    assert_eq!(r.code, 0, "{}", r.err);
    let v: serde_json::Value = serde_json::from_str(&r.out).unwrap();
    assert_eq!(v["days"], 7);
    assert_eq!(v["applied"], false);

    let r = run_env(&f.root, &[], &["retention", "--days", "7"]);
    assert_eq!(r.code, 2);
    assert!(r.err.contains("HOME unset"), "{}", r.err);
    assert_eq!(r.out, "");
}

#[test]
fn otel_export_and_audit_write_to_io() {
    let f = Fixture::new();
    let r = run_env(&f.root, &[], &["otel", "export", "--backfill"]);
    assert_eq!(r.code, 1);
    assert!(r.err.contains("no endpoint"), "{}", r.err);

    let r = run_env(&f.root, &[], &["audit", "--explain"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(r.out.contains('\n'), "{}", r.out);
}
