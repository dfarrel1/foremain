//! The Forge commands run in process: they read the supplied `Ctx` and
//! write to the supplied `Io` (refactor plan step C6d).

mod inproc;

use inproc::{Fixture, run_env};

#[test]
fn forge_status_refuses_a_repository_with_no_remote_on_io() {
    let f = Fixture::new();
    let r = f.run(&["forge", "status"]);
    assert_eq!(r.code, 1, "{}", r.out);
    assert!(r.err.contains("foremain forge status"), "{}", r.err);
    assert_eq!(r.out, "");
}

#[test]
fn converge_status_reads_its_folders_from_the_ctx() {
    let f = Fixture::new();
    let r = run_env(&f.root, &[], &["converge", "status"]);
    assert_eq!(r.code, 1);
    assert!(
        r.err.contains("no place for convergence files"),
        "{}",
        r.err
    );

    let home = f.root.join("home");
    let r = run_env(
        &f.root,
        &[("HOME", home.to_str().unwrap())],
        &["converge", "status"],
    );
    assert_eq!(r.code, 1);
    assert!(r.err.contains("foremain converge:"), "{}", r.err);
    assert!(
        !r.err.contains("no place for convergence files"),
        "{}",
        r.err
    );
}
