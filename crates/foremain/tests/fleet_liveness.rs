//! Fleet liveness end to end (design 27.8): `sessions publish` posts a
//! heartbeat to the bus, and `top` on another computer shows the publisher
//! live, then severed once it has been silent past `sessions.severed_after`,
//! with its last rows labelled as a frozen snapshot. Two computers are two
//! homes sharing one bus directory; the silence is a short threshold.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};
use std::time::Duration;

const BIN: &str = env!("CARGO_BIN_EXE_foremain");

fn cmd(home: &Path) -> Command {
    let mut c = Command::new(BIN);
    c.env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", home)
        .env("XDG_STATE_HOME", home.join("state"))
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("FOREMAIN_ACCOUNTS", "off");
    c
}

fn run(home: &Path, args: &[&str]) -> Output {
    cmd(home).args(args).output().unwrap()
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

fn config(home: &Path, body: &str) {
    let dir = home.join("config/foremain");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("config.yaml"), body).unwrap();
    // This computer's name is the bus config's `machine:`.
    let bus = home.join("config/agent-bus");
    fs::create_dir_all(&bus).unwrap();
    fs::write(bus.join("config.yaml"), "machine: host-a\n").unwrap();
}

#[test]
fn publish_posts_a_heartbeat_and_a_silent_computer_turns_severed() {
    let t = tempfile::tempdir().unwrap();
    let home = t.path();
    config(home, "sessions:\n  bus: team\n");

    // host-a publishes: a heartbeat goes out even with no sessions.
    let p = run(home, &["sessions", "publish", "--bus", "team"]);
    assert!(p.status.success(), "{}", text(&p));
    let tail = run(
        home,
        &[
            "bus",
            "tail",
            "--bus",
            "team",
            "--topic",
            "heartbeat",
            "--format",
            "json",
        ],
    );
    assert!(tail.status.success(), "{}", text(&tail));
    let beats: Vec<serde_json::Value> = String::from_utf8_lossy(&tail.stdout)
        .lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .filter_map(|e| serde_json::from_str(e["msg"].as_str()?).ok())
        .collect();
    assert_eq!(beats.len(), 1, "{}", text(&tail));
    assert_eq!(beats[0]["schema"], "fleet.heartbeat.v1");
    assert_eq!(beats[0]["machine"], "host-a");

    // host-b, with a session, publishes on the same bus (posted here as
    // host-b would post them), then goes silent.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let at = foremain_core::time::Timestamp::from_unix(i64::try_from(now).unwrap()).to_string();
    let beat = serde_json::json!({
        "schema": "fleet.heartbeat.v1", "machine": "host-b", "at": now, "sessions": 1,
    })
    .to_string();
    let summary = serde_json::json!({
        "schema_version": 1, "harness": "codex", "session_id": "b-sess-1",
        "name": "billing on host-b", "state": "working", "machine": "host-b",
        "last_activity": at, "spoke_at": at,
    })
    .to_string();
    for (topic, msg) in [("heartbeat", &beat), ("session", &summary)] {
        let o = run(
            home,
            &[
                "bus", "post", "--bus", "team", "info", msg, "--topic", topic, "--force",
            ],
        );
        assert!(o.status.success(), "{}", text(&o));
    }

    // host-a's top, with host-b in the fleet and a 2 s threshold.
    config(
        home,
        "sessions:\n  bus: team\n  machines: [host-b, spare]\n  severed_after: 2s\n",
    );
    let once = |home: &Path| {
        let o = run(home, &["top", "--once", "--width", "200", "--hosts", ""]);
        assert!(o.status.success(), "{}", text(&o));
        String::from_utf8_lossy(&o.stdout).into_owned()
    };
    let live = once(home);
    assert!(live.contains("billing on host-b"), "{live}");
    assert!(
        !live.contains("SEVERED") && !live.contains("frozen snapshot"),
        "{live}"
    );
    assert!(
        live.contains("▌spare") && live.contains("not heard yet"),
        "{live}"
    );

    std::thread::sleep(Duration::from_secs(4));
    let severed = once(home);
    assert!(severed.contains("SEVERED · frozen snapshot, "), "{severed}");
    let row = severed
        .lines()
        .find(|l| l.contains("billing on host-b"))
        .unwrap_or_else(|| panic!("host-b's last row is gone:\n{severed}"));
    assert!(row.contains("[frozen snapshot, "), "{row}");
}
