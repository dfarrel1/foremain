//! wait and drive run in process: they read the supplied `Ctx` and write
//! to the supplied `Io` (refactor plan step C6i).

mod inproc;

use inproc::{Fixture, run_env};

#[test]
fn wait_job_times_out_on_io() {
    let f = Fixture::new();
    let jobs = f.root.join("jobs");
    let r = f.run(&[
        "wait",
        "job",
        "none",
        "--dir",
        jobs.to_str().unwrap(),
        "--timeout",
        "1s",
    ]);
    assert_eq!(r.code, 3, "{}", r.err);
    assert!(r.out.starts_with("timed out after 1s"), "{}", r.out);
}

#[test]
fn drive_list_reads_its_folders_from_the_ctx() {
    let f = Fixture::new();
    let home = f.root.join("home");
    let r = run_env(
        &f.root,
        &[("HOME", home.to_str().unwrap())],
        &["drive", "list"],
    );
    assert_eq!(r.code, 0, "{}", r.err);
}
