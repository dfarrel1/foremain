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

/// Verbs that run.
pub const BUILT: &[&str] = &["fingerprint"];

/// The command tree.
pub fn command() -> Command {
    Command::new("peripheral")
        .visible_alias("context")
        .about("Peripheral awareness: the instructions, memory, skills, plugins, hooks and settings sessions start with, per machine (design 30)")
        .subcommand_required(true)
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
        .subcommand(Command::new("diff").about("Compare two fingerprints (designed, not built)").arg(rest()))
        .subcommand(Command::new("fleet").about("Fingerprint every registered machine and report drift (designed, not built)").arg(rest()))
        .subcommand(Command::new("converge").about("Bring this machine to the declared instructions, memory and plugins (designed, not built)").arg(rest()))
}

fn rest() -> Arg {
    Arg::new("args")
        .num_args(0..)
        .trailing_var_arg(true)
        .allow_hyphen_values(true)
}

/// Run `foremain peripheral <verb>`.
pub fn run(gm: &ArgMatches) -> ExitCode {
    match gm.subcommand() {
        Some(("fingerprint", m)) => fingerprint_cmd(m),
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
