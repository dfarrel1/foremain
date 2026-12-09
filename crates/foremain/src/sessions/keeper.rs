//! The session keeper and Overwatch (design 8.1, 13.1).
//!
//! The keeper is a user unit (launchd on macOS, systemd on Linux) that runs
//! `foremain sessions keeper run`: every 5 seconds it puts recorded tab names
//! back, reopens Overwatch only while it is enabled (at most once every 2
//! minutes), and every 5 minutes publishes session summaries when a bus is
//! configured; every 3 minutes it posts `foremain status` to that bus when
//! a line changed (design 25.5). Once a day, at `review.inchworm.at`, it starts
//! `foremain review inchworm` (design 15.10); with
//! `team.membership_check: on` it checks the team's members against its
//! organization (design 39.9), and while a retention period is set it runs
//! `foremain retention --apply` once a day (design 39.10). It is not
//! installed until a
//! person installs it, and is never started as a side effect of another
//! command (review finding L3).
//!
//! Overwatch is one supervising session of the person's chosen harness,
//! working from `${XDG_STATE_HOME}/foremain/overwatch`. It is off until
//! `overwatch enable`; `disable` always wins.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use foremain_core::recover;

use super::ctx::Ctx;
use super::terminal::{Tab, Terminal};
use crate::hook::state;

/// The launchd label.
pub const LAUNCHD_LABEL: &str = "foremain.sessions-keeper";
/// The systemd user unit.
pub const SYSTEMD_UNIT: &str = "foremain-sessions-keeper.service";
/// Overwatch's tab name.
pub const OVERWATCH_TAB: &str = "◉ OVERWATCH";

/// The prompt Overwatch starts with.
pub const OVERWATCH_PROMPT: &str = "You are Overwatch for this person's agent sessions. Watch the needs-you queue (`foremain asks list`) and the work map (`foremain map`), and the session view (`foremain top --json`). Point out asks that wait, sessions that are stuck or duplicate each other, and what needs the person next. Do not answer asks on the person's behalf and do not change other sessions' work.";

/// A unit file and the commands that load, unload and inspect it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unit {
    /// Where it goes.
    pub path: PathBuf,
    /// Its text.
    pub text: String,
    /// Load and start.
    pub start: Vec<Vec<String>>,
    /// Stop and unload.
    pub stop: Vec<Vec<String>>,
    /// Success means running.
    pub status: Vec<String>,
}

fn xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// A systemd argument: bare when it needs no quoting.
fn sd_arg(s: &str) -> String {
    if !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./:=".contains(c))
    {
        s.to_owned()
    } else {
        sd_quote(s)
    }
}

fn sd_quote(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// What a user unit runs: the foremain binary with `args`, under a launchd
/// label or a systemd unit name.
#[derive(Debug, Clone)]
pub struct UnitSpec<'a> {
    /// The launchd label.
    pub label: &'a str,
    /// The systemd user unit's file name.
    pub systemd: &'a str,
    /// Arguments after the binary.
    pub args: &'a [&'a str],
    /// The systemd description.
    pub description: &'a str,
    /// Where standard error goes.
    pub log: PathBuf,
}

/// The keeper unit for `bin` (the foremain binary).
pub fn unit(ctx: &Ctx, macos: bool, bin: &Path, uid: u32) -> Unit {
    user_unit(
        ctx,
        macos,
        bin,
        uid,
        &UnitSpec {
            label: LAUNCHD_LABEL,
            systemd: SYSTEMD_UNIT,
            args: &["sessions", "keeper", "run"],
            description: "foremAIn session keeper (tab names, opt-in Overwatch, session summaries)",
            log: ctx.state.join("sessions-keeper.log"),
        },
    )
}

/// A launchd agent (macOS) or systemd user unit that runs `bin` with
/// `spec.args`, restarted on failure.
#[allow(clippy::format_collect)]
pub fn user_unit(ctx: &Ctx, macos: bool, bin: &Path, uid: u32, spec: &UnitSpec<'_>) -> Unit {
    let log = &spec.log;
    let (label, systemd) = (spec.label, spec.systemd);
    let passed: Vec<(&str, String)> = ["XDG_CONFIG_HOME", "XDG_STATE_HOME", "PATH"]
        .into_iter()
        .filter_map(|k| ctx.env.get(k).map(|v| (k, v.to_owned())))
        .collect();
    let b = bin.display().to_string();
    if macos {
        let envs: String = passed
            .iter()
            .map(|(k, v)| format!("\t\t<key>{k}</key>\n\t\t<string>{}</string>\n", xml(v)))
            .collect();
        let env_block = if envs.is_empty() {
            String::new()
        } else {
            format!("\t<key>EnvironmentVariables</key>\n\t<dict>\n{envs}\t</dict>\n")
        };
        let text = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n\t<key>Label</key>\n\t<string>{}</string>\n\t<key>ProgramArguments</key>\n\t<array>\n\t\t<string>{}</string>\n{}\t</array>\n{env_block}\t<key>RunAtLoad</key>\n\t<true/>\n\t<key>KeepAlive</key>\n\t<dict>\n\t\t<key>SuccessfulExit</key>\n\t\t<false/>\n\t</dict>\n\t<key>ThrottleInterval</key>\n\t<integer>30</integer>\n\t<key>StandardErrorPath</key>\n\t<string>{}</string>\n</dict>\n</plist>\n", // no-personal: allow (the plist DTD URL)
            xml(label),
            xml(&b),
            spec.args
                .iter()
                .map(|a| format!("\t\t<string>{}</string>\n", xml(a)))
                .collect::<String>(),
            xml(&log.display().to_string())
        );
        let domain = format!("gui/{uid}");
        let path = ctx
            .home
            .join("Library/LaunchAgents")
            .join(format!("{label}.plist"));
        Unit {
            start: vec![vec![
                "launchctl".into(),
                "bootstrap".into(),
                domain.clone(),
                path.display().to_string(),
            ]],
            stop: vec![vec![
                "launchctl".into(),
                "bootout".into(),
                format!("{domain}/{label}"),
            ]],
            status: vec![
                "launchctl".into(),
                "print".into(),
                format!("{domain}/{label}"),
            ],
            path,
            text,
        }
    } else {
        let envs: String = passed
            .iter()
            .map(|(k, v)| format!("Environment={}\n", sd_quote(&format!("{k}={v}"))))
            .collect();
        let text = format!(
            "[Unit]\nDescription={}\n\n[Service]\nExecStart={} {}\n{envs}Restart=on-failure\nRestartSec=30\nStandardError=append:{}\n\n[Install]\nWantedBy=default.target\n",
            spec.description,
            sd_quote(&b),
            spec.args
                .iter()
                .map(|a| sd_arg(a))
                .collect::<Vec<_>>()
                .join(" "),
            log.display()
        );
        let config = ctx
            .env
            .get("XDG_CONFIG_HOME")
            .filter(|s| s.starts_with('/'))
            .map_or_else(|| ctx.home.join(".config"), PathBuf::from);
        let sc = |a: &[&str]| -> Vec<String> {
            ["systemctl", "--user"]
                .iter()
                .chain(a.iter())
                .map(|s| (*s).to_owned())
                .collect()
        };
        Unit {
            path: config.join("systemd/user").join(systemd),
            text,
            start: vec![sc(&["daemon-reload"]), sc(&["enable", "--now", systemd])],
            stop: vec![sc(&["disable", "--now", systemd])],
            status: sc(&["is-active", "--quiet", systemd]),
        }
    }
}

/// Run a list of argv commands; the first failure is the error.
pub fn run_all(cmds: &[Vec<String>]) -> Result<(), String> {
    for c in cmds {
        let o = foremain_git::run(&c[0], &c[1..], None, Duration::from_secs(30));
        if !matches!(o, foremain_git::Outcome::Success(_)) {
            return Err(crate::tools::common::describe(&c.join(" "), &o));
        }
    }
    Ok(())
}

/// True when the status command succeeds.
pub fn running(u: &Unit) -> bool {
    matches!(
        foremain_git::run(&u.status[0], &u.status[1..], None, Duration::from_secs(10)),
        foremain_git::Outcome::Success(_)
    )
}

// ── Overwatch ──

fn enabled_path(ctx: &Ctx) -> PathBuf {
    ctx.keeper_dir().join("overwatch.enabled")
}

fn disabled_path(ctx: &Ctx) -> PathBuf {
    ctx.keeper_dir().join("overwatch.disabled")
}

fn pid_path(ctx: &Ctx) -> PathBuf {
    ctx.keeper_dir().join("overwatch.pid")
}

/// Overwatch's state as recorded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverwatchState {
    /// Enabled and not disabled since.
    pub enabled: bool,
    /// Explicitly disabled.
    pub disabled: bool,
    /// Its harness.
    pub harness: String,
    /// Start with the harness's permission-skipping flag (asked for at
    /// enable time).
    pub skip_permissions: bool,
}

/// Read Overwatch's state.
pub fn overwatch_state(ctx: &Ctx) -> OverwatchState {
    let disabled = disabled_path(ctx).exists();
    let rec = fs::read_to_string(enabled_path(ctx)).ok();
    let v: serde_json::Value = rec
        .as_deref()
        .and_then(|t| serde_json::from_str(t).ok())
        .unwrap_or_default();
    OverwatchState {
        enabled: !disabled && rec.is_some(),
        disabled,
        harness: v
            .get("harness")
            .and_then(|h| h.as_str())
            .map(str::to_owned)
            .or_else(|| ctx.config.overwatch_harness.clone())
            .unwrap_or_else(|| "claude-code".into()),
        skip_permissions: v
            .get("skip_permissions")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
    }
}

/// Enable Overwatch for `harness`.
pub fn enable(ctx: &Ctx, harness: &str, skip: bool) -> Result<(), String> {
    overwatch_argv(harness, skip)?;
    let _ = fs::remove_file(disabled_path(ctx));
    let rec = serde_json::json!({"harness": harness, "skip_permissions": skip, "at": foremain_core::session::rfc3339(ctx.now)});
    state::write_private(&enabled_path(ctx), rec.to_string().as_bytes()).map_err(|e| e.to_string())
}

/// Disable Overwatch; this always wins over an enable.
pub fn disable(ctx: &Ctx) -> Result<(), String> {
    let _ = fs::remove_file(enabled_path(ctx));
    state::write_private(
        &disabled_path(ctx),
        foremain_core::session::rfc3339(ctx.now).as_bytes(),
    )
    .map_err(|e| e.to_string())
}

/// Overwatch's start command for `harness`.
pub fn overwatch_argv(harness: &str, skip: bool) -> Result<Vec<String>, String> {
    let Some(launch) =
        foremain_adapters::Harness::parse(harness).and_then(|h| foremain_adapters::spec(h).launch)
    else {
        return Err(format!(
            "Overwatch in {harness} is {}\nwhy: foremAIn starts Overwatch in claude-code or codex so far\nfix: foremain sessions overwatch enable --harness claude-code",
            foremain_core::NOT_BUILT
        ));
    };
    let mut v = (launch.interactive)("overwatch");
    if skip {
        v.push(launch.skip_permissions.into());
    }
    v.push(OVERWATCH_PROMPT.into());
    Ok(v)
}

/// The Overwatch launcher: records its pid while the harness runs.
pub fn overwatch_script(ctx: &Ctx, argv: &[String]) -> String {
    let dir = ctx
        .config
        .overwatch_dir
        .clone()
        .unwrap_or_else(|| ctx.state.join("overwatch").display().to_string());
    let pid = pid_path(ctx).display().to_string();
    let base = recover::launcher_script(&dir, argv, None, None);
    // Turn cold start off for Overwatch and record the shell's pid while the
    // harness runs.
    base.replacen(
        &format!("cd {} || exit 1\n", recover::quote(&dir)),
        &format!(
            "export FOREMAIN_COLDSTART=off\nmkdir -p {d} && cd {d} || exit 1\necho $$ > {p}\n",
            d = recover::quote(&dir),
            p = recover::quote(&pid)
        ),
        1,
    )
    .replacen(
        "\nexec bash -l\n",
        &format!("\nrm -f {}\nexec bash -l\n", recover::quote(&pid)),
        1,
    )
}

/// Overwatch's harness runs now.
pub fn overwatch_running(ctx: &Ctx) -> bool {
    fs::read_to_string(pid_path(ctx))
        .ok()
        .and_then(|t| t.trim().parse::<i64>().ok())
        .is_some_and(|p| ctx.probe.alive(p))
}

/// Open Overwatch in a tab when it is not running.
pub fn overwatch_open(ctx: &Ctx, term: &dyn Terminal) -> Result<bool, String> {
    if overwatch_running(ctx) {
        return Ok(false);
    }
    let st = overwatch_state(ctx);
    let argv = overwatch_argv(&st.harness, st.skip_permissions)?;
    let script = ctx.launch_dir().join("overwatch.sh");
    state::write_private(&script, overwatch_script(ctx, &argv).as_bytes())
        .map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&script, fs::Permissions::from_mode(0o700))
            .map_err(|e| e.to_string())?;
    }
    ctx.remember_name("overwatch", OVERWATCH_TAB)
        .map_err(|e| e.to_string())?;
    term.open(&[Tab {
        script,
        name: OVERWATCH_TAB.into(),
    }])?;
    Ok(true)
}

/// The daily peripheral fleet check (design 30.6): when a day has passed
/// since the last, run it, and post one bus line only when a row that
/// matters is new.
fn fleet_once(ctx: &Ctx) {
    use crate::peripheral::fleet;
    if !fleet::due(fleet::load(&ctx.state).as_ref(), ctx.now) {
        return;
    }
    let run = match crate::peripheral::run_fleet(None, &[], None, true) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("keeper: peripheral fleet: {e}");
            return;
        }
    };
    let news: Vec<_> = run.new_matters.iter().collect();
    let Some(line) = fleet::bus_line(&run.state.reference, &news) else {
        return;
    };
    eprintln!("keeper: {line}");
    if let Some(bus) = ctx.config.bus.as_deref()
        && let Ok(opened) = foremain_bus::ops::open(&ctx.env, &ctx.home, Some(bus))
    {
        let o = foremain_bus::ops::PostOpts {
            level: "info".into(),
            topic: "peripheral".into(),
            msg: line,
            ..Default::default()
        };
        if let Err(e) = foremain_bus::ops::post(&opened.bus, &opened.identity, &o) {
            eprintln!("keeper: bus: {e}");
        }
    }
}

/// Requests to drive sessions here (design 42), when a bus is configured,
/// then the work graphs in `dag.graphs`, every `dag.every` (design 43).
fn drive_and_graph_pass(ctx: &Ctx, last_dag: &mut Option<Instant>) {
    if let Some(bus) = ctx.config.bus.as_deref() {
        for l in crate::drive_cmd::keeper_pass(&ctx.home, bus) {
            eprintln!("keeper: {l}");
        }
    }
    crate::dag::keeper_tick(ctx, last_dag);
}

/// The keeper loop. Never returns unless `once`.
pub fn run(
    ctx_fn: &dyn Fn() -> Result<Ctx, String>,
    term: &dyn Terminal,
    every: Duration,
    once: bool,
) -> Result<(), String> {
    let mut last_overwatch: Option<Instant> = None;
    let mut last_publish: Option<Instant> = None;
    let mut last_limits: Option<Instant> = None;
    let mut last_fleet: Option<Instant> = None;
    let mut last_resources: Option<Instant> = None;
    let mut last_review: Option<Instant> = None;
    let mut last_checkpoint: Option<Instant> = None;
    let mut last_dag: Option<Instant> = None;
    let mut last_status: Option<Instant> = None;
    let mut last_team: Option<Instant> = None;
    let mut last_retention: Option<Instant> = None;
    loop {
        match ctx_fn() {
            Ok(ctx) => {
                let names = ctx.tab_names();
                term.keep_names(&names);
                // Every 15 minutes, with sessions.checkpoint (36.4).
                if let Some(lines) = super::checkpoint::keeper_pass(&ctx, &mut last_checkpoint) {
                    for l in &lines {
                        eprintln!("keeper: {l}");
                    }
                }
                // Once after each boot, with sessions.restore_at_boot (36.3).
                if let Some(lines) = super::restore::keeper_pass(&ctx, term) {
                    for l in &lines {
                        eprintln!("keeper: {l}");
                    }
                }
                if overwatch_state(&ctx).enabled
                    && last_overwatch.is_none_or(|t| t.elapsed() >= Duration::from_secs(120))
                    && !overwatch_running(&ctx)
                {
                    last_overwatch = Some(Instant::now());
                    if let Err(e) = overwatch_open(&ctx, term) {
                        eprintln!("keeper: Overwatch: {e}");
                    }
                }
                drive_and_graph_pass(&ctx, &mut last_dag);
                if let Some(bus) = ctx.config.bus.clone()
                    && last_publish.is_none_or(|t| t.elapsed() >= Duration::from_secs(300))
                {
                    last_publish = Some(Instant::now());
                    if let Err(e) = super::recover::publish_once(&ctx, &bus, false) {
                        eprintln!("keeper: publish: {e}");
                    }
                }
                let words = super::limits::policy_words(
                    &crate::user_config::load(ctx.env.vars()).or_default(),
                );
                if words.iter().any(|w| w == "recover-limits")
                    && last_limits.is_none_or(|t| t.elapsed() >= Duration::from_secs(300))
                {
                    last_limits = Some(Instant::now());
                    match super::limits::recover_once(&ctx, &words) {
                        Ok(lines) => lines.iter().for_each(|l| eprintln!("keeper: {l}")),
                        Err(e) => eprintln!("keeper: limit recovery: {e}"),
                    }
                }
                if last_fleet.is_none_or(|t| t.elapsed() >= Duration::from_secs(600)) {
                    last_fleet = Some(Instant::now());
                    fleet_once(&ctx);
                }
                // This computer's headroom: gauges, and a warning when a
                // reading turns yellow or red (30.8).
                if last_resources.is_none_or(|t| t.elapsed() >= Duration::from_secs(300)) {
                    last_resources = Some(Instant::now());
                    if let Some(l) = crate::peripheral::resources::keeper_pass(&ctx) {
                        eprintln!("keeper: {l}");
                    }
                }
                // Status lines, posted to the bus only when one changes (25.5).
                if let Some(l) = crate::status_cmd::keeper_pass(&ctx, &mut last_status) {
                    eprintln!("keeper: {l}");
                }
                // The daily membership check (design 39.9), with
                // team.membership_check on, on an admin's machine.
                if last_team.is_none_or(|t| t.elapsed() >= Duration::from_secs(60)) {
                    last_team = Some(Instant::now());
                    for l in crate::team_cmd::keeper_pass(&ctx) {
                        eprintln!("keeper: {l}");
                    }
                }
                // Retention once a day while a period is set (design 39.10).
                if last_retention.is_none_or(|t| t.elapsed() >= Duration::from_secs(60)) {
                    last_retention = Some(Instant::now());
                    if let Some(l) = crate::retention_cmd::keeper_pass(&ctx) {
                        eprintln!("keeper: {l}");
                    }
                }
                // The daily review (design 15.10), when review.inchworm.at is set.
                if last_review.is_none_or(|t| t.elapsed() >= Duration::from_secs(60)) {
                    last_review = Some(Instant::now());
                    if let Some(l) = crate::review::keeper_pass(&ctx) {
                        eprintln!("keeper: {l}");
                    }
                }
            }
            Err(e) => eprintln!("keeper: {e}"),
        }
        if once {
            return Ok(());
        }
        std::thread::sleep(every);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overwatch_argv_is_opt_in_skip() {
        let a = overwatch_argv("claude-code", false).unwrap();
        assert!(!a.iter().any(|x| x.contains("dangerously")));
        assert!(
            overwatch_argv("claude-code", true)
                .unwrap()
                .contains(&"--dangerously-skip-permissions".to_owned())
        );
        assert!(overwatch_argv("pi", false).unwrap_err().contains("fix:"));
    }

    /// Every service unit foremAIn writes (abusd, keeper, serve, resource
    /// watch), for both managers, against
    /// `tests/fixtures/service-units.txt`. Refresh a deliberate change with
    /// `FOREMAIN_UPDATE_GOLDEN=1`.
    #[test]
    fn service_units_golden() {
        use foremain_bus::Env;
        use foremain_bus::service::{self, Manager};
        let env = Env::from_pairs([
            ("HOME", "/h"),
            ("XDG_CONFIG_HOME", "/c"),
            ("XDG_STATE_HOME", "/s"),
            ("PATH", "/usr/bin:/bin"),
        ]);
        let ctx = Ctx {
            home: PathBuf::from("/h"),
            state: PathBuf::from("/s/foremain"),
            env: env.clone(),
            now: 0,
            machine: "m".into(),
            config: super::super::ctx::SessionsConfig::default(),
            probe: Box::new(super::super::ctx::System),
        };
        let bin = Path::new("/opt/fore main/foremain");
        let mut out = String::new();
        for (macos, mgr, name) in [
            (false, Manager::Systemd, "systemd"),
            (true, Manager::Launchd, "launchd"),
        ] {
            let units = [
                ("abusd", {
                    let u = service::unit(&env, mgr, Path::new("/opt/a&b/abusd"), "501").unwrap();
                    Unit {
                        path: u.path,
                        text: u.text,
                        start: u.start,
                        stop: u.stop,
                        status: u.status,
                    }
                }),
                ("keeper", unit(&ctx, macos, bin, 501)),
                (
                    "serve",
                    user_unit(
                        &ctx,
                        macos,
                        bin,
                        501,
                        &UnitSpec {
                            label: "foremain.serve",
                            systemd: "foremain-serve.service",
                            args: &["serve"],
                            description: "foremAIn phone page (foremain serve)",
                            log: PathBuf::from("/s/foremain/serve/serve.log"),
                        },
                    ),
                ),
                (
                    "resources watch",
                    user_unit(
                        &ctx,
                        macos,
                        bin,
                        501,
                        &UnitSpec {
                            label: crate::peripheral::WATCH_LABEL,
                            systemd: crate::peripheral::WATCH_UNIT,
                            args: &["peripheral", "resources", "watch"],
                            description: "foremAIn resource watch (headroom warnings, build machine readings)",
                            log: ctx.state.join("resources-watch.log"),
                        },
                    ),
                ),
            ];
            for (what, u) in units {
                let argv = |v: &[String]| v.join(" ");
                out.push_str(&format!(
                    "== {what} ({name})\npath: {}\nstart: {}\nstop: {}\nstatus: {}\n{}",
                    u.path.display(),
                    u.start
                        .iter()
                        .map(|c| argv(c))
                        .collect::<Vec<_>>()
                        .join(" ; "),
                    u.stop
                        .iter()
                        .map(|c| argv(c))
                        .collect::<Vec<_>>()
                        .join(" ; "),
                    argv(&u.status),
                    u.text
                ));
            }
        }
        // The plist DTD URL is the same in every agent; a token keeps it out
        // of the fixture.
        let out = out.replace(
            "http://www.apple.com/DTDs/PropertyList-1.0.dtd", // no-personal: allow (the plist DTD URL)
            "<plist-dtd>",
        );
        let golden = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/service-units.txt");
        if std::env::var_os("FOREMAIN_UPDATE_GOLDEN").is_some() {
            fs::write(&golden, &out).unwrap();
        }
        let want = fs::read_to_string(&golden).unwrap_or_else(|e| {
            panic!(
                "{}: {e}; run with FOREMAIN_UPDATE_GOLDEN=1",
                golden.display()
            )
        });
        assert_eq!(
            out, want,
            "run with FOREMAIN_UPDATE_GOLDEN=1 to accept a deliberate change"
        );
    }
}
