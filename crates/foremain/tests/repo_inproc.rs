//! The Repo and CI commands run in process: they read the supplied `Ctx`
//! and write to the supplied `Io` (refactor plan step C6a).

mod inproc;

use inproc::Fixture;

#[test]
fn code_claims_check_reads_the_ctx_directory_and_writes_to_io() {
    let f = Fixture::new();
    f.write("src/a.rs", "fn one() {}\nfn two() {}\n");
    f.git(&["add", "."]);
    f.git(&["commit", "-q", "-m", "a"]);
    f.write(
        "claims.md",
        "code: src/a.rs:2 `fn two()` is the second function\n",
    );
    let r = f.run(&["code-claims", "check", "claims.md"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(r.out.contains("stands: "), "{}", r.out);

    f.write("claims.md", "code: src/a.rs:1 `fn two()` is the first\n");
    let r = f.run(&["code-claims", "check", "claims.md", "--json"]);
    assert_eq!(r.code, 1, "{}", r.err);
    let v: serde_json::Value = serde_json::from_str(&r.out).unwrap();
    assert_eq!(v["schema_version"], 1);
    assert_eq!(v["code_claims"][0]["stands"], false);
}

#[test]
fn no_personal_and_doctor_write_their_json_to_io() {
    let f = Fixture::new();
    f.write("notes.md", "plain words\n");
    let root = f.root.to_str().unwrap();
    let r = f.run(&["ci", "no-personal", "--root", root, "--json"]);
    assert_eq!(r.code, 0, "{}", r.err);
    let v: serde_json::Value = serde_json::from_str(&r.out).unwrap();
    assert_eq!(v["schema_version"], 1);
    assert_eq!(v["findings"], serde_json::json!([]));

    let r = f.run(&["doctor", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&r.out).unwrap();
    assert_eq!(v["schema_version"], 1);
    assert_eq!(r.code, u8::from(v["ok"] != true));
}
