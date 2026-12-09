//! The tools commands run in process: they read the supplied `Ctx` and
//! write to the supplied `Io` (refactor plan step C6c).

mod inproc;

use inproc::Fixture;

#[test]
fn next_id_reads_the_repository_of_the_ctx_directory() {
    let f = Fixture::new();
    let r = f.run(&["next-id", "--json"]);
    assert_eq!(r.code, 0, "{}", r.err);
    let v: serde_json::Value = serde_json::from_str(&r.out).unwrap();
    assert_eq!(v["schema_version"], 1);

    let outside = tempfile::tempdir().unwrap();
    let r = inproc::run(outside.path(), &["next-id"]);
    assert_eq!(r.code, 1);
    assert!(r.err.contains("not inside a git repository"), "{}", r.err);
    assert_eq!(r.out, "");
}

#[test]
fn prose_scan_writes_its_findings_to_io() {
    let f = Fixture::new();
    let file = f.write("note.md", "plain words\n");
    let r = f.run(&["prose", "scan", file.to_str().unwrap()]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(r.out.contains("nothing flagged"), "{}", r.out);
}
