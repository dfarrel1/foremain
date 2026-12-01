//! `foremain converge` (design 22): follow a desired-state repo, verify
//! every commit's signature, show the plan, apply it on request, report
//! drift. The work is in `foremain-converge`; this module parses arguments
//! and prints.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Arg, ArgAction, ArgMatches, Command};
use foremain_converge::{Options, Paths, Refusal};

use crate::tools::common::{now_secs, state_dir};

fn json_flag() -> Arg {
    Arg::new("json")
        .long("json")
        .action(ArgAction::SetTrue)
        .help("Print the result as JSON")
}

/// The `converge` command tree.
pub fn command() -> Command {
    Command::new("converge")
        .about("Pull this machine's desired state from a signed git repo and converge")
        .args_conflicts_with_subcommands(true)
        .arg(
            Arg::new("apply")
                .long("apply")
                .action(ArgAction::SetTrue)
                .help("Apply the plan (default: report only)"),
        )
        .arg(
            Arg::new("fix-drift")
                .long("fix-drift")
                .action(ArgAction::SetTrue)
                .requires("apply")
                .help("With --apply: also replace managed files changed on disk"),
        )
        .arg(
            Arg::new("to")
                .long("to")
                .value_name("COMMIT")
                .help("Converge to this verified commit and hold it; `head` releases a hold"),
        )
        .arg(json_flag())
        .subcommand(
            Command::new("init")
                .about("Point this machine at a desired-state repo and set its first trust root")
                .arg(
                    Arg::new("repo")
                        .required(true)
                        .value_name("REPO")
                        .help("URL or path of the state repo"),
                )
                .arg(
                    Arg::new("signers")
                        .long("signers")
                        .required(true)
                        .value_name("FILE")
                        .help("The first allowed-signers list, obtained out of band"),
                )
                .arg(
                    Arg::new("branch")
                        .long("branch")
                        .value_name("BRANCH")
                        .default_value("HEAD")
                        .help("Branch to follow; HEAD follows the repo's default branch"),
                )
                .arg(
                    Arg::new("machine").long("machine").value_name("NAME").help(
                        "This machine's name in machines/<name>.yaml [default: the host name]",
                    ),
                )
                .arg(
                    Arg::new("replace")
                        .long("replace")
                        .action(ArgAction::SetTrue)
                        .help("Replace an existing repo and trust root"),
                ),
        )
        .subcommand(
            Command::new("status")
                .about("Applied commit, its age, last fetch, drift; no fetch")
                .arg(json_flag()),
        )
        .subcommand(
            Command::new("service")
                .about("The periodic keeper unit (designed, not built)")
                .arg(
                    Arg::new("args")
                        .num_args(0..)
                        .trailing_var_arg(true)
                        .allow_hyphen_values(true),
                ),
        )
}

fn config_dir() -> Result<PathBuf, String> {
    let home = std::env::var("HOME").ok();
    let value = std::env::var("XDG_CONFIG_HOME").ok();
    foremain_core::doctor::resolve_base_dir(
        "XDG_CONFIG_HOME",
        value.as_deref(),
        home.as_deref(),
        ".config",
    )
    .path
    .map(|p| PathBuf::from(p).join("foremain"))
    .ok_or_else(|| "neither XDG_CONFIG_HOME nor HOME is an absolute path".to_owned())
}

fn paths() -> Result<Paths, String> {
    Ok(Paths {
        config: config_dir()?,
        state: state_dir()?,
    })
}

fn refused(r: &Refusal) -> ExitCode {
    eprintln!("foremain converge: {r}");
    ExitCode::from(2)
}

fn now() -> i64 {
    i64::try_from(now_secs()).unwrap_or(i64::MAX)
}

fn print_json<T: serde::Serialize>(v: &T) {
    println!("{}", serde_json::to_string_pretty(v).unwrap_or_default());
}

/// Run `foremain converge ...`.
pub fn run(m: &ArgMatches) -> ExitCode {
    let p = match paths() {
        Ok(p) => p,
        Err(e) => {
            return refused(&Refusal {
                what: "no place for convergence files".into(),
                why: e,
                fix: "set HOME (or XDG_CONFIG_HOME and XDG_STATE_HOME) to absolute paths".into(),
            });
        }
    };
    match m.subcommand() {
        Some(("init", im)) => {
            let get = |k: &str| im.get_one::<String>(k).cloned().unwrap_or_default();
            let machine = im.get_one::<String>("machine").cloned().unwrap_or_else(|| {
                let h = gethostname::gethostname().to_string_lossy().into_owned();
                h.split('.').next().unwrap_or(&h).to_owned()
            });
            match foremain_converge::init(
                &p,
                &get("repo"),
                Path::new(&get("signers")),
                &get("branch"),
                &machine,
                im.get_flag("replace"),
                now(),
            ) {
                Ok(msg) => {
                    println!("{msg}");
                    ExitCode::SUCCESS
                }
                Err(r) => refused(&r),
            }
        }
        Some(("status", sm)) => match foremain_converge::status(&p, now()) {
            Ok(s) if sm.get_flag("json") => {
                print_json(&s);
                ExitCode::SUCCESS
            }
            Ok(s) => {
                print!("{}", s.render());
                ExitCode::SUCCESS
            }
            Err(r) => refused(&r),
        },
        Some(("service", _)) => {
            eprintln!(
                "foremain converge service: {} (design section 22.3: the keeper is off until built; run `foremain converge` by hand or from your own scheduler)",
                foremain_core::NOT_BUILT
            );
            ExitCode::from(crate::EXIT_NOT_BUILT)
        }
        _ => {
            let opts = Options {
                apply: m.get_flag("apply"),
                fix_drift: m.get_flag("fix-drift"),
                to: m.get_one::<String>("to").cloned(),
                now: now(),
            };
            match foremain_converge::converge(&p, &opts) {
                Ok(r) if m.get_flag("json") => {
                    print_json(&r);
                    ExitCode::SUCCESS
                }
                Ok(r) => {
                    print!("{}", r.render(opts.now));
                    ExitCode::SUCCESS
                }
                Err(r) => refused(&r),
            }
        }
    }
}
