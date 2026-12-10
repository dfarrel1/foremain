//! loop and fun run in process: they read the supplied `Ctx` and write to
//! the supplied `Io` (refactor plan step C6g).

mod inproc;

use inproc::{Fixture, run_env};

#[test]
fn loop_refuses_outside_a_work_tree_on_io() {
    let outside = tempfile::tempdir().unwrap();
    let r = inproc::run(outside.path(), &["loop", "status", "demo"]);
    assert_eq!(r.code, 1);
    assert!(r.err.contains("not in a git work tree"), "{}", r.err);
    assert_eq!(r.out, "");
}

#[test]
fn fun_stats_reads_its_folders_from_the_ctx() {
    let f = Fixture::new();
    let home = f.root.join("home");
    let r = run_env(
        &f.root,
        &[("HOME", home.to_str().unwrap())],
        &["fun", "stats"],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(r.out.contains("packs: "), "{}", r.out);
}
