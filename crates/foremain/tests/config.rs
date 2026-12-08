//! `foremain config` and `foremain adopt`.

use crate::inproc;

use inproc::Fixture;

#[test]
fn get_reads_v2_then_v1_then_defaults() {
    let f = Fixture::new();
    let get = |f: &Fixture, k: &str| f.run(&["config", "get", k]);
    assert_eq!(get(&f, "tracker_dir").out, ".foremain/tracks\n");
    assert_eq!(
        f.run(&["config", "get", "bus", "--default", "none"]).out,
        "none\n"
    );
    f.write(".claude/agent-workflow.yaml", "version: 1\nbus: team-x\n");
    assert_eq!(get(&f, "tracker_dir").out, "docs/project/active-work\n");
    assert_eq!(get(&f, "bus").out, "team-x\n");
    assert_eq!(get(&f, "schema_version").out, "1\n");
    f.write(
        ".foremain.yaml",
        "schema_version: 2\ntrunk: develop\npolicies: {agent_refs: refuse}\n",
    );
    assert_eq!(get(&f, "trunk").out, "develop\n");
    assert_eq!(get(&f, "bus").out, "\n");
    assert_eq!(get(&f, "policies.agent_refs").out, "refuse\n");
    let r = get(&f, "nope");
    assert_eq!(r.code, 1);
    assert!(
        r.err.contains("unknown key") && r.err.contains("tracker_dir"),
        "{}",
        r.err
    );
}

#[test]
fn a_linked_worktree_finds_the_marker_in_the_main_worktree() {
    let f = Fixture::new();
    f.git(&["worktree", "add", "-q", "-b", "track/x", "../wt"]);
    f.write(".foremain.yaml", "schema_version: 2\ntrunk: develop\n");
    let wt = f.root.parent().unwrap().join("wt");
    assert_eq!(
        inproc::run(&wt, &["config", "get", "trunk"], false).out,
        "develop\n"
    );
}

#[test]
fn show_names_the_source_of_each_value() {
    let f = Fixture::new();
    f.write(".foremain.yaml", "schema_version: 2\ntrunk: develop\n");
    let r = f.run(&["config", "show"]);
    assert_eq!(r.code, 0);
    assert!(r.out.contains("marker: .foremain.yaml"), "{}", r.out);
    assert!(r.out.contains("trunk: develop  (marker)"), "{}", r.out);
    assert!(
        r.out.contains("tracker_dir: .foremain/tracks  (default)"),
        "{}",
        r.out
    );
    let r = f.run(&["config", "show", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&r.out).unwrap();
    assert_eq!(v["source"], "v2");
    assert_eq!(v["set"][0], "trunk");
}

#[test]
fn migrate_writes_the_same_values_and_keeps_the_old_marker() {
    let f = Fixture::new();
    let r = f.run(&["config", "migrate"]);
    assert_eq!(r.code, 0);
    assert!(
        r.err.contains("no .claude/agent-workflow.yaml"),
        "{}",
        r.err
    );
    let v1 = "version: 1\ntracker_dir: coord/active\nroles_dir: ops/roles\nbus: team-x\nmaster_guard: revert\n";
    f.write(".claude/agent-workflow.yaml", v1);
    let r = f.run(&["config", "migrate", "--dry-run"]);
    assert_eq!(r.code, 0);
    assert!(r.out.contains("tracker_dir: coord/active"), "{}", r.out);
    assert!(!f.exists(".foremain.yaml"));
    let before = f.run(&["config", "show", "--json"]).out;
    let r = f.run(&["config", "migrate"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(
        r.err.contains("roles_dir") && r.err.contains("master_guard"),
        "{}",
        r.err
    );
    assert_eq!(f.read(".claude/agent-workflow.yaml"), v1);
    let after = f.run(&["config", "show", "--json"]).out;
    let (b, a): (serde_json::Value, serde_json::Value) = (
        serde_json::from_str(&before).unwrap(),
        serde_json::from_str(&after).unwrap(),
    );
    for k in [
        "trunk",
        "tracker_dir",
        "worktrees_dir",
        "bus",
        "master_readonly",
    ] {
        assert_eq!(a[k], b[k], "{k}");
    }
    assert_eq!(a["source"], "v2");
    let written = f.read(".foremain.yaml");
    let r = f.run(&["config", "migrate"]);
    assert!(r.err.contains("left as is"), "{}", r.err);
    assert_eq!(f.read(".foremain.yaml"), written);
}

#[test]
fn adopt_writes_marker_and_ignore_lines_once() {
    let f = Fixture::new();
    f.write(".gitignore", "target/");
    let r = f.run(&["adopt", "--dry-run", "--bus", "team-x"]);
    assert_eq!(r.code, 0);
    assert!(
        r.out.contains("would write .foremain.yaml") && r.out.contains("bus: team-x"),
        "{}",
        r.out
    );
    assert!(!f.exists(".foremain.yaml"));
    let r = f.run(&["adopt", "--bus", "team-x", "--no-master-guards"]);
    assert_eq!(r.code, 0, "{}", r.err);
    let marker = f.read(".foremain.yaml");
    assert!(
        marker.contains("schema_version: 2\n") && marker.contains("master_readonly: false\n"),
        "{marker}"
    );
    assert_eq!(f.read(".gitignore"), "target/\n.foremain/worktrees/\n");
    let r = f.run(&["adopt"]);
    assert_eq!(r.code, 0);
    assert!(
        r.err.contains("left as is") && r.err.contains("already lists"),
        "{}",
        r.err
    );
    assert_eq!(f.read(".foremain.yaml"), marker);
    assert_eq!(f.read(".gitignore"), "target/\n.foremain/worktrees/\n");
}

#[test]
fn adopt_local_touches_only_the_git_exclude_file() {
    let f = Fixture::new();
    let r = f.run(&["adopt", "--local"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(!f.exists(".foremain.yaml") && !f.exists(".gitignore"));
    assert!(
        f.read(".git/info/exclude")
            .contains(".foremain/worktrees/\n")
    );
}

#[test]
fn adopt_refuses_where_it_would_do_harm_or_is_not_built() {
    let f = Fixture::new();
    f.write(".claude/agent-workflow.yaml", "version: 1\n");
    let r = f.run(&["adopt"]);
    assert_eq!(r.code, 1);
    assert!(r.err.contains("foremain config migrate"), "{}", r.err);
    assert!(!f.exists(".foremain.yaml"));
    let f = Fixture::new();
    let r = f.run(&["adopt", "--bus", "a/b"]);
    assert_eq!(r.code, 1);
    assert!(!f.exists(".foremain.yaml"));
    let r = f.run(&["adopt", "--ci"]);
    assert_eq!(r.code, 2);
    assert!(r.err.contains("designed, not built"), "{}", r.err);
}
