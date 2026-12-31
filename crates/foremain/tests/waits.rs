//! `foremain waits` end to end in a hermetic home (design 54): a machine
//! under its floor of free disk is a wait past its limit, in both formats,
//! and reading changes nothing.

use std::fs;
use std::path::Path;
use std::process::Command;

fn fm(home: &Path, args: &[&str]) -> (i32, String, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_foremain"))
        .args(args)
        .env_clear()
        .env("HOME", home)
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("TMUX_TMPDIR", home)
        .env("XDG_STATE_HOME", home.join("state"))
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .current_dir(home)
        .output()
        .unwrap();
    (
        o.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

fn floor(home: &Path, gib: u64) {
    let dir = home.join("config/foremain");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("config.yaml"),
        format!("schema_version: 1\nfleet: {{min_disk_gib: {gib}}}\n"),
    )
    .unwrap();
}

#[test]
fn a_disk_under_its_floor_is_past_its_limit_and_one_above_it_is_no_wait() {
    let t = tempfile::tempdir().unwrap();
    let home = t.path();
    floor(home, 1_000_000_000);
    let (code, out, err) = fm(home, &["waits", "--format", "json"]);
    assert_eq!(code, 0, "{err}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["over"], 1, "{v}");
    assert_eq!(v["waits"][0]["kind"], "floor", "{v}");
    assert_eq!(v["waits"][0]["overdue"], 0, "{v}");
    let (code, out, _) = fm(home, &["waits"]);
    assert_eq!(code, 0);
    assert!(out.contains("GiB free, its floor is 1000000000"), "{out}");
    assert!(out.contains("1 past their limit, 1 waits in all"), "{out}");

    floor(home, 0);
    let (code, out, err) = fm(home, &["waits", "--json"]);
    assert_eq!(code, 0, "{err}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["over"], 0, "{v}");
    assert_eq!(v["waits"], serde_json::json!([]), "{v}");
}
