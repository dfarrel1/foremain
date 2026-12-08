//! `foremain peripheral` (alias `foremain context`): peripheral awareness
//! (design 30). Everything outside a session that shapes how its agent
//! behaves (instructions, memory, skills, plugins, hooks, MCP servers,
//! model and effort, the harness version, and what the session's folder
//! loads), read on each machine, VM and container, and compared.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use clap::{Arg, ArgAction, ArgMatches, Command};

pub mod collect;
pub mod fleet;
pub mod resources;
pub mod telemetry;

/// Verbs that run.
pub const BUILT: &[&str] = &["fingerprint", "diff", "fleet", "converge"];

/// The command tree.
pub fn command() -> Command {
    Command::new("peripheral")
        .visible_alias("context")
        .about("Peripheral awareness: the instructions, memory, skills, plugins, hooks and settings sessions start with, per machine; `foremain converge` places them (design 30)")
        .subcommand_required(true)
        .subcommand(
            Command::new("resources")
                .about("This computer's headroom (disk free, load per core, memory): warn its sessions on the bus when a line is crossed, with what is using it (design 30.8, 30.9)")
                .subcommand_required(true)
                .subcommand(Command::new("check").about("One pass: read this computer, warn its sessions if a reading crossed a line since the last pass, and on a computer marked interactive read the build computers' headroom"))
                .subcommand(Command::new("watch").about("Run the pass every 5 minutes (what the service runs)"))
                .subcommand(
                    Command::new("service")
                        .about("The launchd agent (macOS) or systemd user unit that runs the watch; dry run by default")
                        .arg(Arg::new("verb").required(true).value_parser(["install", "uninstall", "status"]))
                        .arg(Arg::new("apply").long("apply").action(ArgAction::SetTrue).help("Do it, not a dry run")),
                ),
        )
        .subcommand(
            Command::new("fingerprint")
                .about("Print this machine's peripheral fingerprint as JSON: names, hashes, sizes and headings, never values")
                .arg(
                    Arg::new("cwd")
                        .long("cwd")
                        .value_name("DIR")
                        .action(ArgAction::Append)
                        .help("Also read the project context of this folder (repeatable)"),
                )
                .arg(
                    Arg::new("compact")
                        .long("compact")
                        .action(ArgAction::SetTrue)
                        .help("One line of JSON"),
                ),
        )
        .subcommand(
            Command::new("diff")
                .about("Compare two fingerprints as a plain table: item, each side, the newer side, severity")
                .arg(Arg::new("a").required(true).value_name("A").help("A fingerprint file, or - for standard input"))
                .arg(Arg::new("b").required(true).value_name("B").help("A fingerprint file, or - for standard input"))
                .arg(json_arg()),
        )
        .subcommand(
            Command::new("fleet")
                .about("Fingerprint this computer, every computer in sessions.machines (SSH) and each exec target, and report drift against this computer")
                .arg(
                    Arg::new("hosts")
                        .long("hosts")
                        .value_name("A,B")
                        .value_delimiter(',')
                        .help("Only these computers [default: sessions.machines]"),
                )
                .arg(
                    Arg::new("exec")
                        .long("exec")
                        .value_name("NAME=PREFIX")
                        .action(ArgAction::Append)
                        .help("A container or VM: a command prefix that runs its foremain, e.g. box='docker exec box foremain' (adds to peripheral.exec)"),
                )
                .arg(
                    Arg::new("against")
                        .long("against")
                        .value_name("MACHINE")
                        .help("Compare with this machine instead of this computer"),
                )
                .arg(
                    Arg::new("no-otel")
                        .long("no-otel")
                        .action(ArgAction::SetTrue)
                        .help("Do not send the check to the OTLP endpoint"),
                )
                .arg(json_arg()),
        )
        .subcommand(
            crate::converge_cmd::command()
                .about("Bring this machine to the declared instructions, memory and plugins: `foremain converge`, which places them (design 30.4)")
                .hide(true),
        )
}

fn json_arg() -> Arg {
    Arg::new("json")
        .long("json")
        .action(ArgAction::SetTrue)
        .help("Print the result as JSON")
}

/// Run `foremain peripheral <verb>`.
pub fn run(gm: &ArgMatches) -> ExitCode {
    match gm.subcommand() {
        Some(("fingerprint", m)) => fingerprint_cmd(m),
        Some(("resources", m)) => resources_cmd(m),
        Some(("converge", m)) => crate::converge_cmd::run(m),
        Some(("diff", m)) => diff_cmd(m),
        Some(("fleet", m)) => match fleet_cmd(m) {
            Ok(code) => code,
            Err(e) => {
                eprintln!("foremain peripheral fleet: {e}");
                ExitCode::from(1)
            }
        },
        Some((verb, _)) => {
            eprintln!(
                "foremain peripheral {verb}: {} (design section 30)",
                foremain_core::NOT_BUILT
            );
            ExitCode::from(crate::EXIT_NOT_BUILT)
        }
        None => ExitCode::from(2),
    }
}

/// The launchd label of the resource watch.
pub const WATCH_LABEL: &str = "foremain.resources-watch";
/// Its systemd user unit.
pub const WATCH_UNIT: &str = "foremain-resources-watch.service";

fn resources_cmd(m: &ArgMatches) -> ExitCode {
    let ctx = match crate::sessions::ctx::Ctx::from_process() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("foremain peripheral resources: {e}");
            return ExitCode::from(2);
        }
    };
    match m.subcommand() {
        Some(("check", _)) => {
            let lines = resources::watch_pass(&ctx);
            if lines.is_empty() {
                println!(
                    "resources on {}: no line crossed since the last pass",
                    ctx.machine
                );
            }
            for l in lines {
                println!("{l}");
            }
            ExitCode::SUCCESS
        }
        Some(("watch", _)) => loop {
            match crate::sessions::ctx::Ctx::from_process() {
                Ok(c) => resources::watch_pass(&c)
                    .iter()
                    .for_each(|l| eprintln!("resources watch: {l}")),
                Err(e) => eprintln!("resources watch: {e}"),
            }
            std::thread::sleep(Duration::from_secs(resources::WATCH_EVERY_SECS));
        },
        Some(("service", sm)) => {
            let bin = match crate::sessions::current_exe() {
                Ok(b) => b,
                Err(e) => {
                    eprintln!("foremain peripheral resources service: {e}");
                    return ExitCode::from(2);
                }
            };
            let unit = crate::sessions::keeper::user_unit(
                &ctx,
                cfg!(target_os = "macos"),
                &bin,
                crate::sessions::uid(),
                &crate::sessions::keeper::UnitSpec {
                    label: WATCH_LABEL,
                    systemd: WATCH_UNIT,
                    args: &["peripheral", "resources", "watch"],
                    description: "foremAIn resource watch (headroom warnings, build machine readings)",
                    log: ctx.state.join("resources-watch.log"),
                },
            );
            crate::sessions::unit_verb(
                "peripheral resources service",
                "the resource watch",
                &unit,
                sm.get_one::<String>("verb")
                    .map_or("status", String::as_str),
                sm.get_flag("apply"),
                "The resource watch reads this computer every 5 minutes and warns its sessions on the bus when disk, load or memory crosses a line; on a computer marked interactive it also reads the build computers for guard.build-placement.",
            )
        }
        _ => ExitCode::from(2),
    }
}

fn fingerprint_cmd(m: &ArgMatches) -> ExitCode {
    let extra: Vec<PathBuf> = m
        .get_many::<String>("cwd")
        .map_or_default(|v| v.map(PathBuf::from).collect());
    let inputs = match process_inputs(extra) {
        Ok(i) => i,
        Err(e) => {
            eprintln!("foremain peripheral fingerprint: {e}");
            return ExitCode::from(1);
        }
    };
    let fp = collect::fingerprint(&inputs);
    let text = if m.get_flag("compact") {
        serde_json::to_string(&fp)
    } else {
        serde_json::to_string_pretty(&fp)
    };
    match text {
        Ok(t) => {
            println!("{t}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("foremain peripheral fingerprint: {e}");
            ExitCode::from(1)
        }
    }
}

/// This machine's harness directories, for the converge entries of 30.4.
pub fn converge_targets() -> Result<foremain_core::converge_peripheral::Targets, String> {
    let ctx = crate::sessions::ctx::Ctx::from_process()?;
    let s = |p: PathBuf| p.display().to_string();
    Ok(foremain_core::converge_peripheral::Targets {
        home: s(ctx.home.clone()),
        claude_dirs: ctx
            .claude_dirs()
            .into_iter()
            .map(|(a, d)| (a, s(d)))
            .collect(),
        codex_dir: s(ctx.codex()),
        gemini_dir: s(ctx.home.join(".gemini")),
    })
}

/// [`collect::Inputs`] from this process's surroundings.
pub fn process_inputs(extra_cwds: Vec<PathBuf>) -> Result<collect::Inputs, String> {
    let ctx = crate::sessions::ctx::Ctx::from_process()?;
    let env = |k: &str| {
        ctx.env
            .get(k)
            .filter(|s| s.starts_with('/'))
            .map(PathBuf::from)
    };
    let home = ctx.home.clone();
    let path_var = ctx.env.get("PATH").unwrap_or_default().to_owned();
    let search_home = home.clone();
    Ok(collect::Inputs {
        machine: ctx.machine.clone(),
        taken_at: foremain_core::time::Timestamp::from_unix(ctx.now).rfc3339_seconds(),
        claude_dirs: ctx.claude_dirs(),
        codex_dir: ctx.codex(),
        gemini_dir: home.join(".gemini"),
        pi_dir: ctx.pi(),
        hermes_dir: env("HERMES_HOME").unwrap_or_else(|| home.join(".hermes")),
        registry: ctx.registry(),
        extra_cwds,
        version: Box::new(move |prog| version_of(prog, &path_var, &search_home)),
        alive: Box::new(crate::tools::procs_pid_alive),
        resources: Some(resources::sample(&ctx.state, ctx.now)),
        home,
    })
}

/// Places a harness binary lives when an SSH command's `PATH` is short.
const EXTRA_BIN: &[&str] = &[
    ".local/bin",
    ".claude/local",
    ".npm-global/bin",
    ".bun/bin",
    ".cargo/bin",
    "bin",
];

/// The program's path: `PATH` first, then the usual install folders.
fn find_program(prog: &str, path_var: &str, home: &Path) -> Option<PathBuf> {
    path_var
        .split(':')
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .chain(EXTRA_BIN.iter().map(|d| home.join(d)))
        .chain(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from))
        .map(|d| d.join(prog))
        .find(|p| p.is_file())
}

fn version_of(prog: &str, path_var: &str, home: &Path) -> Option<String> {
    let bin = find_program(prog, path_var, home)?;
    match foremain_git::run(
        &bin.to_string_lossy(),
        ["--version"],
        None,
        Duration::from_secs(10),
    ) {
        foremain_git::Outcome::Success(o) => o
            .stdout
            .lines()
            .next()
            .map(|l| l.trim().to_owned())
            .filter(|l| !l.is_empty()),
        _ => None,
    }
}

fn read_fp(arg: &str) -> Result<foremain_core::peripheral::Fingerprint, String> {
    let text = if arg == "-" {
        let mut t = String::new();
        std::io::Read::read_to_string(&mut std::io::stdin(), &mut t).map_err(|e| e.to_string())?;
        t
    } else {
        std::fs::read_to_string(arg).map_err(|e| format!("{arg}: {e}"))?
    };
    serde_json::from_str(&text).map_err(|e| format!("{arg}: not a peripheral fingerprint: {e}"))
}

fn diff_cmd(m: &ArgMatches) -> ExitCode {
    let get = |k: &str| m.get_one::<String>(k).map_or("", String::as_str);
    let (a, b) = match (read_fp(get("a")), read_fp(get("b"))) {
        (Ok(a), Ok(b)) => (a, b),
        (Err(e), _) | (_, Err(e)) => {
            eprintln!("foremain peripheral diff: {e}");
            return ExitCode::from(1);
        }
    };
    let rows = foremain_core::peripheral_drift::diff(&a, &b);
    if m.get_flag("json") {
        println!(
            "{}",
            serde_json::to_string_pretty(&rows).unwrap_or_default()
        );
    } else {
        print!("{}", foremain_core::peripheral_drift::render(&rows));
    }
    ExitCode::SUCCESS
}

/// `peripheral.exec` from the user config: container and VM names and the
/// command prefix that runs each one's `foremain`.
pub(crate) fn exec_targets(config_dir: &Path) -> std::collections::BTreeMap<String, String> {
    let text = std::fs::read_to_string(config_dir.join("foremain/config.yaml")).unwrap_or_default();
    let v: serde_norway::Value = serde_norway::from_str(&text).unwrap_or(serde_norway::Value::Null);
    v.get("peripheral")
        .and_then(|p| p.get("exec"))
        .and_then(serde_norway::Value::as_mapping)
        .map_or_default(|m| {
            m.iter()
                .filter_map(|(k, v)| Some((k.as_str()?.to_owned(), v.as_str()?.to_owned())))
                .collect()
        })
}

/// What a fleet check found and sent.
#[derive(Debug)]
pub struct FleetRun {
    /// The record written to `fleet.json`.
    pub state: fleet::FleetState,
    /// The report.
    pub text: String,
    /// Rows that matter and were not in the check before this one.
    pub new_matters: Vec<foremain_core::peripheral_drift::Drift>,
}

/// Run one fleet check: read every target, compare, write `fleet.json`, and
/// send the check to the OTLP endpoint when one is set and `otel` is true.
pub fn run_fleet(
    hosts: Option<&[String]>,
    extra_exec: &[String],
    against: Option<&str>,
    otel: bool,
) -> Result<FleetRun, String> {
    let ctx = crate::sessions::ctx::Ctx::from_process()?;
    let config_dir = ctx
        .env
        .get("XDG_CONFIG_HOME")
        .filter(|s| s.starts_with('/'))
        .map_or_else(|| ctx.home.join(".config"), PathBuf::from);
    let mut exec = exec_targets(&config_dir);
    for e in extra_exec {
        let (k, v) = e
            .split_once('=')
            .ok_or_else(|| format!("--exec {e}: expected NAME=PREFIX"))?;
        exec.insert(k.to_owned(), v.to_owned());
    }
    let targets = fleet::targets(&ctx.machine, &ctx.config, hosts, &exec);
    let reader = fleet::Live {
        config: ctx.config.clone(),
    };
    let got = fleet::collect_all(&targets, &ctx.home, &reader);
    let reference = against.unwrap_or(&ctx.machine).to_owned();
    let taken_at = foremain_core::time::Timestamp::from_unix(ctx.now).rfc3339_seconds();
    let (state, per) = fleet::assess(&got, &reference, &taken_at);
    let before = fleet::load(&ctx.state);
    let new_matters = fleet::new_matters(before.as_ref(), &state)
        .into_iter()
        .cloned()
        .collect();
    fleet::save(&ctx.state, &state)?;
    let mut text = fleet::render(&got, &per, &reference);
    if otel
        && let Some(base) = crate::otel::send::endpoint(
            |k| ctx.env.get(k).map(str::to_owned),
            Some(&config_dir.join("foremain")),
        )
    {
        let taken: Vec<telemetry::Taken<'_>> = got
            .iter()
            .filter_map(|g| {
                let fp = g.result.as_ref().ok()?;
                Some(telemetry::Taken {
                    fp,
                    container: matches!(g.target.reach, fleet::Reach::Exec(_))
                        .then(|| g.target.name.clone()),
                })
            })
            .collect();
        let now_ns = u64::try_from(ctx.now).unwrap_or(0) * 1_000_000_000;
        let party = foremain_bus::location::load_config(&foremain_bus::Env::from_process())
            .map_or_else(|_| String::new(), |c| c.party);
        let sender = crate::otel::send::Sender::new(&base, Duration::from_secs(10));
        let sent = sender
            .post(
                "/v1/traces",
                &telemetry::traces(&ctx.machine, now_ns, &taken, &per, &party),
            )
            .and_then(|()| {
                sender.post(
                    "/v1/metrics",
                    &telemetry::metrics(now_ns, &taken, &per, &party),
                )
            });
        text.push_str(&match sent {
            Ok(()) => format!(
                "Sent to {base}: one trace, {} drift events, the drift gauge.\n",
                state.drift.len()
            ),
            Err(e) => format!("Not sent to {base}: {e}\n"),
        });
    }
    Ok(FleetRun {
        state,
        text,
        new_matters,
    })
}

fn fleet_cmd(m: &ArgMatches) -> Result<ExitCode, String> {
    let hosts: Option<Vec<String>> = m.get_many::<String>("hosts").map(|v| v.cloned().collect());
    let exec: Vec<String> = m
        .get_many::<String>("exec")
        .map_or_default(|v| v.cloned().collect());
    let r = run_fleet(
        hosts.as_deref(),
        &exec,
        m.get_one::<String>("against").map(String::as_str),
        !m.get_flag("no-otel"),
    )?;
    if m.get_flag("json") {
        println!(
            "{}",
            serde_json::to_string_pretty(&r.state).map_err(|e| e.to_string())?
        );
    } else {
        print!("{}", r.text);
    }
    Ok(ExitCode::SUCCESS)
}
