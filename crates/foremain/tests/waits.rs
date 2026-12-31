//! `foremain waits` end to end in a hermetic home (design 54): a machine
//! under its floor of free disk is a wait past its limit, in both formats,
//! reading changes nothing, and `--keep` holds a wait's start between runs.

use std::fs;
use std::path::Path;
use std::process::Command;

fn fm(home: &Path, args: &[&str]) -> (i32, String, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_foremain"))
        .args(args)
        .env_clear()
        .env("HOME", home)
        .env(
            "PATH",
            format!(
                "{}:{}",
                home.join("bin").display(),
                std::env::var("PATH").unwrap_or_default()
            ),
        )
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

fn record(home: &Path) -> std::path::PathBuf {
    home.join("state/foremain/waits/record.json")
}

#[test]
fn a_kept_wait_has_its_start_from_the_run_that_first_saw_it() {
    let t = tempfile::tempdir().unwrap();
    let home = t.path();
    floor(home, 1_000_000_000);
    assert_eq!(fm(home, &["waits"]).0, 0);
    assert!(!record(home).exists(), "a reading wrote the record");
    let (code, _, err) = fm(home, &["waits", "--keep"]);
    assert_eq!(code, 0, "{err}");

    // As if that run was an hour ago.
    let mut r: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(record(home)).unwrap()).unwrap();
    let open = r["open"].as_object_mut().unwrap();
    let span = open.values_mut().next().unwrap();
    span["from"] = (span["from"].as_i64().unwrap() - 3600).into();
    fs::write(record(home), r.to_string()).unwrap();

    let (_, out, _) = fm(home, &["waits", "--json", "--keep"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert!(v["waits"][0]["age"].as_i64().unwrap() >= 3600, "{v}");
    assert!(v["longest_today"]["secs"].as_i64().unwrap() > 0, "{v}");
}

#[test]
fn a_damaged_record_is_said_and_left_as_it_is() {
    let t = tempfile::tempdir().unwrap();
    let home = t.path();
    floor(home, 0);
    fs::create_dir_all(record(home).parent().unwrap()).unwrap();
    for bad in [
        "{",
        r#"{"schema_version":9,"at":0,"open":{},"days":{},"moved":[]}"#,
    ] {
        fs::write(record(home), bad).unwrap();
        let (code, _, err) = fm(home, &["waits", "--keep"]);
        assert_eq!(code, 1);
        assert!(err.contains("record.json"), "{err}");
        assert_eq!(fs::read_to_string(record(home)).unwrap(), bad);
    }
}

/// The bus's events of topic `waits`.
fn told(home: &Path) -> Vec<serde_json::Value> {
    let mut files = vec![home.to_path_buf()];
    let mut out = Vec::new();
    while let Some(p) = files.pop() {
        if p.is_dir() {
            files.extend(fs::read_dir(&p).unwrap().map(|e| e.unwrap().path()));
        } else if let Ok(text) = fs::read_to_string(&p) {
            out.extend(
                text.lines()
                    .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
                    // The bus also logs each event's hops.
                    .filter(|v| v["topic"] == "waits" && v["hop"].is_null()),
            );
        }
    }
    out
}

#[test]
fn a_wait_is_told_once_on_the_bus_and_only_when_configured() {
    let t = tempfile::tempdir().unwrap();
    let home = t.path();
    let config = |waits: &str| {
        floor(home, 1_000_000_000);
        let p = home.join("config/foremain/config.yaml");
        let more = format!("sessions: {{bus: test-bus}}\n{waits}");
        fs::write(&p, fs::read_to_string(&p).unwrap() + &more).unwrap();
    };
    config("");
    assert_eq!(fm(home, &["waits", "--keep"]).0, 0);
    assert_eq!(told(home).len(), 0);

    config("waits: {tell: true, lead: 'track:lead'}\n");
    let (code, _, err) = fm(home, &["waits", "--keep"]);
    assert_eq!(code, 1, "telling without the keeper");
    assert!(err.contains("waits.keeper"), "{err}");

    config("waits: {tell: true, keeper: true, lead: 'track:lead'}\n");
    assert_eq!(fm(home, &["waits"]).0, 0);
    assert_eq!(told(home).len(), 0, "a reading told somebody");
    for _ in 0..2 {
        let (code, _, err) = fm(home, &["waits", "--keep"]);
        assert_eq!((code, err.as_str()), (0, ""));
    }
    let said = told(home);
    assert_eq!(said.len(), 1, "{said:?}");
    assert_eq!(said[0]["to"], serde_json::json!(["track:lead"]));
    assert!(said[0].to_string().contains("past its limit: floor disk"));
}

/// A `df` that says nothing leaves free disk unknown, and a wait for it is
/// neither begun nor ended by that (design 54.2).
#[test]
fn free_disk_that_cannot_be_read_begins_and_ends_no_wait() {
    use std::os::unix::fs::PermissionsExt;
    let t = tempfile::tempdir().unwrap();
    let home = t.path();
    let df = home.join("bin/df");
    let answer = |text: &str| {
        fs::create_dir_all(home.join("bin")).unwrap();
        fs::write(&df, format!("#!/bin/sh\n{text}\n")).unwrap();
        fs::set_permissions(&df, fs::Permissions::from_mode(0o755)).unwrap();
    };
    let pass = || {
        let (code, out, err) = fm(home, &["waits", "--json", "--keep"]);
        assert_eq!(code, 0, "{err}");
        serde_json::from_str::<serde_json::Value>(&out).unwrap()
    };
    let open = || {
        let r: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(record(home)).unwrap()).unwrap();
        r["open"].as_object().unwrap().len()
    };
    floor(home, 20);
    answer("exit 1");
    let v = pass();
    assert_eq!(v["waits"], serde_json::json!([]), "{v}");
    assert!(
        v["not_read"][0].as_str().unwrap().contains("free disk"),
        "{v}"
    );

    answer(
        "echo Filesystem 1024-blocks Used Available Capacity Mounted on; echo /dev/x 1000000000 999000000 1000000 99% /",
    );
    assert_eq!(pass()["waits"][0]["kind"], "floor");
    assert_eq!(open(), 1);
    answer("exit 1");
    assert_eq!(pass()["waits"], serde_json::json!([]));
    assert_eq!(open(), 1, "a wait ended unread");
}
