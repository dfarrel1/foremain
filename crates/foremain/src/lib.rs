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
pub mod ask_cmd;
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
pub mod fleet_cmd;
pub mod fleet_failover;
pub mod fleet_return;
pub mod focus;
pub mod forge_cmd;
pub mod fun_cmd;
pub mod git_hook;
pub mod hook;
pub mod hunger_act;
pub mod hunger_cmd;
pub mod hunt_cmd;
pub mod inchworm_cmd;
pub mod instructions;
pub mod issue_cmd;
pub mod lab;
pub mod lane_cmd;
pub mod leaf_cmd;
pub mod loop_cmd;
pub mod no_personal;
pub mod otel;
pub mod output;
pub mod peripheral;
pub mod place;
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
pub mod status_efforts;
pub mod status_links;
pub mod team_cmd;
pub mod tools;
pub mod track_cmd;
pub mod track_start;
pub mod usage;
pub mod user_config;
pub mod wait_cmd;
pub mod waits_cmd;
mod waits_files;

#[cfg(test)]
mod config_golden;

/// Exit code of an unbuilt command.
pub const EXIT_NOT_BUILT: u8 = foremain_core::refusal::Exit::Usage.code();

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

/// One command group of design section 8.1: its name, purpose and verbs,
/// how its command tree is built and how it runs. A group with no verbs is a
/// single command. Adding a command is one row of [`COMMANDS`].
#[derive(Debug)]
pub struct CommandSpec {
    /// Subcommand name.
    pub name: &'static str,
    /// The area `foremain --help` lists it under.
    pub area: Area,
    /// One-line purpose.
    pub about: &'static str,
    /// Verbs under it, empty for a single command.
    pub verbs: &'static [&'static str],
    /// Its command tree.
    pub command: fn(&CommandSpec) -> Command,
    /// Run it with the group's matches.
    pub run: fn(&ArgMatches, &repo::Ctx, &mut repo::Io<'_>) -> Code,
}

/// The command surface of design section 8.1, one row per group;
/// `foremain --help` lists it by area, in this order within each area.
pub const COMMANDS: &[CommandSpec] = &[
    CommandSpec {
        name: "doctor",
        area: Area::Repo,
        about: "Dependencies, PATH order and config directories",
        verbs: &[],
        command: |s| Command::new(s.name).about(s.about).arg(output::json_flag()),
        run: |m, ctx, io| Code::Injected(doctor::run(m.get_flag("json"), ctx, io)),
    },
    CommandSpec {
        name: "adapter",
        area: Area::Guards,
        about: "Write, remove or show one harness's wiring; dry run by default",
        verbs: &["install", "uninstall", "status"],
        command: |_| adapter_cmd::command(),
        // skills_install still prints to standard output (#140 changes it).
        run: |m, ctx, _| {
            Code::Process(ExitCode::from(repo::with_process_io(|io| {
                adapter_cmd::run(m, ctx, io)
            })))
        },
    },
    CommandSpec {
        name: "run",
        area: Area::Guards,
        about: "Start any agent with session registration, cold start and a post-exit check",
        verbs: &[],
        command: |_| run_cmd::command(),
        run: |m, _, _| Code::Process(run_cmd::run(m)),
    },
    CommandSpec {
        name: "hook",
        area: Area::Guards,
        about: "Every hook, for every harness",
        verbs: &[],
        command: |s| hook_args(Command::new(s.name).about(s.about)),
        run: |m, _, _| Code::Process(hook_run(m)),
    },
    CommandSpec {
        name: "git-hook",
        area: Area::Guards,
        about: "Git hook dispatcher: foremAIn's checks, then the repo's own hook",
        verbs: &[],
        command: |_| git_hook_command(),
        run: |m, _, _| Code::Process(git_hook_run(m)),
    },
    CommandSpec {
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
        command: |_| track_cmd::command(),
        run: |m, ctx, io| Code::Injected(track_cmd::run(m, ctx, io)),
    },
    CommandSpec {
        name: "issue",
        area: Area::Tracks,
        about: "Take, release, list and check issues, so teammates and their agents never work on the same one",
        verbs: &["take", "release", "list", "check"],
        command: |_| issue_cmd::command(),
        run: |m, ctx, io| Code::Injected(issue_cmd::run(m, ctx, io)),
    },
    CommandSpec {
        name: "bus",
        area: Area::Bus,
        about: "Post and read messages between sessions",
        verbs: &[
            "post", "read", "tail", "ack", "cursor", "mcp", "service", "watch",
        ],
        command: |_| bus::command(),
        run: |m, _, _| Code::Process(bus::run(m)),
    },
    CommandSpec {
        name: "status",
        area: Area::Sessions,
        about: "Job runners' slots, held jobs, stalled sessions and open pull requests' checks; posted to the bus by the keeper when a line changes; `status efforts`: the effort board",
        verbs: &["efforts"],
        command: |_| status_cmd::command(),
        run: |m, ctx, io| Code::Injected(status_cmd::run(m, ctx, io)),
    },
    CommandSpec {
        name: "ask",
        area: Area::Sessions,
        about: "Ask about an effort, a pull request, a lane or a machine: the board's facts, each with its source",
        verbs: &[],
        command: |_| ask_cmd::command(),
        run: |m, ctx, io| Code::Injected(ask_cmd::run(m, ctx, io)),
    },
    CommandSpec {
        name: "top",
        area: Area::Sessions,
        about: "Live view of every session of every harness",
        verbs: &[],
        command: sessions_command,
        run: |m, _, _| sessions_run("top", m),
    },
    CommandSpec {
        name: "lens",
        area: Area::Sessions,
        about: "Live side-pane view of any harness's actions, asks and optional local guide",
        verbs: &[],
        command: sessions_command,
        run: |m, _, _| sessions_run("lens", m),
    },
    CommandSpec {
        name: "asks",
        area: Area::Sessions,
        about: "The needs-you queue in a terminal",
        verbs: &["list", "answer", "dismiss", "raise"],
        command: sessions_command,
        run: |m, _, _| sessions_run("asks", m),
    },
    CommandSpec {
        name: "map",
        area: Area::Sessions,
        about: "Text work map: tracks, sessions, open asks, recent bus traffic",
        verbs: &[],
        command: sessions_command,
        run: |m, _, _| sessions_run("map", m),
    },
    CommandSpec {
        name: "sessions",
        area: Area::Sessions,
        about: "Find, reopen, name and publish sessions",
        verbs: &[
            "scan",
            "open",
            "name",
            "publish",
            "keeper",
            "overwatch",
            "handoff",
        ],
        command: sessions_command,
        run: |m, _, _| sessions_run("sessions", m),
    },
    CommandSpec {
        name: "worktree",
        area: Area::Tools,
        about: "Remove worktrees whose branch is proven merged",
        verbs: &["reap"],
        command: verbs_command,
        run: |m, ctx, io| tools_run("worktree", m, ctx, io),
    },
    CommandSpec {
        name: "coldstart",
        area: Area::Tools,
        about: "Leave, run, view or remove this repo's cold-start marker",
        verbs: &["leave", "check", "show", "clear"],
        command: verbs_command,
        run: |m, ctx, io| tools_run("coldstart", m, ctx, io),
    },
    CommandSpec {
        name: "closeout",
        area: Area::Tools,
        about: "The cleanliness checks, each result, and the verdict",
        verbs: &["check"],
        command: verbs_command,
        run: |m, ctx, io| tools_run("closeout", m, ctx, io),
    },
    CommandSpec {
        name: "check",
        area: Area::Repo,
        about: "Run the repo's check: and record the result",
        verbs: &["run"],
        command: verbs_command,
        run: |m, _, _| Code::Process(unbuilt("check", m)),
    },
    CommandSpec {
        name: "next-id",
        area: Area::Tools,
        about: "Next free record number across every remote branch",
        verbs: &[],
        command: |s| {
            tools::single_command(s.name)
                .map_or_else(|| stub(s.name).about(s.about), |c| c.about(s.about))
        },
        run: |m, ctx, io| tools_run("next-id", m, ctx, io),
    },
    CommandSpec {
        name: "config",
        area: Area::Repo,
        about: "The effective config; migrate a version 1 marker",
        verbs: &["get", "show", "migrate"],
        command: |_| config_cmd::command(),
        run: |m, ctx, io| Code::Injected(config_cmd::run(m, ctx, io)),
    },
    CommandSpec {
        name: "adopt",
        area: Area::Repo,
        about: "Write .foremain.yaml and ignore lines; copy chosen templates",
        verbs: &[],
        command: |_| config_cmd::adopt_command(),
        run: |m, ctx, io| Code::Injected(config_cmd::adopt(m, ctx, io)),
    },
    CommandSpec {
        name: "instructions",
        area: Area::Repo,
        about: "Write or refresh the managed block in a harness's instruction file",
        verbs: &["render"],
        command: verbs_command,
        run: |m, _, _| Code::Process(unbuilt("instructions", m)),
    },
    CommandSpec {
        name: "memory",
        area: Area::Tools,
        about: "Copy missing memory seeds; report the memory index size",
        verbs: &["seed", "budget"],
        command: verbs_command,
        run: |m, ctx, io| tools_run("memory", m, ctx, io),
    },
    CommandSpec {
        name: "room",
        area: Area::Tools,
        about: "Who holds the disk: the largest folders and their leases",
        verbs: &["list", "take", "end", "back"],
        command: verbs_command,
        run: |m, ctx, io| tools_run("room", m, ctx, io),
    },
    CommandSpec {
        name: "scratch",
        area: Area::Tools,
        about: "Report and clean session temp space",
        verbs: &["sweep", "watch", "report"],
        command: verbs_command,
        run: |m, ctx, io| tools_run("scratch", m, ctx, io),
    },
    CommandSpec {
        name: "pr",
        area: Area::Tools,
        about: "Predict which open PRs conflict",
        verbs: &["overlap"],
        command: verbs_command,
        run: |m, ctx, io| tools_run("pr", m, ctx, io),
    },
    CommandSpec {
        name: "prose",
        area: Area::Tools,
        about: "Advisory scan of a draft for phrases and references a cold reader cannot use",
        verbs: &["scan"],
        command: verbs_command,
        run: |m, ctx, io| tools_run("prose", m, ctx, io),
    },
    CommandSpec {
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
        command: verbs_command,
        run: ci_run,
    },
    CommandSpec {
        name: "fun",
        area: Area::Tools,
        about: "Draw a card; check flashcards against their source docs",
        verbs: &["deal", "check", "weights", "off", "on", "stats"],
        command: |_| fun_cmd::command(),
        run: |m, ctx, io| Code::Injected(fun_cmd::run(m, ctx, io)),
    },
    CommandSpec {
        name: "loop",
        area: Area::Tools,
        about: "The keep/discard loop",
        verbs: &["new", "run", "status", "stop", "finish"],
        command: |_| loop_cmd::command(),
        run: |m, ctx, io| Code::Injected(loop_cmd::run(m, ctx, io)),
    },
    CommandSpec {
        name: "code-claims",
        area: Area::Repo,
        about: "Check code claims (\"X does Y\", cited as path:line) at a commit (design 29.5)",
        verbs: &["check"],
        command: |_| code_claims_cmd::command(),
        run: |m, ctx, io| Code::Injected(code_claims_cmd::run(m, ctx, io)),
    },
    CommandSpec {
        name: "scan",
        area: Area::Repo,
        about: "Scan agent configuration of every installed harness",
        verbs: &[],
        command: |_| scan_cmd::command(),
        run: |m, ctx, io| Code::Injected(scan_cmd::run(m, ctx, io)),
    },
    CommandSpec {
        name: "converge",
        area: Area::Forge,
        about: "Pull this machine's desired state from a signed git repo and converge",
        verbs: &["init", "status", "service"],
        command: |_| converge_cmd::command(),
        run: |m, ctx, io| Code::Injected(converge_cmd::run(m, ctx, io)),
    },
    CommandSpec {
        name: "fleet",
        area: Area::Team,
        about: "The fleet store: what every machine shares so another can take over its work (design 45)",
        verbs: &["sync", "path", "status", "failover"],
        command: |_| fleet_cmd::command(),
        run: |m, ctx, io| Code::Injected(fleet_cmd::run(m, ctx, io)),
    },
    CommandSpec {
        name: "hunger",
        area: Area::Team,
        about: "How hard foremAIn uses the machines and accounts it has, within this deployment's limits (design 46)",
        verbs: &["set", "history"],
        command: |_| hunger_cmd::command(),
        run: |m, ctx, io| Code::Injected(hunger_cmd::run(m, ctx, io)),
    },
    CommandSpec {
        name: "hunt",
        area: Area::Team,
        about: "Find work that looks alive and is not, with its evidence and cause; a dry run",
        verbs: &[],
        command: |_| hunt_cmd::command(),
        run: |m, ctx, io| Code::Injected(hunt_cmd::run(m, ctx, io)),
    },
    CommandSpec {
        name: "lane",
        area: Area::Team,
        about: "Lanes and their leases in the fleet store: which machine may work each lane (design 45.4)",
        verbs: &["take", "start", "release", "fold", "show", "list"],
        command: |_| lane_cmd::command(),
        run: |m, ctx, io| Code::Injected(lane_cmd::run(m, ctx, io)),
    },
    CommandSpec {
        name: "team",
        area: Area::Team,
        about: "A team of people, each with their own party, machines and agents (design 20)",
        verbs: &["create", "invite", "join", "admit", "remove", "status"],
        command: |_| team_cmd::command(),
        run: |m, ctx, io| Code::Injected(team_cmd::run(m, ctx, io)),
    },
    CommandSpec {
        name: "forge",
        area: Area::Forge,
        about: "The repository's forge: status, pull requests, checks, reviews, signed notes",
        verbs: &["status", "pr", "note"],
        command: |_| forge_cmd::command(),
        run: |m, ctx, io| Code::Injected(forge_cmd::run(m, ctx, io)),
    },
    CommandSpec {
        name: "drive",
        area: Area::Sessions,
        about: "Start, prompt and stop sessions on the computer that holds the accounts",
        verbs: drive_cmd::BUILT,
        command: |_| drive_cmd::command(),
        run: |m, ctx, io| Code::Injected(drive_cmd::run(m, ctx, io)),
    },
    CommandSpec {
        name: "serve",
        area: Area::Phone,
        about: "Serve the phone page on a private listener",
        verbs: &["run", "pair", "revoke", "status"],
        command: |_| serve_cmd::command(),
        run: |m, ctx, io| Code::Injected(serve_cmd::run(m, ctx, io)),
    },
    CommandSpec {
        name: "prompt-line",
        area: Area::Sessions,
        about: "One short line for a shell prompt",
        verbs: &[],
        command: verbs_command,
        run: |m, _, _| Code::Process(unbuilt("prompt-line", m)),
    },
    CommandSpec {
        name: "audit",
        area: Area::Audit,
        about: "A receipt of the time and money your agents wasted, from the logs on this computer (design 35)",
        verbs: &[],
        command: |_| audit::command(),
        run: |m, ctx, io| Code::Injected(audit::run(m, ctx, io)),
    },
    CommandSpec {
        name: "wait",
        area: Area::Bus,
        about: "Wait in the shell for a pull request, job, bus message or file, then print one line",
        verbs: &["pr", "job", "bus", "file"],
        command: |_| wait_cmd::command(),
        run: |m, ctx, io| Code::Injected(wait_cmd::run(m, ctx, io)),
    },
    CommandSpec {
        name: "waits",
        area: Area::Sessions,
        about: "Everything that waits now, for whom and how long, those past their limit first",
        verbs: &[],
        command: |_| waits_cmd::command(),
        run: |m, ctx, io| Code::Injected(waits_cmd::run(m, ctx, io)),
    },
    CommandSpec {
        name: "usage",
        area: Area::Audit,
        about: "Token use by every session, from the harnesses' own records (design 24)",
        verbs: &["scan"],
        command: |_| usage::command(),
        run: |m, _, io| Code::Injected(usage::run(m, io)),
    },
    CommandSpec {
        name: "retention",
        area: Area::Audit,
        about: "Remove what is older than the retention period from every store foremAIn writes (design 39.10)",
        verbs: &[],
        command: |_| retention_cmd::command(),
        run: |m, ctx, io| Code::Injected(retention_cmd::run(m, ctx, io)),
    },
    CommandSpec {
        name: "otel",
        area: Area::Audit,
        about: "OpenTelemetry export of sessions, model calls, tool calls and hooks (design 26)",
        verbs: &["export", "flush", "report"],
        command: |_| otel::command(),
        run: |m, ctx, io| Code::Injected(otel::run(m, ctx, io)),
    },
    CommandSpec {
        name: "review",
        area: Area::Tools,
        about: "Read-only review of this change (design 15.2); model reviews of the day's records against a doctrine (design 15.10)",
        verbs: &["inchworm"],
        command: |_| review::command(),
        run: |m, ctx, io| Code::Injected(review::run(m, ctx, io)),
    },
    CommandSpec {
        name: "inchworm",
        area: Area::Tools,
        about: "The inchworm gate for runs over 30 minutes (design 38)",
        verbs: &["check", "fix", "status"],
        command: |_| inchworm_cmd::command(),
        run: |m, _, io| Code::Injected(inchworm_cmd::run(m, io)),
    },
    CommandSpec {
        name: "dag",
        area: Area::Tracks,
        about: "The work graph: expected work as data, reconciled against what can be observed (design 43)",
        verbs: &[
            "validate",
            "status",
            "drift",
            "reconcile",
            "order",
            "claim",
            "take",
            "rootcause",
            "approve",
        ],
        command: |_| dag::command(),
        run: |m, ctx, io| Code::Injected(dag::run(m, ctx, io)),
    },
    CommandSpec {
        name: "leaf",
        area: Area::Phone,
        about: "Pages an agent makes and a person answers on any device; the answer returns as a typed event (docs/leaf-errors.md)",
        verbs: leaf_cmd::BUILT,
        command: |_| leaf_cmd::command(),
        run: |m, _, _| Code::Process(leaf_cmd::run(m)),
    },
    CommandSpec {
        name: "canary",
        area: Area::Tools,
        about: "Check the runtime priors catalog against the agent CLIs, tools and layers it describes (design 44)",
        verbs: &["list", "run"],
        command: |_| canary_cmd::command(),
        run: |m, ctx, io| Code::Injected(canary_cmd::run(m, ctx, io)),
    },
    CommandSpec {
        name: "lab",
        area: Area::Tools,
        about: "Controlled experiments on teams of agents (docs/experiments.md)",
        verbs: &["plan", "run", "report"],
        command: |_| lab::command(),
        run: |m, ctx, io| Code::Injected(lab::run(m, ctx, io)),
    },
    CommandSpec {
        name: "peripheral",
        area: Area::Peripheral,
        about: "Peripheral awareness: the context sessions start with, per machine; `foremain converge` places it (design 30)",
        verbs: &["fingerprint", "diff", "fleet", "converge"],
        command: |_| peripheral::command(),
        run: |m, _, _| Code::Process(peripheral::run(m)),
    },
];

fn rest() -> Arg {
    Arg::new("args")
        .num_args(0..)
        .trailing_var_arg(true)
        .allow_hyphen_values(true)
        .help("Arguments (this command is designed, not built)")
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
        .arg(output::json_flag())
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

/// The argument every "designed, not built" command takes; it marks the
/// command as unbuilt.
const NOT_BUILT_ARGS: &str = "args";

/// A "designed, not built" command: hidden, and it takes any arguments.
pub(crate) fn stub(name: &'static str) -> Command {
    Command::new(name).arg(rest()).hide(true)
}

/// True when `path` (a group and optionally a verb) is a built command: it
/// is in the tree and is not a stub, and when it needs a verb, one of its
/// verbs is built.
pub fn is_built(path: &[&str]) -> bool {
    let mut c = command();
    for p in path {
        match c.find_subcommand(p) {
            Some(s) => c = s.clone(),
            None => return false,
        }
    }
    built(&c)
}

fn built(c: &Command) -> bool {
    let stub = c.is_hide_set()
        && c.get_arguments()
            .any(|a| a.get_id() == NOT_BUILT_ARGS && a.is_positional());
    !stub && (!c.is_subcommand_required_set() || c.get_subcommands().any(built))
}

/// The command of a group the sessions module builds, with the row's about.
fn sessions_command(s: &CommandSpec) -> Command {
    sessions::command(s.name)
        .unwrap_or_else(|| stub(s.name))
        .about(s.about)
}

/// A group built verb by verb: each verb another module builds, the rest
/// stubs; a group none of whose verbs is built is hidden. A group with no
/// verbs is a stub.
fn verbs_command(s: &CommandSpec) -> Command {
    if s.verbs.is_empty() {
        return stub(s.name).about(s.about);
    }
    let mut sub = Command::new(s.name)
        .about(s.about)
        .subcommand_required(true);
    for v in s.verbs {
        sub = sub.subcommand(match (s.name, *v) {
            ("ci", "no-personal") => no_personal_command(),
            ("ci", "ascii-art") => ascii_art_command(),
            ("ci", "track-lint") => Command::new("track-lint")
                .about("Every track record parses, has no duplicate keys and is keyed by its file name")
                .arg(output::json_flag()),
            _ => tools::verb_command(s.name, v).unwrap_or_else(|| stub(v)),
        });
    }
    if sub.get_subcommands().all(Command::is_hide_set) {
        sub = sub.hide(true);
    }
    sub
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
    for g in COMMANDS {
        root = root.subcommand((g.command)(g));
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
    let rows: Vec<(Area, String, String)> = COMMANDS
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

/// Parse `args` and run the command.
pub fn main_with<I, T>(args: I) -> ExitCode
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    let args: Vec<OsString> = args.into_iter().map(Into::into).collect();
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
    let ctx = repo::Ctx::from_process();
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
#[derive(Debug)]
pub enum Code {
    /// The command read `ctx` and wrote to `io`.
    Injected(u8),
    /// The command ran against the process's own surroundings.
    Process(ExitCode),
}

/// Parse `args` and run the command against supplied surroundings; returns
/// the exit code. A command whose row in [`COMMANDS`] returns
/// [`Code::Injected`] reads only `ctx` and writes only to `io`. The others
/// run against the process's own surroundings, and their exit code is
/// reported as 0, 2 (not built) or 1.
pub fn run_with(args: Vec<OsString>, ctx: &repo::Ctx, io: &mut repo::Io<'_>) -> u8 {
    match run_inner(args, ctx, io) {
        Code::Injected(c) => c,
        Code::Process(c) if c == ExitCode::SUCCESS => 0,
        Code::Process(c) if c == ExitCode::from(EXIT_NOT_BUILT) => EXIT_NOT_BUILT,
        Code::Process(_) => 1,
    }
}

/// The verb a group runs when it is named alone: the one that lists or
/// reports, never one that writes. A group not named here still asks for
/// its verb.
pub const LISTING_VERBS: &[(&str, &str)] = &[
    ("asks", "list"),
    ("closeout", "check"),
    ("config", "show"),
    ("fleet", "status"),
    ("lane", "list"),
    ("scratch", "report"),
];

/// `args` with the listing verb added when they are a group alone.
fn with_listing_verb(mut args: Vec<OsString>) -> Vec<OsString> {
    if args.len() == 2
        && let Some(group) = args[1].to_str()
        && let Some((_, verb)) = LISTING_VERBS.iter().find(|(g, _)| *g == group)
    {
        args.push(OsString::from(*verb));
    }
    args
}

fn run_inner(args: Vec<OsString>, ctx: &repo::Ctx, io: &mut repo::Io<'_>) -> Code {
    let matches = match command().try_get_matches_from(with_listing_verb(args)) {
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
    let Some((group, gm)) = matches.subcommand() else {
        return Code::Injected(2);
    };
    match COMMANDS.iter().find(|g| g.name == group) {
        Some(g) => (g.run)(gm, ctx, io),
        None => Code::Process(unbuilt(group, gm)),
    }
}

/// "designed, not built" for `group` and the verb `m` names, if any.
fn unbuilt(group: &str, m: &ArgMatches) -> ExitCode {
    match m.subcommand_name() {
        Some(verb) => not_built(&format!("{group} {verb}")),
        None => not_built(group),
    }
}

/// Run a group the sessions module builds.
fn sessions_run(group: &str, m: &ArgMatches) -> Code {
    Code::Process(sessions::dispatch(group, m).unwrap_or_else(|| unbuilt(group, m)))
}

/// Run a group the tools module builds.
fn tools_run(group: &str, m: &ArgMatches, ctx: &repo::Ctx, io: &mut repo::Io<'_>) -> Code {
    match tools::dispatch(group, m.subcommand(), m, ctx, io) {
        Some(c) => Code::Injected(c),
        None => Code::Process(unbuilt(group, m)),
    }
}

fn hook_run(gm: &ArgMatches) -> ExitCode {
    hook::run(
        gm.get_one::<String>("harness").map_or("", String::as_str),
        gm.get_one::<String>("event").map_or("", String::as_str),
        &hook::Opts {
            from_plugin: gm.get_flag("from-plugin"),
            bus: gm.get_one::<String>("bus").cloned(),
            repo: gm.get_one::<String>("repo").cloned(),
            session: gm.get_one::<String>("session").cloned(),
        },
    )
}

fn git_hook_run(gm: &ArgMatches) -> ExitCode {
    let name = gm.get_one::<String>("name").map_or("", String::as_str);
    let args: Vec<OsString> = gm
        .get_many::<OsString>("args")
        .map_or_else(Vec::new, |v| v.cloned().collect());
    git_hook::run(name, &args)
}

fn ci_run(gm: &ArgMatches, ctx: &repo::Ctx, io: &mut repo::Io<'_>) -> Code {
    if let Some(("track-lint", lm)) = gm.subcommand() {
        return Code::Injected(match repo::Repo::discover(ctx) {
            Ok(r) => track_cmd::lint(lm.get_flag("json"), &r, io).unwrap_or(1),
            Err(e) => {
                let _ = writeln!(io.err, "foremain ci track-lint: {e}");
                1
            }
        });
    }
    if let Some(code) = tools::dispatch("ci", gm.subcommand(), gm, ctx, io) {
        return Code::Injected(code);
    }
    match gm.subcommand() {
        Some(("ascii-art", am)) => {
            let paths: Vec<String> = am
                .get_many::<String>("paths")
                .map_or_else(Vec::new, |v| v.cloned().collect());
            let mode = am.get_one::<String>("as").map(|m| match m.as_str() {
                "card" => ascii_art::Mode::Card,
                "diagram" => ascii_art::Mode::Diagram,
                _ => ascii_art::Mode::Markdown,
            });
            Code::Injected(ascii_art::run_cli(&paths, mode, io))
        }
        Some(("no-personal", nm)) => {
            if let Some(w) = nm.get_one::<String>("hash-word") {
                let w = w.to_ascii_lowercase();
                let h = format!("{:016x}", foremain_core::personal::word_hash(&w));
                say!(
                    io.out,
                    "    ({}, 0x{}_{}_{}_{}),",
                    w.len(),
                    &h[0..4],
                    &h[4..8],
                    &h[8..12],
                    &h[12..16]
                );
                return Code::Injected(0);
            }
            let root = nm.get_one::<String>("root").map_or(".", String::as_str);
            Code::Injected(no_personal::run_cli(
                root,
                nm.get_one::<String>("needles").map(String::as_str),
                nm.get_flag("json"),
                ctx,
                io,
            ))
        }
        _ => Code::Process(unbuilt("ci", gm)),
    }
}
