//! The serve and status commands run in process: they read the supplied
//! `Ctx` and write to the supplied `Io` (refactor plan step C6e).

mod inproc;

use inproc::{Fixture, run_env};

#[test]
fn serve_status_and_status_read_the_ctx() {
    let f = Fixture::new();
    let home = f.root.join("home");
    let env = [("HOME", home.to_str().unwrap())];
    let r = run_env(&f.root, &env, &["serve", "status", "--json"]);
    assert_eq!(r.code, 0, "{}", r.err);
    let v: serde_json::Value = serde_json::from_str(&r.out).unwrap();
    assert_eq!(v["schema_version"], 1);
    assert_eq!(v["devices"], serde_json::json!([]));

    let r = run_env(&f.root, &env, &["status", "--json"]);
    assert_eq!(r.code, 0, "{}", r.err);
    let v: serde_json::Value = serde_json::from_str(&r.out).unwrap();
    assert_eq!(v["schema_version"], 1);

    let r = run_env(&f.root, &[], &["status"]);
    assert_eq!(r.code, 2);
    assert!(r.err.contains("foremain status:"), "{}", r.err);
}
