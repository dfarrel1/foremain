//! The `foremain` command.
//!
//! The whole command tree of design section 8.1 is declared here so the
//! surface is visible and testable. Commands that are built run; every other
//! command prints "designed, not built", exits 2 and is left out of `--help`.

use std::ffi::OsString;
use std::process::ExitCode;

use clap::{Arg, ArgAction, ArgMatches, Command};

pub mod adapter_cmd;
pub mod ascii_art;
pub mod audit;
pub mod automerge;
pub mod bus;
pub mod bus_status;
pub mod bus_watch;
pub mod canary_cmd;
pub mod claims;
pub mod code_claims_cmd;
pub mod config_cmd;
pub mod converge_cmd;
pub mod dag;
pub mod doctor;
pub mod doctor_codex;
pub mod drive_cmd;
pub mod forge_cmd;
pub mod fun_cmd;
pub mod git_hook;
pub mod hook;
pub mod inchworm_cmd;
pub mod instructions;
pub mod issue_cmd;
pub mod lab;
pub mod loop_cmd;
pub mod no_personal;
pub mod otel;
pub mod peripheral;
pub mod repo;
pub mod retention_cmd;
pub mod review;
pub mod run_cmd;
pub mod scan_cmd;
pub mod serve_cmd;
pub mod sessions;
pub mod shim;
pub mod skills_install;
pub mod status_cmd;
pub mod team_cmd;
pub mod tools;
pub mod track_cmd;
pub mod track_start;
pub mod usage;
pub mod wait_cmd;

/// Exit code of an unbuilt command.
pub const EXIT_NOT_BUILT: u8 = 2;

/// The areas of `foremain --help` and docs/commands.md, in the order the
/// help lists them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Area {
    /// Repo setup, configuration and CI checks.
    Repo,
    /// Harness wiring, hooks and the git fallback.
    Guards,
    /// Track records and issues.
    Tracks,
    /// Live sessions and what they ask.
    Sessions,
    /// Messages between sessions.
    Bus,
    /// The forge and machine convergence.
    Forge,
    /// Worktrees, cold starts, scratch space, reviews and gates.
    Tools,
    /// Waste, token use, retention and telemetry.
    Audit,
    /// What sessions on each machine start with.
    Peripheral,
    /// People, their machines and agents.
    Team,
    /// The phone page.
    Phone,
}

impl Area {
    /// Every area, in help order.
    pub const ALL: [Area; 11] = [
        Area::Repo,
        Area::Guards,
        Area::Tracks,
        Area::Sessions,
        Area::Bus,
        Area::Forge,
        Area::Tools,
        Area::Audit,
        Area::Peripheral,
        Area::Team,
        Area::Phone,
    ];

    /// The heading `foremain --help` prints.
    pub fn title(self) -> &'static str {
        match self {
            Area::Repo => "Repo and CI",
            Area::Guards => "Guards and hooks",
            Area::Tracks => "Tracks",
            Area::Sessions => "Sessions",
            Area::Bus => "Bus",
            Area::Forge => "Forge and convergence",
            Area::Tools => "Tools",
            Area::Audit => "Audit",
            Area::Peripheral => "Peripheral awareness",
            Area::Team => "Team mode",
            Area::Phone => "Phone page",
        }
    }
}

/// One command group of design section 8.1: its name, purpose and verbs.
/// A group with no verbs is a single command.
#[derive(Debug)]
pub struct Group {
    /// Subcommand name.
    pub name: &'static str,
    /// The area `foremain --help` lists it under.
    pub area: Area,
    /// One-line purpose.
    pub about: &'static str,
    /// Verbs under it, empty for a single command.
    pub verbs: &'static [&'static str],
}

/// The command surface of design section 8.1; `foremain --help` lists it
/// by area, in this order within each area.
pub const SURFACE: &[Group] = &[
    Group {
        name: "doctor",
        area: Area::Repo,
        about: "Dependencies, PATH order and config directories",
        verbs: &[],
    },
    Group {
        name: "adapter",
        area: Area::Guards,
        about: "Write, remove or show one harness's wiring; dry run by default",
        verbs: &["install", "uninstall", "status"],
    },
    Group {
        name: "run",
        area: Area::Guards,
        about: "Start any agent with session registration, cold start and a post-exit check",
        verbs: &[],
    },
    Group {
        name: "hook",
        area: Area::Guards,
        about: "Every hook, for every harness",
        verbs: &[],
    },
    Group {
        name: "git-hook",
        area: Area::Guards,
        about: "Git hook dispatcher: foremAIn's checks, then the repo's own hook",
        verbs: &[],
    },
    Group {
        name: "track",
        area: Area::Tracks,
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
        name: "issue",
        area: Area::Tracks,
        about: "Take, release, list and check issues, so teammates and their agents never work on the same one",
        verbs: &["take", "release", "list", "check"],
    },
    Group {
        name: "bus",
        area: Area::Bus,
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
            "watch",
        ],
    },
    Group {
        name: "status",
        area: Area::Sessions,
        about: "Job runners' slots, held jobs, stalled sessions and open pull requests' checks; posted to the bus by the keeper when a line changes",
        verbs: &[],
    },
    Group {
        name: "top",
        area: Area::Sessions,
        about: "Live view of every session of every harness",
        verbs: &[],
    },
    Group {
        name: "lens",
        area: Area::Sessions,
        about: "Live side-pane view of any harness's actions, asks and optional local guide",
        verbs: &[],
    },
    Group {
        name: "asks",
        area: Area::Sessions,
        about: "The needs-you queue in a terminal",
        verbs: &["list", "answer", "dismiss", "raise"],
    },
    Group {
        name: "map",
        area: Area::Sessions,
        about: "Text work map: tracks, sessions, open asks, recent bus traffic",
        verbs: &[],
    },
    Group {
        name: "sessions",
        area: Area::Sessions,
        about: "Find, reopen, name and publish sessions",
        verbs: &["scan", "open", "name", "publish", "keeper", "overwatch"],
    },
    Group {
        name: "worktree",
        area: Area::Tools,
        about: "Remove worktrees whose branch is proven merged",
        verbs: &["reap"],
    },
    Group {
        name: "coldstart",
        area: Area::Tools,
        about: "Leave, run, view or remove this repo's cold-start marker",
        verbs: &["leave", "check", "show", "clear"],
    },
    Group {
        name: "closeout",
        area: Area::Tools,
        about: "The cleanliness checks, each result, and the verdict",
        verbs: &["check"],
    },
    Group {
        name: "check",
        area: Area::Repo,
        about: "Run the repo's check: and record the result",
        verbs: &["run"],
    },
    Group {
        name: "next-id",
        area: Area::Tools,
        about: "Next free record number across every remote branch",
        verbs: &[],
    },
    Group {
        name: "config",
        area: Area::Repo,
        about: "The effective config; migrate a version 1 marker",
        verbs: &["get", "show", "migrate"],
    },
    Group {
        name: "adopt",
        area: Area::Repo,
        about: "Write .foremain.yaml and ignore lines; copy chosen templates",
        verbs: &[],
    },
    Group {
        name: "instructions",
        area: Area::Repo,
        about: "Write or refresh the managed block in a harness's instruction file",
        verbs: &["render"],
    },
    Group {
        name: "memory",
        area: Area::Tools,
        about: "Copy missing memory seeds; report the memory index size",
        verbs: &["seed", "budget"],
    },
    Group {
        name: "scratch",
        area: Area::Tools,
        about: "Report and clean session temp space",
        verbs: &["sweep", "watch", "report"],
    },
    Group {
        name: "pr",
        area: Area::Tools,
        about: "Predict which open PRs conflict",
        verbs: &["overlap"],
    },
    Group {
        name: "prose",
        area: Area::Tools,
        about: "Advisory scan of a draft for phrases and references a cold reader cannot use",
        verbs: &["scan"],
    },
    Group {
        name: "ci",
        area: Area::Repo,
        about: "CI gates",
        verbs: &[
            "track-lint",
            "instructions-size",
            "agent-refs",
            "scan",
            "no-personal",
            "ascii-art",
        ],
    },
    Group {
        name: "fun",
        area: Area::Tools,
        about: "Draw a card; check flashcards against their source docs",
        verbs: &["deal", "check", "weights", "off", "on", "stats"],
    },
    Group {
        name: "loop",
        area: Area::Tools,
        about: "The keep/discard loop",
        verbs: &["new", "run", "status", "stop", "finish"],
    },
    Group {
        name: "code-claims",
        area: Area::Repo,
        about: "Check code claims (\"X does Y\", cited as path:line) at a commit (design 29.5)",
        verbs: &["check"],
    },
    Group {
        name: "scan",
        area: Area::Repo,
        about: "Scan agent configuration of every installed harness",
        verbs: &[],
    },
    Group {
        name: "converge",
        area: Area::Forge,
        about: "Pull this machine's desired state from a signed git repo and converge",
        verbs: &["init", "status", "service"],
    },
    Group {
        name: "team",
        area: Area::Team,
        about: "A team of people, each with their own party, machines and agents (design 20)",
        verbs: &["create", "invite", "join", "admit", "remove", "status"],
    },
    Group {
        name: "forge",
        area: Area::Forge,
        about: "The repository's forge: status, pull requests, checks, reviews, signed notes",
        verbs: &["status", "pr", "note"],
    },
    Group {
        name: "drive",
        area: Area::Sessions,
        about: "Start, prompt and stop sessions on the computer that holds the accounts",
        verbs: drive_cmd::BUILT,
    },
    Group {
        name: "serve",
        area: Area::Phone,
        about: "Serve the phone page on a private listener",
        verbs: &["run", "pair", "revoke", "status"],
    },
    Group {
        name: "prompt-line",
        area: Area::Sessions,
        about: "One short line for a shell prompt",
        verbs: &[],
    },
    Group {
        name: "audit",
        area: Area::Audit,
        about: "A receipt of the time and money your agents wasted, from the logs on this computer (design 35)",
        verbs: &[],
    },
    Group {
        name: "wait",
        area: Area::Bus,
        about: "Wait in the shell for a pull request, job, bus message or file, then print one line",
        verbs: &["pr", "job", "bus", "file"],
    },
    Group {
        name: "usage",
        area: Area::Audit,
        about: "Token use by every session, from the harnesses' own records (design 24)",
        verbs: &["scan"],
    },
    Group {
        name: "retention",
        area: Area::Audit,
        about: "Remove what is older than the retention period from every store foremAIn writes (design 39.10)",
        verbs: &[],
    },
    Group {
        name: "otel",
        area: Area::Audit,
        about: "OpenTelemetry export of sessions, model calls, tool calls and hooks (design 26)",
        verbs: &["export", "flush", "report"],
    },
    Group {
        name: "review",
        area: Area::Tools,
        about: "Read-only review of this change (design 15.2); model reviews of the day's records against a doctrine (design 15.10)",
        verbs: &["inchworm"],
    },
    Group {
        name: "inchworm",
        area: Area::Tools,
        about: "The inchworm gate for runs over 30 minutes (design 38)",
        verbs: &["check", "fix", "status"],
    },
    Group {
        name: "dag",
        area: Area::Tracks,
        about: "The work graph: expected work as data, reconciled against what can be observed (design 43)",
        verbs: &["validate", "status", "reconcile", "approve"],
    },
    Group {
        name: "canary",
        area: Area::Tools,
        about: "Check the runtime priors catalog against the agent CLIs, tools and layers it describes (design 44)",
        verbs: &["list", "run"],
    },
    Group {
        name: "lab",
        area: Area::Tools,
        about: "Controlled experiments on teams of agents (docs/experiments.md)",
        verbs: &["plan", "run", "report"],
    },
    Group {
        name: "peripheral",
        area: Area::Peripheral,
        about: "Peripheral awareness: the context sessions start with, per machine; `foremain converge` places it (design 30)",
        verbs: &["fingerprint", "diff", "fleet", "converge"],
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
        .arg(
            Arg::new("hash-word")
                .long("hash-word")
                .value_name("WORD")
                .help("Print the built-in private-word list entry for WORD, scan nothing"),
        )
        .arg(json_flag())
}

fn ascii_art_command() -> Command {
    Command::new("ascii-art")
        .about("Check text diagrams and card art: one column per character, strokes aligned, boxes closed, arrows on edges")
        .arg(
            Arg::new("as")
                .long("as")
                .value_parser(["markdown", "diagram", "card"])
                .help("Read each file as Markdown (its fenced diagrams), one diagram, or one card picture [default: markdown for .md, else diagram]"),
        )
        .arg(
            Arg::new("paths")
                .num_args(1..)
                .required(true)
                .value_name("PATH")
                .help("Files or directories (their .md files); - reads stdin"),
        )
}

fn hook_args(sub: Command) -> Command {
    sub.arg(
        Arg::new("harness")
            .long("harness")
            .value_name("HARNESS")
            .required(true)
            .help("The harness whose hook input arrives on stdin (claude-code, codex, pi, hermes, gemini, antigravity)"),
    )
    .arg(Arg::new("bus").long("bus").value_name("NAME").help(
        "The bus to deliver from, for hooks that run outside the project (Hermes's gateway)",
    ))
    .arg(Arg::new("repo").long("repo").value_name("DIR").help(
        "The repository the session works in, for hooks that run outside it (Hermes's gateway); a working directory inside the same repository still wins",
    ))
    .arg(Arg::new("session").long("session").value_name("ID").help(
        "The session id to record and deliver for, in place of the hook input's (one Hermes profile is one session)",
    ))
    .arg(
        Arg::new("from-plugin")
            .long("from-plugin")
            .action(ArgAction::SetTrue)
            .help("Called by a harness plugin: stay silent where the repo wires foremAIn itself"),
    )
    .arg(Arg::new("event").required(true).value_name("EVENT").help(
        "session.start, prompt.submit, tool.before, turn.end, context.compact or session.end",
    ))
}

fn git_hook_command() -> Command {
    Command::new("git-hook")
        .about("Git hook dispatcher: foremAIn's checks, then the repo's own hook")
        .arg(
            Arg::new("name")
                .required(true)
                .value_name("HOOK")
                .help("The git hook's name (pre-commit, commit-msg, pre-push, post-checkout, ...)"),
        )
        .arg(
            Arg::new("args")
                .num_args(0..)
                .trailing_var_arg(true)
                .allow_hyphen_values(true)
                .value_parser(clap::value_parser!(OsString))
                .help("The arguments git passed to the hook"),
        )
}

/// True when `path` (a group and optionally a verb) is a built command.
pub fn is_built(path: &[&str]) -> bool {
    match path {
        [
            "doctor" | "adopt" | "hook" | "run" | "git-hook" | "converge" | "serve" | "usage"
            | "review" | "fun" | "audit" | "scan" | "status" | "retention",
        ]
        | ["adapter" | "bus" | "forge" | "serve" | "fun" | "wait", _]
        | ["usage", "scan"]
        | ["code-claims", "check"]
        | ["otel", "export" | "flush" | "report"]
        | ["review", "inchworm"]
        | ["lab", "plan" | "run" | "report"]
        | ["loop", "new" | "run" | "status" | "stop" | "finish"]
        | ["converge", "init" | "status"]
        | ["ci", "no-personal" | "track-lint" | "ascii-art"] => true,
        ["config", verb] => ["get", "show", "migrate"].contains(verb),
        ["peripheral", verb] => peripheral::BUILT.contains(verb),
        ["inchworm", verb] => inchworm_cmd::BUILT.contains(verb),
        ["dag", verb] => dag::BUILT.contains(verb),
        ["canary", verb] => canary_cmd::BUILT.contains(verb),
        ["track", verb] => track_cmd::BUILT.contains(verb) || *verb == "whoami",
        ["team", verb] => team_cmd::BUILT.contains(verb),
        ["drive", verb] => drive_cmd::BUILT.contains(verb),
        ["issue", verb] => issue_cmd::BUILT.contains(verb),
        _ => tools::BUILT.contains(&path) || sessions::builds(path),
    }
}

/// The groups that build their own command tree.
fn own_command(name: &str) -> Option<Command> {
    Some(match name {
        "bus" => bus::command(),
        "forge" => forge_cmd::command(),
        "team" => team_cmd::command(),
        "serve" => serve_cmd::command(),
        "drive" => drive_cmd::command(),
        "audit" => audit::command(),
        "usage" => usage::command(),
        "retention" => retention_cmd::command(),
        "status" => status_cmd::command(),
        "peripheral" => peripheral::command(),
        "otel" => otel::command(),
        "review" => review::command(),
        "inchworm" => inchworm_cmd::command(),
        "dag" => dag::command(),
        "canary" => canary_cmd::command(),
        "lab" => lab::command(),
        "scan" => scan_cmd::command(),
        "loop" => loop_cmd::command(),
        "fun" => fun_cmd::command(),
        "wait" => wait_cmd::command(),
        _ => return None,
    })
}

/// Build the full command tree.
pub fn command() -> Command {
    let mut root = Command::new("foremain")
        .version(foremain_core::VERSION)
        .about("Run coding agents on serious engineering work, with a person in charge")
        .subcommand_required(true)
        .arg_required_else_help(true)
        .help_template(
            "{about-with-newline}\n{usage-heading} {usage}\n\n{before-help}Options:\n{options}{after-help}",
        )
        .after_help(START_HERE);
    for g in SURFACE {
        if let Some(own) = own_command(g.name) {
            root = root.subcommand(own);
            continue;
        }
        if let Some(built) = sessions::command(g.name) {
            root = root.subcommand(built.about(g.about));
            continue;
        }
        let mut sub = Command::new(g.name).about(g.about);
        match g.name {
            "track" => sub = track_cmd::command(),
            "issue" => sub = issue_cmd::command(),
            "config" => sub = config_cmd::command(),
            "adopt" => sub = config_cmd::adopt_command(),
            "doctor" => sub = sub.arg(json_flag()),
            "converge" => sub = converge_cmd::command(),
            "hook" => sub = hook_args(sub),
            "adapter" => sub = adapter_cmd::command(),
            "run" => sub = run_cmd::command(),
            "code-claims" => sub = code_claims_cmd::command(),
            "git-hook" => sub = git_hook_command(),
            _ if g.verbs.is_empty() => {
                sub = match tools::single_command(g.name) {
                    Some(built) => built.about(g.about),
                    None => sub.arg(rest()).hide(true),
                };
            }
            _ => {
                sub = sub.subcommand_required(true);
                for v in g.verbs {
                    sub = sub.subcommand(if (g.name, *v) == ("ci", "no-personal") {
                        no_personal_command()
                    } else if (g.name, *v) == ("ci", "ascii-art") {
                        ascii_art_command()
                    } else if (g.name, *v) == ("ci", "track-lint") {
                        Command::new("track-lint")
                            .about("Every track record parses, has no duplicate keys and is keyed by its file name")
                            .arg(json_flag())
                    } else if let Some(built) = tools::verb_command(g.name, v) {
                        built
                    } else {
                        Command::new(*v).arg(rest()).hide(true)
                    });
                }
                if sub.get_subcommands().all(Command::is_hide_set) {
                    sub = sub.hide(true);
                }
            }
        }
        root = root.subcommand(sub);
    }
    let root = design_refs_to_long_about(root);
    let grouped = grouped_commands(&root);
    root.before_help(grouped)
}

const START_HERE: &str = "Start here:
  foremain doctor                     Check dependencies, PATH order and config directories
  foremain adapter install <harness>  Wire a harness to foremAIn (shows the change; --apply writes it)
  foremain adopt                      Write .foremain.yaml and the ignore lines in this repository
  foremain track start <name>         Start a track: its record, branch and worktree";

/// The root help's command list: every visible command under its area.
fn grouped_commands(root: &Command) -> String {
    let rows: Vec<(Area, String, String)> = SURFACE
        .iter()
        .filter_map(|g| {
            let c = root.find_subcommand(g.name).filter(|c| !c.is_hide_set())?;
            let mut about = c.get_about().map_or_else(String::new, ToString::to_string);
            let aliases: Vec<&str> = c.get_visible_aliases().collect();
            if !aliases.is_empty() {
                about.push_str(&format!(" [alias: {}]", aliases.join(", ")));
            }
            Some((g.area, g.name.to_owned(), about))
        })
        .collect();
    let width = rows.iter().map(|(_, n, _)| n.len()).max().unwrap_or(0);
    let mut out = Vec::new();
    for area in Area::ALL {
        let lines: Vec<String> = rows
            .iter()
            .filter(|(a, _, _)| *a == area)
            .map(|(_, n, about)| format!("  {n:width$}  {about}"))
            .collect();
        if !lines.is_empty() {
            out.push(format!("{}:\n{}", area.title(), lines.join("\n")));
        }
    }
    out.join("\n\n")
}

/// Move design references out of each command's one-line `about` into its
/// `long_about`, which only the command's own `--help` prints.
fn design_refs_to_long_about(mut c: Command) -> Command {
    if let Some(about) = c.get_about().map(ToString::to_string) {
        let short = without_design_refs(&about);
        if short != about {
            if c.get_long_about().is_none() {
                c = c.long_about(about);
            }
            c = c.about(short);
        }
    }
    for sub in c.get_subcommands_mut() {
        *sub = design_refs_to_long_about(std::mem::take(sub));
    }
    c
}

/// `text` without its "(design N.N)" and "(docs/...)" references.
pub fn without_design_refs(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(open) = rest.find('(') {
        let Some(len) = rest[open..].find(')') else {
            break;
        };
        let inner = &rest[open + 1..open + len];
        out.push_str(&rest[..open]);
        if inner.starts_with("design ") || inner.starts_with("docs/") {
            out.truncate(out.trim_end().len());
        } else if let Some(i) = inner.find(", design ") {
            out.push('(');
            out.push_str(&inner[..i]);
            out.push(')');
        } else {
            out.push_str(&rest[open..=open + len]);
        }
        rest = &rest[open + len + 1..];
    }
    out.push_str(rest);
    out
}

fn not_built(path: &str) -> ExitCode {
    eprintln!(
        "foremain {path}: {} (design section 8.1)",
        foremain_core::NOT_BUILT
    );
    ExitCode::from(EXIT_NOT_BUILT)
}

/// `work` verbs the binary answers when invoked as `work` (design 8.1),
/// each the same as `foremain track <verb>`.
pub const WORK_ALIAS_VERBS: &[&str] = &[
    "pickup",
    "update",
    "release",
    "list",
    "check-stale",
    "whoami",
    "commit",
    "lint",
    "start",
    "status",
    "stop",
];

/// Rewrite the arguments of an invocation as `work` into `foremain track`
/// arguments; `Err` carries the message for a verb the alias does not take.
pub fn work_alias(args: Vec<OsString>) -> Result<Vec<OsString>, String> {
    let verb = args.get(1).and_then(|v| v.to_str()).unwrap_or("");
    if WORK_ALIAS_VERBS.contains(&verb) {
        let mut out = vec![OsString::from("foremain"), OsString::from("track")];
        out.extend(args.into_iter().skip(1));
        return Ok(out);
    }
    if matches!(verb, "" | "-h" | "--help" | "help") {
        return Ok(vec![
            OsString::from("foremain"),
            OsString::from("track"),
            OsString::from("--help"),
        ]);
    }
    let why = match verb {
        "bus" => "the bus is `foremain bus` now (post, read, tail, ack, cursor)",
        "cluster" | "role" | "file" | "decisions" | "queued" | "migrate" => {
            "it is not carried into foremAIn (design 8.1: dropped, nothing calls it)"
        }
        _ => "it is not a `work` verb",
    };
    Err(format!(
        "work {verb}: not answered by foremAIn's `work` alias: {why}\n  verbs: {}",
        WORK_ALIAS_VERBS.join(", ")
    ))
}

/// Parse `args` and run the command.
pub fn main_with<I, T>(args: I) -> ExitCode
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    let mut args: Vec<OsString> = args.into_iter().map(Into::into).collect();
    // Reached as `git` through the shim's link (design 4.4).
    if args
        .first()
        .and_then(|a| std::path::Path::new(a).file_stem())
        .is_some_and(|s| s == "git")
    {
        return shim::run(&args);
    }
    if let Some(code) = bus::deliver_early(&args) {
        return code;
    }
    let invoked_as = args
        .first()
        .and_then(|a| {
            std::path::Path::new(a)
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
        })
        .unwrap_or_default();
    let mut ctx = repo::Ctx::from_process();
    if invoked_as == "work" {
        match work_alias(args) {
            Ok(a) => args = a,
            Err(msg) => {
                eprintln!("{msg}");
                return ExitCode::from(2);
            }
        }
        ctx.work_alias = true;
    }
    let (mut out, mut err) = (std::io::stdout(), std::io::stderr());
    let mut io = repo::Io {
        out: &mut out,
        err: &mut err,
    };
    match run_inner(args, &ctx, &mut io) {
        Code::Injected(c) => ExitCode::from(c),
        Code::Process(c) => c,
    }
}

/// How a command reported its exit status: commands that take injected
/// surroundings return a number; the others return the process exit code.
enum Code {
    Injected(u8),
    Process(ExitCode),
}

/// Parse `args` and run the command against supplied surroundings; returns
/// the exit code. Tests call this for `track`, `config`, `adopt` and
/// `ci track-lint`, which read everything from `ctx` and write to `io`.
/// Other commands run against the process's own surroundings, and their
/// exit code is reported as 0, 2 (not built) or 1.
pub fn run_with(args: Vec<OsString>, ctx: &repo::Ctx, io: &mut repo::Io<'_>) -> u8 {
    match run_inner(args, ctx, io) {
        Code::Injected(c) => c,
        Code::Process(c) if c == ExitCode::SUCCESS => 0,
        Code::Process(c) if c == ExitCode::from(EXIT_NOT_BUILT) => EXIT_NOT_BUILT,
        Code::Process(_) => 1,
    }
}

fn run_inner(args: Vec<OsString>, ctx: &repo::Ctx, io: &mut repo::Io<'_>) -> Code {
    let matches = match command().try_get_matches_from(args) {
        Ok(m) => m,
        Err(e) => {
            // Help and version go to standard output; usage errors to standard error.
            if e.use_stderr() {
                let _ = write!(io.err, "{}", e.render());
                return Code::Injected(2);
            }
            let _ = write!(io.out, "{}", e.render());
            return Code::Injected(0);
        }
    };
    Code::Injected(match matches.subcommand() {
        Some(("track", gm)) => track_cmd::run(gm, ctx, io),
        Some(("issue", gm)) => issue_cmd::run(gm, ctx, io),
        Some(("config", gm)) => config_cmd::run(gm, ctx, io),
        Some(("adopt", gm)) => config_cmd::adopt(gm, ctx, io),
        Some(("ci", gm)) if matches!(gm.subcommand(), Some(("track-lint", _))) => {
            let json = gm.subcommand().is_some_and(|(_, lm)| lm.get_flag("json"));
            match repo::Repo::discover(ctx) {
                Ok(r) => track_cmd::lint(json, &r, io).unwrap_or(1),
                Err(e) => {
                    let _ = writeln!(io.err, "foremain ci track-lint: {e}");
                    1
                }
            }
        }
        _ => return Code::Process(dispatch(&matches)),
    })
}

fn dispatch(m: &ArgMatches) -> ExitCode {
    let Some((group, gm)) = m.subcommand() else {
        return ExitCode::from(2);
    };
    if let Some(code) = tools::dispatch(group, gm.subcommand(), gm) {
        return code;
    }
    if let Some(code) = sessions::dispatch(group, gm) {
        return code;
    }
    match (group, gm.subcommand()) {
        ("doctor", _) => doctor::run(gm.get_flag("json")),
        ("hook", _) => hook::run(
            gm.get_one::<String>("harness").map_or("", String::as_str),
            gm.get_one::<String>("event").map_or("", String::as_str),
            &hook::Opts {
                from_plugin: gm.get_flag("from-plugin"),
                bus: gm.get_one::<String>("bus").cloned(),
                repo: gm.get_one::<String>("repo").cloned(),
                session: gm.get_one::<String>("session").cloned(),
            },
        ),
        ("bus", _) => bus::run(gm),
        ("converge", _) => converge_cmd::run(gm),
        ("forge", _) => forge_cmd::run(gm),
        ("team", _) => team_cmd::run(gm),
        ("serve", _) => serve_cmd::run(gm),
        ("drive", _) => drive_cmd::run(gm),
        ("audit", _) => audit::run(gm),
        ("usage", _) => usage::run(gm),
        ("retention", _) => retention_cmd::run(gm),
        ("status", _) => status_cmd::run(gm),
        ("otel", _) => otel::run(gm),
        ("review", _) => review::run(gm),
        ("peripheral", _) => peripheral::run(gm),
        ("lab", _) => lab::run(gm),
        ("scan", _) => scan_cmd::run(gm),
        ("loop", _) => loop_cmd::run(gm),
        ("inchworm", _) => inchworm_cmd::run(gm),
        ("dag", _) => dag::run(gm),
        ("canary", _) => canary_cmd::run(gm),
        ("fun", _) => fun_cmd::run(gm),
        ("wait", _) => wait_cmd::run(gm),
        ("adapter", _) => adapter_cmd::run(gm),
        ("run", _) => run_cmd::run(gm),
        ("code-claims", _) => code_claims_cmd::run(gm),
        ("git-hook", _) => {
            let name = gm.get_one::<String>("name").map_or("", String::as_str);
            let args: Vec<OsString> = gm
                .get_many::<OsString>("args")
                .map_or_else(Vec::new, |v| v.cloned().collect());
            git_hook::run(name, &args)
        }
        ("ci", Some(("ascii-art", am))) => {
            let paths: Vec<String> = am
                .get_many::<String>("paths")
                .map_or_else(Vec::new, |v| v.cloned().collect());
            let mode = am.get_one::<String>("as").map(|m| match m.as_str() {
                "card" => ascii_art::Mode::Card,
                "diagram" => ascii_art::Mode::Diagram,
                _ => ascii_art::Mode::Markdown,
            });
            ascii_art::run_cli(&paths, mode)
        }
        ("ci", Some(("no-personal", nm))) => {
            if let Some(w) = nm.get_one::<String>("hash-word") {
                let w = w.to_ascii_lowercase();
                let h = format!("{:016x}", foremain_core::personal::word_hash(&w));
                println!(
                    "    ({}, 0x{}_{}_{}_{}),",
                    w.len(),
                    &h[0..4],
                    &h[4..8],
                    &h[8..12],
                    &h[12..16]
                );
                return ExitCode::SUCCESS;
            }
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
