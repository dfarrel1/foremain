//! review runs in process: it reads the supplied `Ctx` and writes to the
//! supplied `Io` (refactor plan step C6h).

mod inproc;

#[test]
fn review_refuses_outside_a_work_tree_on_io() {
    let outside = tempfile::tempdir().unwrap();
    let r = inproc::run(outside.path(), &["review", "--harness", "codex"]);
    assert_eq!(r.code, 1);
    assert!(r.err.contains("review"), "{}", r.err);
    assert_eq!(r.out, "");
}
