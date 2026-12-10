//! dag and canary run in process: they read the supplied `Ctx`
//! and write to the supplied `Io` (refactor plan step C6f).

mod inproc;

use inproc::Fixture;

#[test]
fn dag_validate_and_canary_list_write_to_io() {
    let f = Fixture::new();
    let r = f.run(&["dag", "validate", "missing.yaml"]);
    assert_eq!(r.code, 1);
    assert!(r.err.contains("dag validate:"), "{}", r.err);
    assert_eq!(r.out, "");

    let r = f.run(&["canary", "list"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(r.out.lines().count() > 1, "{}", r.out);
}
