//! The `foremain` command.
//!
//! The whole command tree of design section 8.1 is declared here so the
//! surface is visible and testable. Commands that are built run; every other
//! command prints "designed, not built" and exits 2.

use std::ffi::OsString;
use std::process::ExitCode;

use clap::{Arg, ArgAction, ArgMatches, Command};

pub mod doctor;
pub mod no_personal;
pub mod tools;

/// Exit code of an unbuilt command.
pub const EXIT_NOT_BUILT: u8 = 2;

/// One command group of design section 8.1: its name, purpose and verbs.
/// A group with no verbs is a single command.
#[derive(Debug)]
pub struct Group {
    /// Subcommand name.
    pub name: &'static str,
    /// One-line purpose.
    pub about: &'static str,
    /// Verbs under it, empty for a single command.
    pub verbs: &'static [&'static str],
}

/// The command surface of design section 8.1.
pub const SURFACE: &[Group] = &[
    Group {
        name: "adapter",
        about: "Write, remove or show one harness's wiring; dry run by default",
        verbs: &["install", "uninstall", "status"],
    },
    Group {
        name: "run",
        about: "Start any agent with session registration, cold start and a post-exit check",
        verbs: &[],
    },
    Group {
        name: "hook",
        about: "Every hook, for every harness",
        verbs: &[],
    },
    Group {
        name: "git-hook",
        about: "Git hook dispatcher: foremAIn's checks, then the repo's own hook",
        verbs: &[],
    },
    Group {
        name: "track",
        about: "Track records and worktree per track",
        verbs: &[
            "pickup",
            "update",
            "release",
            "list",
            "commit",
            "lint",
            "whoami",
            "check-stale",
            "start",
            "status",
            "stop",
        ],
    },
    Group {
        name: "bus",
        about: "Post and read messages between sessions",
        verbs: &[
            "post",
            "read",
            "tail",
            "ack",
            "cursor",
            "mcp",
            "import-legacy",
            "service",
        ],
    },
    Group {
        name: "top",
        about: "Live view of every session of every harness",
        verbs: &[],
    },
    Group {
        name: "asks",
        about: "The needs-you queue in a terminal",
        verbs: &["list", "answer", "dismiss"],
    },
    Group {
        name: "map",
        about: "Text work map: tracks, sessions, open asks, recent bus traffic",
        verbs: &[],
    },
    Group {
        name: "sessions",
        about: "Find, reopen, name and publish sessions",
        verbs: &["scan", "open", "name", "publish", "keeper", "overwatch"],
    },
    Group {
        name: "worktree",
        about: "Remove worktrees whose branch is proven merged",
        verbs: &["reap"],
    },
    Group {
        name: "coldstart",
        about: "Leave, run, view or remove this repo's cold-start marker",
        verbs: &["leave", "check", "show", "clear"],
    },
    Group {
        name: "closeout",
        about: "The cleanliness checks, each result, and the verdict",
        verbs: &["check"],
    },
    Group {
        name: "check",
        about: "Run the repo's check: and record the result",
        verbs: &["run"],
    },
    Group {
        name: "next-id",
        about: "Next free record number across every remote branch",
        verbs: &[],
    },
    Group {
        name: "config",
        about: "The effective config; migrate a version 1 marker",
        verbs: &["get", "show", "migrate"],
    },
    Group {
        name: "adopt",
        about: "Write .foremain.yaml and ignore lines; copy chosen templates",
        verbs: &[],
    },
    Group {
        name: "instructions",
        about: "Write or refresh the managed block in a harness's instruction file",
        verbs: &["render"],
    },
    Group {
        name: "memory",
        about: "Copy missing memory seeds; report the memory index size",
        verbs: &["seed", "budget"],
    },
    Group {
        name: "scratch",
        about: "Report and clean session temp space",
        verbs: &["sweep", "watch", "report"],
    },
    Group {
        name: "pr",
        about: "Predict which open PRs conflict",
        verbs: &["overlap"],
    },
    Group {
        name: "ci",
        about: "CI gates",
        verbs: &[
            "track-lint",
            "instructions-size",
            "agent-refs",
            "scan",
            "no-personal",
        ],
    },
    Group {
        name: "fun",
        about: "Draw a card; check flashcards against their source docs",
        verbs: &["deal", "check", "weights", "off", "on", "stats"],
    },
    Group {
        name: "loop",
        about: "The keep/discard loop",
        verbs: &["new", "run", "status", "stop", "finish"],
    },
    Group {
        name: "scan",
        about: "Scan agent configuration of every installed harness",
        verbs: &[],
    },
    Group {
        name: "prompt-line",
        about: "One short line for a shell prompt",
        verbs: &[],
    },
    Group {
        name: "doctor",
        about: "Dependencies, PATH order and config directories",
        verbs: &[],
    },
];

fn rest() -> Arg {
    Arg::new("args")
        .num_args(0..)
        .trailing_var_arg(true)
        .allow_hyphen_values(true)
        .help("Arguments (this command is designed, not built)")
}

fn json_flag() -> Arg {
    Arg::new("json")
        .long("json")
        .action(ArgAction::SetTrue)
        .help("Print the result as JSON")
}

fn no_personal_command() -> Command {
    Command::new("no-personal")
        .about(
            "Fail on home paths, email addresses and host names that identify people (design 12.4)",
        )
        .arg(
            Arg::new("root")
                .long("root")
                .value_name("DIR")
                .default_value(".")
                .help("Tree to scan"),
        )
        .arg(Arg::new("needles").long("needles").value_name("FILE").help(
            "Private strings, one per line [default: $XDG_CONFIG_HOME/foremain/needles if present]",
        ))
        .arg(json_flag())
}

/// Build the full command tree.
pub fn command() -> Command {
    let mut root = Command::new("foremain")
        .version(foremain_core::VERSION)
        .about("Run coding agents on serious engineering work, with a person in charge")
        .subcommand_required(true)
        .arg_required_else_help(true);
    for g in SURFACE {
        let mut sub = Command::new(g.name).about(g.about);
        match g.name {
            "doctor" => sub = sub.arg(json_flag()),
            _ if g.verbs.is_empty() => {
                sub = match tools::single_command(g.name) {
                    Some(built) => built.about(g.about),
                    None => sub.arg(rest()),
                };
            }
            _ => {
                // `foremain fun` alone draws a card; every other group needs a verb.
                sub = sub.subcommand_required(g.name != "fun");
                if g.name == "fun" {
                    sub = sub.arg(rest());
                }
                for v in g.verbs {
                    sub = sub.subcommand(if (g.name, *v) == ("ci", "no-personal") {
                        no_personal_command()
                    } else if let Some(built) = tools::verb_command(g.name, v) {
                        built
                    } else {
                        Command::new(*v).arg(rest())
                    });
                }
            }
        }
        root = root.subcommand(sub);
    }
    root
}

fn not_built(path: &str) -> ExitCode {
    eprintln!(
        "foremain {path}: {} (design section 8.1)",
        foremain_core::NOT_BUILT
    );
    ExitCode::from(EXIT_NOT_BUILT)
}

/// Parse `args` and run the command.
pub fn main_with<I, T>(args: I) -> ExitCode
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    let matches = match command().try_get_matches_from(args) {
        Ok(m) => m,
        Err(e) => {
            let _ = e.print();
            return if e.use_stderr() {
                ExitCode::from(2)
            } else {
                ExitCode::SUCCESS
            };
        }
    };
    dispatch(&matches)
}

fn dispatch(m: &ArgMatches) -> ExitCode {
    let Some((group, gm)) = m.subcommand() else {
        return ExitCode::from(2);
    };
    if let Some(code) = tools::dispatch(group, gm.subcommand(), gm) {
        return code;
    }
    match (group, gm.subcommand()) {
        ("doctor", _) => doctor::run(gm.get_flag("json")),
        ("ci", Some(("no-personal", nm))) => {
            let root = nm.get_one::<String>("root").map_or(".", String::as_str);
            no_personal::run_cli(
                root,
                nm.get_one::<String>("needles").map(String::as_str),
                nm.get_flag("json"),
            )
        }
        (g, Some((verb, _))) => not_built(&format!("{g} {verb}")),
        (g, None) => not_built(g),
    }
}
