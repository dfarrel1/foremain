//! The first screen's captures: the real `foremain` binary, built from this
//! tree, run in a tmux pane against fixture data, and the pane copied with
//! its colours.
//!
//! The fixture is a temporary home directory written here:
//! - three computers, `host-a` (this one), `host-b` and `host-c`, with
//!   neutral repository and track names;
//! - `host-a`'s own session: a Codex CLI session in foremAIn's session
//!   registry, with its rollout file;
//! - `host-b` and `host-c`: the `top --json` documents those computers
//!   would print, read through an `ssh` stand-in on `PATH` that runs the
//!   configured command here instead of over the network;
//! - one bus, `team`, with requests, an acknowledgement, a decision and
//!   status lines in the bus wire format.
//!
//! Times are written relative to the moment of the capture, so the ages the
//! screen shows are the ones the fixture describes.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::{ansi, page, root};

/// The pane sizes: `top` fits the first screen's stage, `bus watch` a full-width band.
const TOP_SIZE: (u16, u16) = (96, 23);
const WATCH_SIZE: (u16, u16) = (132, 16);

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0))
}

/// Seconds since the epoch as RFC 3339 UTC (civil-from-days, no dependencies).
fn rfc3339(t: i64) -> String {
    let days = t.div_euclid(86_400);
    let secs = t.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        secs / 3600,
        (secs / 60) % 60,
        secs % 60
    )
}

fn write(path: &Path, text: &str) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))
}

/// One session row of a `top --json` document.
#[allow(clippy::too_many_arguments)]
fn row(
    machine: &str,
    harness: &str,
    id: &str,
    label: &str,
    state: &str,
    cwd: &str,
    ago: i64,
    said: &str,
    account: &str,
    t: i64,
) -> String {
    let account = if account.is_empty() {
        String::new()
    } else {
        format!(",\"account\":\"{account}\"")
    };
    format!(
        "{{\"machine\":\"{machine}\",\"harness\":\"{harness}\",\"session_id\":\"{id}\",\"label\":\"{label}\",\
         \"state\":\"{state}\",\"named\":true,\"cwd\":\"{cwd}\",\"active\":{a},\"spoke\":{a},\
         \"last_prompt\":\"\",\"last_said\":\"{said}\",\"cpu\":0.0,\"rss\":0{account}}}",
        a = t - ago
    )
}

fn limit(name: &str, home: &str, used: f64, maxed: bool, resets: &str, t: i64) -> String {
    format!(
        "{{\"harness\":\"claude-code\",\"account\":\"{name}@example.com\",\"home\":\"{home}\",\"sessions\":[],\
         \"name\":\"{name}\",\"usage_at\":{t},\"limits\":[{{\"name\":\"week\",\"used_percent\":{used:.1},\
         \"maxed\":{maxed},\"resets\":\"{resets}\",\"seen_at\":{t}}}]}}"
    )
}

/// Write the fixture home under `dir`; returns the environment to run in.
fn fixture(dir: &Path, t: i64) -> Result<Vec<(String, String)>, String> {
    let home = dir.join("home");
    let config = home.join(".config");
    let state = home.join(".local/state");
    let bin = dir.join("bin");
    let docs = dir.join("docs");

    // The ssh stand-in: run the configured command here.
    write(
        &bin.join("ssh"),
        "#!/bin/sh\n# fixture: run the remote command on this computer\nfor a; do last=$a; done\nexec sh -c \"$last\"\n",
    )?;
    let mut perm = fs::metadata(bin.join("ssh"))
        .map_err(|e| e.to_string())?
        .permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut perm, 0o755);
    fs::set_permissions(bin.join("ssh"), perm).map_err(|e| e.to_string())?;

    write(&config.join("agent-bus/config.yaml"), "machine: host-a\n")?;
    write(
        &config.join("foremain/config.yaml"),
        &format!(
            "sessions:\n  machines: [host-b, host-c]\n  accounts: false\n  remote_cmd:\n    host-b: cat {b}\n    host-c: cat {c}\n",
            b = docs.join("host-b.json").display(),
            c = docs.join("host-c.json").display()
        ),
    )?;

    // host-a: a Codex CLI session in the registry, with its rollout.
    let id = "0193a1b2-c3d4-7e8f-9a0b-1c2d3e4f5a6b";
    write(
        &state.join(format!("foremain/sessions/codex-{id}.json")),
        &format!(
            "{{\"schema_version\":1,\"harness\":\"codex\",\"session_id\":\"{id}\",\"state\":\"working\",\
             \"repo\":\"/work/src/example.com/acme/widgets\",\"worktree\":\"/work/src/example.com/acme/widgets-wt-parser\",\
             \"track\":\"parser\",\"last_event\":\"tool.before\",\"started_at\":\"{s}\",\"last_activity\":\"{l}\"}}\n",
            s = rfc3339(t - 1500),
            l = rfc3339(t - 15)
        ),
    )?;
    let started = rfc3339(t - 1500);
    let day = &started[..10];
    let stamp = started[..19].replace(':', "-");
    let rollout = [
        format!(
            "{{\"timestamp\":\"{started}\",\"type\":\"session_meta\",\"payload\":{{\"id\":\"{id}\",\"timestamp\":\"{started}\",\
             \"cwd\":\"/work/src/example.com/acme/widgets-wt-parser\",\"originator\":\"codex_cli_rs\",\"cli_version\":\"0.167.0\"}}}}"
        ),
        format!(
            "{{\"timestamp\":\"{}\",\"type\":\"event_msg\",\"payload\":{{\"type\":\"user_message\",\"message\":\"rewrite the tokenizer for the widget grammar\",\"kind\":\"plain\"}}}}",
            rfc3339(t - 1490)
        ),
        format!(
            "{{\"timestamp\":\"{}\",\"type\":\"response_item\",\"payload\":{{\"type\":\"message\",\"role\":\"assistant\",\
             \"content\":[{{\"type\":\"output_text\",\"text\":\"Tokenizer rewritten; 48 of 52 grammar tests pass. Fixing error spans.\"}}]}}}}",
            rfc3339(t - 15)
        ),
    ]
    .join("\n");
    write(
        &home.join(format!(
            ".codex/sessions/{}/{}/{}/rollout-{stamp}-{id}.jsonl",
            &day[..4],
            &day[5..7],
            &day[8..10]
        )),
        &(rollout + "\n"),
    )?;

    // host-b: Claude Code sessions on two accounts, one used up.
    let w = "/srv/src/example.com/acme";
    let b = [
        row(
            "host-b",
            "claude-code",
            "rel",
            "release 1.4",
            "ask",
            &format!("{w}/widgets"),
            300,
            "Shall I push track/release-1.4? Two signed commits, CI green.",
            "default",
            t,
        ),
        row(
            "host-b",
            "claude-code",
            "integ",
            "integration-suite",
            "busy",
            &format!("{w}/widgets"),
            40,
            "Suite 3 of 5 running: 41 of 60 cases green.",
            "default",
            t,
        ),
        row(
            "host-b",
            "claude-code",
            "login",
            "fix-login-redirect",
            "idle",
            &format!("{w}/gadgets"),
            900,
            "Fixed the redirect loop in auth.rs; 212 tests pass.",
            "default",
            t,
        ),
        row(
            "host-b",
            "claude-code",
            "fz",
            "Widget fuzzing",
            "idle",
            &format!("{w}/widgets"),
            1200,
            "Fuzzed 10k inputs, no crash.",
            "team",
            t,
        ),
        row(
            "host-b",
            "claude-code",
            "ds",
            "Schema review",
            "idle",
            &format!("{w}/widgets"),
            1500,
            "Reviewed the v2 schema.",
            "team",
            t,
        ),
    ];
    write(
        &docs.join("host-b.json"),
        &format!(
            "{{\"schema_version\":1,\"machine\":\"host-b\",\"sessions\":[{}],\"accounts\":{{\"schema\":\"accounts.v1\",\
             \"machine\":\"host-b\",\"collected_at\":{t},\"accounts\":[{},{}]}},\"buses\":[]}}\n",
            b.join(","),
            limit(
                "default",
                "/srv/dev/.claude",
                31.0,
                false,
                "Dec 8, 11:59pm (UTC)",
                t - 240
            ),
            limit(
                "team",
                "/srv/dev/.claude-acct-team",
                100.0,
                true,
                "Dec 4, 3:59am (UTC)",
                t - 240
            ),
        ),
    )?;

    // host-c: pi and Hermes sessions.
    let c = [
        row(
            "host-c",
            "pi",
            "pi-docs",
            "docs-sweep",
            "busy",
            &format!("{w}/gadgets"),
            25,
            "Rewrote 6 of 9 pages; links checked.",
            "",
            t,
        ),
        row(
            "host-c",
            "hermes",
            "hm-bench",
            "benchmarks",
            "idle",
            &format!("{w}/widgets"),
            600,
            "Benchmarks done: parse 1.8x faster than main.",
            "",
            t,
        ),
    ];
    write(
        &docs.join("host-c.json"),
        &format!(
            "{{\"schema_version\":1,\"machine\":\"host-c\",\"sessions\":[{}],\"buses\":[]}}\n",
            c.join(",")
        ),
    )?;

    // The bus: version 2 wire lines, as the bus writes them.
    let line = |n: u32,
                ago: i64,
                level: &str,
                topic: &str,
                msg: &str,
                host: &str,
                provider: &str,
                sid: &str,
                extra: &str| {
        format!(
            "{{\"v\":2,\"id\":\"01KA00000000000000000000{n:02}\",\"ts\":\"{}\",\"level\":\"{level}\",\"topic\":\"{topic}\",\
             \"msg\":\"{msg}\",\"ns\":\"internal\",\"bus\":\"team\",\"host\":\"{host}\",\"provider\":\"{provider}\",\
             \"session_id\":\"{sid}\"{extra}}}",
            rfc3339(t - ago)
        )
    };
    let a = "aaaaaaaa-1111-4111-8111-111111111111";
    let bb = "bbbbbbbb-2222-4222-8222-222222222222";
    let cc = "cccccccc-3333-4333-8333-333333333333";
    let dd = "dddddddd-4444-4444-8444-444444444444";
    let bus = [
        line(1, 3300, "info", "update", "starting the tokenizer rewrite", "host-a", "codex", a, ",\"track\":\"parser\""),
        line(2, 3000, "info", "update", &format!("TO session {bb}: can you run the integration suite on host-b?"), "host-a", "codex", a, ",\"track\":\"parser\""),
        line(3, 2940, "info", "ack", &format!("TO session {a}: ACK {}", rfc3339(t - 3000)), "host-b", "claude-code", bb,
             &format!(",\"to\":[\"session:{a}\"],\"ref\":\"{}\",\"ref_id\":\"01KA0000000000000000000002\"", rfc3339(t - 3000))),
        line(4, 1800, "info", "update", &format!("TO session {cc}: REQUEUE #412 after the rebase"), "host-b", "claude-code", bb, ""),
        line(5, 1500, "info", "owner-ruling", "keep the version 1 schema readable until 2.0", "host-a", "codex", a, ",\"track\":\"parser\""),
        line(6, 1440, "info", "update", &format!("TO session {a}: suite 3 of 5 green"), "host-b", "claude-code", bb, ""),
        line(7, 600, "info", "update", &format!("TO session {a}: docs build is green on track/docs-sweep"), "host-c", "pi", dd, ",\"track\":\"docs-sweep\""),
        line(8, 300, "warn", "update", "release 1.4, for the operator: pick Friday or Monday", "host-b", "claude-code", bb, ""),
    ]
    .join("\n");
    write(
        &state.join("agent-bus/buses/team/internal.jsonl"),
        &(bus + "\n"),
    )?;

    let path = format!("{}:/usr/bin:/bin:/usr/sbin:/sbin", bin.display());
    Ok(vec![
        ("PATH".into(), path),
        ("HOME".into(), home.display().to_string()),
        ("XDG_CONFIG_HOME".into(), config.display().to_string()),
        ("XDG_STATE_HOME".into(), state.display().to_string()),
        ("TERM".into(), "tmux-256color".into()),
        ("LANG".into(), "C.UTF-8".into()),
        ("LC_ALL".into(), "C.UTF-8".into()),
        ("FOREMAIN_ACCOUNTS".into(), "off".into()),
        ("TZ".into(), "UTC".into()),
    ])
}

/// Run `args` in a detached tmux pane of `size`, wait, and copy the pane with colours.
fn tmux_capture(
    socket: &str,
    env: &[(String, String)],
    args: &[&str],
    size: (u16, u16),
) -> Result<String, String> {
    let tmux = |a: &[&str]| -> Result<String, String> {
        let o = Command::new("tmux")
            .args(["-L", socket, "-f", "/dev/null"])
            .args(a)
            .output()
            .map_err(|e| format!("tmux: {e} (install tmux to regenerate the captures)"))?;
        if o.status.success() {
            Ok(String::from_utf8_lossy(&o.stdout).into_owned())
        } else {
            Err(format!(
                "tmux {}: {}",
                a.join(" "),
                String::from_utf8_lossy(&o.stderr).trim()
            ))
        }
    };
    let mut cmd: Vec<String> = vec!["env".into(), "-i".into()];
    cmd.extend(env.iter().map(|(k, v)| format!("{k}={v}")));
    cmd.extend(args.iter().map(|s| (*s).to_owned()));
    let (x, y) = (size.0.to_string(), size.1.to_string());
    let mut new: Vec<&str> = vec!["new-session", "-d", "-s", "cap", "-x", &x, "-y", &y];
    new.extend(cmd.iter().map(String::as_str));
    tmux(&new)?;
    // The views draw on start and every second; give them time to read every computer.
    std::thread::sleep(Duration::from_secs(4));
    let out = tmux(&["capture-pane", "-p", "-e", "-t", "cap"]);
    let _ = tmux(&["kill-server"]);
    out
}

pub fn run(bin: Option<PathBuf>) -> Result<(), String> {
    let root = root();
    let bin = match bin {
        Some(b) => b,
        None => {
            let st = Command::new("cargo")
                .args(["build", "--quiet", "--locked", "-p", "foremain"])
                .current_dir(&root)
                .status()
                .map_err(|e| format!("cargo: {e}"))?;
            if !st.success() {
                return Err("cargo build -p foremain failed".into());
            }
            root.join("target/debug/foremain")
        }
    };
    let bin = fs::canonicalize(&bin).map_err(|e| format!("{}: {e}", bin.display()))?;
    let version = Command::new(&bin)
        .arg("--version")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .map_err(|e| format!("{}: {e}", bin.display()))?;
    let dir = std::env::temp_dir().join(format!("foremain-site-capture-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let t = now();
    let env = fixture(&dir, t)?;
    let socket = format!("foremain-site-{}", std::process::id());
    let b = bin.display().to_string();
    let top = tmux_capture(&socket, &env, &[&b, "top"], TOP_SIZE);
    let watch = tmux_capture(&socket, &env, &[&b, "bus", "watch"], WATCH_SIZE);
    let _ = fs::remove_dir_all(&dir);
    let (top, watch) = (top?, watch?);
    let stamp = rfc3339(t);
    let mut html = page::read()?;
    for (name, screen, size) in [("top", &top, TOP_SIZE), ("watch", &watch, WATCH_SIZE)] {
        let body = ansi::to_html(screen);
        if body.trim().is_empty() {
            return Err(format!("the {name} capture is empty"));
        }
        let note = format!(
            "<!-- {version}, {}x{} pane, {stamp}; regenerate: cargo run --manifest-path site/tools/Cargo.toml -- capture -->",
            size.0, size.1
        );
        html = page::replace_between(&html, &format!("capture:{name}"), &format!("{note}{body}"))?;
    }
    // Behind the first screen, faint: the Claude Code plugin's hook wiring, from the tree.
    let hooks = fs::read_to_string(root.join("adapters/claude-code/plugin/hooks/hooks.json"))
        .map_err(|e| format!("adapters/claude-code/plugin/hooks/hooks.json: {e}"))?;
    let head: Vec<&str> = hooks.lines().take(44).collect();
    let bg = head
        .join("\n")
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    html = page::replace_between(&html, "bgcode", &bg)?;
    page::write(&html)?;
    crate::copy_watch(&html)?;
    println!(
        "capture: wrote the top and bus watch captures into site/index.html and site/{} ({version}, {stamp})",
        crate::WATCH_COPY
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn rfc3339_known_points() {
        assert_eq!(super::rfc3339(0), "1970-01-01T00:00:00Z");
        assert_eq!(super::rfc3339(1_800_000_000), "2027-01-15T08:00:00Z");
    }
}
