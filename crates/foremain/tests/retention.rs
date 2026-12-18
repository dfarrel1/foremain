//! Design 39.10 and 39.5 C16: with a retention period set, nothing older
//! than it remains in any store foremAIn writes, nothing newer is touched,
//! and a dry run lists the same files and changes nothing.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

const NOW: &str = "2026-12-05T12:00:00Z";
const OLD: &str = "2026-10-01T09:00:00Z";
const NEW: &str = "2026-12-04T09:00:00Z";
const OLD_UNIX: i64 = 1_790_845_200;
const NEW_UNIX: i64 = 1_796_374_800;

fn run(home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_foremain"))
        .args(args)
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", home)
        .env("XDG_STATE_HOME", home.join("state"))
        .env("XDG_CONFIG_HOME", home.join("config"))
        .current_dir(home)
        .output()
        .unwrap()
}

fn put(home: &Path, rel: &str, text: &str) {
    let p = home.join("state").join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
}

/// Every store, each with a line from before the period and one from
/// inside it, in that store's own time format.
fn fixture(home: &Path) -> Vec<&'static str> {
    let bus = |ts: &str, msg: &str| {
        format!(
            r#"{{"v":2,"id":"01J{msg}","ts":"{ts}","level":"info","msg":"{msg}","ns":"internal","bus":"b","owner":"o","party":"p","session_id":"s"}}"#
        )
    };
    let files: Vec<(&'static str, String)> = vec![
        (
            "agent-bus/buses/b/internal.jsonl",
            format!("{}\n{}\n", bus(OLD, "OLDBUS"), bus(NEW, "NEWBUS")),
        ),
        (
            "agent-bus/buses/b/shared/team-acme.jsonl",
            format!("{}\n{}\n", bus(OLD, "OLDTEAM"), bus(NEW, "NEWTEAM")),
        ),
        (
            "foremain/audit.jsonl",
            format!(
                "{{\"at\":\"{OLD}\",\"kind\":\"OLDAUDIT\"}}\n{{\"at\":\"{NEW}\",\"kind\":\"NEWAUDIT\"}}\n"
            ),
        ),
        (
            "foremain/foremain.log",
            format!("{OLD} codex tool.before OLDLOG\n{NEW} codex tool.before NEWLOG\n"),
        ),
        (
            "foremain/deliver.log",
            format!("{OLD} OLDDELIVER\n{NEW} NEWDELIVER\n"),
        ),
        (
            "foremain/serve/actions.log",
            format!(
                "{{\"at\":{OLD_UNIX},\"action\":\"OLDPHONE\"}}\n{{\"at\":{NEW_UNIX},\"action\":\"NEWPHONE\"}}\n"
            ),
        ),
        (
            "foremain/otel/bus-hops.jsonl",
            format!(
                "{{\"ts_ns\":{OLD_UNIX}000000000,\"event_id\":\"OLDHOP\"}}\n{{\"ts_ns\":{NEW_UNIX}000000000,\"event_id\":\"NEWHOP\"}}\n"
            ),
        ),
        (
            "foremain/otel/spool.jsonl",
            format!(
                "{{\"ts_ns\":{OLD_UNIX}000000000,\"kind\":\"OLDSPOOL\"}}\n{{\"ts_ns\":{NEW_UNIX}000000000,\"kind\":\"NEWSPOOL\"}}\n"
            ),
        ),
        (
            "foremain/usage/ledger-2026-12.jsonl",
            format!("{{\"ts\":\"{NEW}\",\"session\":\"NEWUSAGE\"}}\n"),
        ),
        (
            "foremain/peripheral/resources.jsonl",
            format!(
                "{{\"at\":{OLD_UNIX},\"m\":\"OLDRES\"}}\n{{\"at\":{NEW_UNIX},\"m\":\"NEWRES\"}}\n"
            ),
        ),
        (
            "foremain/sessions/codex-s1.events.jsonl",
            format!(
                "{{\"ts\":{OLD_UNIX},\"tool\":\"OLDLENS\"}}\n{{\"ts\":{NEW_UNIX},\"tool\":\"NEWLENS\"}}\n"
            ),
        ),
        (
            "foremain/dag/coupling/events.jsonl",
            format!(
                "{{\"type\":\"block\",\"at\":{OLD_UNIX},\"edge\":\"OLDBLOCK\"}}\n{{\"type\":\"scored\",\"key\":\"OLDSCORE\",\"from\":0,\"at\":{OLD_UNIX}}}\n{{\"type\":\"block\",\"at\":{NEW_UNIX},\"edge\":\"NEWBLOCK\"}}\n{{\"type\":\"scored\",\"key\":\"NEWSCORE\",\"from\":0,\"at\":{NEW_UNIX}}}\n"
            ),
        ),
    ];
    for (rel, text) in &files {
        put(home, rel, text);
    }
    // Monthly archives wholly before the period, and the old month of the
    // usage ledger.
    put(
        home,
        "agent-bus/buses/b/internal.jsonl-2026-09",
        &format!("{}\n", bus("2026-09-10T00:00:00Z", "OLDARCHIVE")),
    );
    put(
        home,
        "foremain/usage/ledger-2026-09.jsonl",
        "{\"ts\":\"2026-09-10T00:00:00Z\",\"session\":\"OLDLEDGER\"}\n",
    );
    files.iter().map(|(r, _)| *r).collect()
}

fn all_text(home: &Path) -> String {
    let mut out = String::new();
    let mut stack = vec![home.join("state")];
    while let Some(d) = stack.pop() {
        for e in fs::read_dir(&d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else {
                out.push_str(&fs::read_to_string(&p).unwrap_or_default());
            }
        }
    }
    out
}

const OLD_MARKS: &[&str] = &[
    "OLDBUS",
    "OLDTEAM",
    "OLDAUDIT",
    "OLDLOG",
    "OLDDELIVER",
    "OLDPHONE",
    "OLDHOP",
    "OLDSPOOL",
    "OLDRES",
    "OLDLENS",
    "OLDBLOCK",
    "OLDSCORE",
    "OLDARCHIVE",
    "OLDLEDGER",
];
const NEW_MARKS: &[&str] = &[
    "NEWBUS",
    "NEWTEAM",
    "NEWAUDIT",
    "NEWLOG",
    "NEWDELIVER",
    "NEWPHONE",
    "NEWHOP",
    "NEWSPOOL",
    "NEWRES",
    "NEWLENS",
    "NEWBLOCK",
    "NEWSCORE",
    "NEWUSAGE",
];

#[test]
fn nothing_older_than_the_period_remains_in_any_store() {
    let t = tempfile::tempdir().unwrap();
    let home = t.path();
    fixture(home);

    // No period: nothing happens.
    let o = run(home, &["retention", "--now", NOW, "--apply"]);
    assert!(o.status.success());
    assert!(String::from_utf8_lossy(&o.stdout).contains("no period set"));
    for m in OLD_MARKS {
        assert!(all_text(home).contains(m), "{m} removed with no period");
    }

    // A dry run lists every store with old lines and changes nothing.
    let before = all_text(home);
    let o = run(home, &["retention", "--days", "30", "--now", NOW, "--json"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    let changed: Vec<&str> = v["files"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["action"] != "keep")
        .map(|f| f["path"].as_str().unwrap())
        .collect();
    assert_eq!(changed.len(), 13, "{changed:?}");
    assert_eq!(all_text(home), before, "a dry run changed a store");

    // From the user config, applied.
    fs::create_dir_all(home.join("config/foremain")).unwrap();
    fs::write(
        home.join("config/foremain/config.yaml"),
        "retention:\n  days: 30\n",
    )
    .unwrap();
    let o = run(home, &["retention", "--now", NOW, "--apply"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let after = all_text(home);
    for m in OLD_MARKS {
        assert!(
            !after.contains(m),
            "{m} is older than the period and remains"
        );
    }
    for m in NEW_MARKS {
        assert!(
            after.contains(m),
            "{m} is inside the period and was removed"
        );
    }
    assert!(
        !home
            .join("state/agent-bus/buses/b/internal.jsonl-2026-09")
            .exists()
    );
    assert!(
        !home
            .join("state/foremain/usage/ledger-2026-09.jsonl")
            .exists()
    );

    // A second run finds nothing to do.
    let o = run(home, &["retention", "--now", NOW, "--json"]);
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert!(
        v["files"]
            .as_array()
            .unwrap()
            .iter()
            .all(|f| f["action"] == "keep")
    );
}

/// The `retention.run` lines of `audit.jsonl`.
fn retention_runs(home: &Path) -> Vec<serde_json::Value> {
    fs::read_to_string(home.join("state/foremain/audit.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .filter(|v| v["kind"] == "retention.run")
        .collect()
}

/// Design 39.10: a period in the team directory this machine applied is
/// enforced by the keeper once a day, the shorter of the team's and the
/// person's period wins, and every applied run writes one audit line with
/// the lines removed per store.
#[test]
fn the_team_s_period_is_enforced_daily_by_the_keeper_with_one_audit_line_per_run() {
    let t = tempfile::tempdir().unwrap();
    let home = t.path();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        .cast_signed();
    let ts = |days_ago: i64| {
        foremain_core::time::Timestamp::from_unix(now - days_ago * 86_400).to_string()
    };
    let bus = |at: &str, msg: &str| {
        format!(
            r#"{{"v":2,"id":"01J{msg}","ts":"{at}","level":"info","msg":"{msg}","ns":"internal","bus":"b","owner":"o","party":"p","session_id":"s"}}"#
        )
    };
    put(
        home,
        "agent-bus/buses/b/internal.jsonl",
        &format!("{}\n{}\n", bus(&ts(60), "OLDBUS"), bus(&ts(1), "NEWBUS")),
    );
    put(
        home,
        "foremain/deliver.log",
        &format!("{} OLDDELIVER\n{} NEWDELIVER\n", ts(60), ts(1)),
    );
    // The person keeps 90 days; the team, 30.
    fs::create_dir_all(home.join("config/foremain/converged/team")).unwrap();
    fs::write(
        home.join("config/foremain/config.yaml"),
        "retention:\n  days: 90\n",
    )
    .unwrap();
    fs::write(
        home.join("config/foremain/converged/team/directory.json"),
        serde_json::json!({
            "schema_version": 1, "team": "acme", "admins": [], "people": [],
            "machines": [], "spaces": [], "retention": {"days": 30}
        })
        .to_string(),
    )
    .unwrap();

    let o = run(home, &["retention", "--json"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["days"], 30);
    assert_eq!(v["source"], "team directory");
    assert!(
        retention_runs(home).is_empty(),
        "a dry run wrote an audit line"
    );

    let keeper = || {
        let o = run(
            home,
            &["sessions", "keeper", "run", "--once", "--terminal", "tmux"],
        );
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    };
    keeper();
    let text = all_text(home);
    for m in ["OLDBUS", "OLDDELIVER"] {
        assert!(!text.contains(m), "{m} is older than the team's period");
    }
    for m in ["NEWBUS", "NEWDELIVER"] {
        assert!(text.contains(m), "{m} is inside the period and was removed");
    }
    let runs = retention_runs(home);
    assert_eq!(runs.len(), 1, "{runs:?}");
    let r = &runs[0];
    assert_eq!(r["days"], 30);
    assert_eq!(r["source"], "team directory");
    assert_eq!(r["removed_lines"], 2);
    let store = |p: &str| {
        r["stores"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["path"] == p)
            .unwrap_or_else(|| panic!("{p} not in {r}"))["removed_lines"]
            .clone()
    };
    assert_eq!(store("agent-bus/buses/b/internal.jsonl"), 1);
    assert_eq!(store("foremain/deliver.log"), 1);
    assert!(
        !r.to_string().contains("NEWBUS"),
        "the audit line carries no text"
    );

    // Once a day: a second pass the same day does not run again.
    keeper();
    assert_eq!(retention_runs(home).len(), 1);

    // A run by hand is a run: one more line.
    let o = run(home, &["retention", "--apply"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(retention_runs(home).len(), 2);
}
