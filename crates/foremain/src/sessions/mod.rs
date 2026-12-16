//! Phase 6 (design 17): `foremain top`, `foremain sessions *`,
//! `foremain asks`, `foremain map`, the keeper and Overwatch units, and the
//! `asks.deliver` hook handler.
//!
//! Decisions live in `foremain-core` (`session_view`, `recover`, `ask`,
//! `map`) and the transcript readers in `foremain-adapters`; these modules
//! gather facts and act.

pub mod account_setup;
pub mod accounts;
pub mod ask_sync;
pub mod asks;
pub mod asks_remote;
pub mod budget;
pub mod checkpoint;
pub mod collect;
pub mod ctx;
pub mod handoff;
pub mod keeper;
pub mod ledger;
pub mod lens;
pub mod limits;
pub mod maps;
pub mod queue;
pub mod recover;
pub mod refs;
pub mod remote;
pub mod restore;
pub mod terminal;
pub mod top;

use std::io::{IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Arg, ArgAction, ArgMatches, Command};
use foremain_core::ask::{AskStatus, Raise};
use foremain_core::map::{BusLine, TrackLine, WorkMap};
use foremain_core::session_view::{self, Snapshot};

use ctx::Ctx;

fn flag(name: &'static str, help: &'static str) -> Arg {
    Arg::new(name)
        .long(name)
        .action(ArgAction::SetTrue)
        .help(help)
}

fn json() -> Arg {
    flag("json", "Print the result as JSON")
}

/// The command for a group this module builds.
pub fn command(group: &str) -> Option<Command> {
    Some(match group {
        "top" => Command::new("top")
            .about("Live view of every session of every harness on this and other computers; waiting-for-you first")
            .arg(flag("json", "Print this computer's sessions once, as JSON (what other computers read)"))
            .arg(Arg::new("hosts").long("hosts").value_name("A,B").help("Other computers to read over SSH [default: sessions.machines in the foremain config]"))
            .arg(flag("once", "Print one frame as plain text and exit"))
            .arg(Arg::new("width").long("width").value_name("COLUMNS").default_value("140").value_parser(clap::value_parser!(u16)).help("With --once: the frame's width"))
            .arg(Arg::new("queue").long("queue").value_name("DIR").requires("json").help("With --json: print a job queue folder's jobs as rows instead of sessions (the row source for a computer that runs jobs)"))
            .arg(Arg::new("machine").long("machine").value_name("NAME").requires("queue").help("With --queue: the computer the jobs run on [default: this computer]")),
        "lens" => Command::new("lens")
            .about("Live side-pane view of any harness's actions, asks and optional local Ollama guide")
            .arg(Arg::new("harness").long("harness").value_name("HARNESS").help("Filter to one harness (claude-code, antigravity, gemini, codex, ...)"))
            .arg(Arg::new("session").long("session").value_name("ID").help("Filter to one session id or prefix"))
            .arg(Arg::new("limit").long("limit").value_name("N").default_value("40").value_parser(clap::value_parser!(usize)).help("Maximum recent events to display"))
            .arg(flag("once", "Print one plain-text snapshot and exit"))
            .arg(json())
            .arg(flag("guide", "Opt in to $0 local Ollama narration (off by default)"))
            .arg(Arg::new("ollama-addr").long("ollama-addr").value_name("HOST:PORT").default_value(lens::DEFAULT_OLLAMA_ADDR).help("Local Ollama HTTP address for --guide"))
            .arg(Arg::new("ollama-model").long("ollama-model").value_name("MODEL").default_value(lens::DEFAULT_OLLAMA_MODEL).help("Local Ollama model name for --guide")),
        "map" => Command::new("map")
            .about("Text work map: tracks, sessions, open asks, recent bus traffic")
            .arg(Arg::new("repo").value_name("REPO").help("Repository [default: the current one]"))
            .arg(Arg::new("bus").long("bus").value_name("NAME").help("Bus to read [default: the repository's declared bus]"))
            .arg(json()),
        "asks" => Command::new("asks")
            .about("The needs-you queue: raise, list, answer and dismiss asks")
            .subcommand_required(true)
            .subcommand(
                Command::new("list")
                    .about("Open asks, oldest first (--all adds answered and dismissed ones)")
                    .arg(flag("all", "Also show answered and dismissed asks"))
                    .arg(json()),
            )
            .subcommand(
                Command::new("answer")
                    .about("Answer an ask; it is delivered into the asking session's next turn")
                    .arg(Arg::new("id").required(true).value_name("ID").help("Ask id or a unique prefix"))
                    .arg(Arg::new("answer").required(true).num_args(1..).value_name("ANSWER").help("An offered answer's number, or the answer text")),
            )
            .subcommand(
                Command::new("dismiss")
                    .about("Dismiss an ask; the asking session is told on its next turn")
                    .arg(Arg::new("id").required(true).value_name("ID"))
                    .arg(Arg::new("reason").long("reason").value_name("TEXT")),
            )
            .subcommand(
                Command::new("raise")
                    .about("Raise an ask from a session's shell; the answer arrives with the session's next prompt")
                    .arg(Arg::new("question").required(true).value_name("QUESTION"))
                    .arg(Arg::new("option").long("option").short('o').action(ArgAction::Append).value_name("ANSWER").help("An offered answer (repeat; a leading * marks the recommended one)"))
                    .arg(Arg::new("why").long("why").value_name("TEXT").help("Why it needs a person"))
                    .arg(Arg::new("if-silent").long("if-silent").value_name("TEXT").help("What the session does if nobody answers"))
                    .arg(Arg::new("route").long("route").value_name("ROUTE").default_value("self").help("self, person:<handle>, role:<name> or team"))
                    .arg(json()),
            ),
        "sessions" => sessions_command(),
        _ => return None,
    })
}

#[allow(clippy::too_many_lines)]
fn sessions_command() -> Command {
    let terminal = || {
        Arg::new("terminal").long("terminal").value_name("iterm|wezterm|tmux").help("Terminal to open tabs in [default: sessions.terminal, then iTerm2 or WezTerm on macOS, tmux elsewhere]")
    };
    Command::new("sessions")
        .about("Find, reopen, name and publish sessions; the keeper and Overwatch")
        .subcommand_required(true)
        .subcommand(
            Command::new("scan")
                .about("Sessions whose transcript changed recently and whose process died")
                .arg(Arg::new("hours").long("hours").value_name("N").default_value("24").value_parser(clap::value_parser!(f64)))
                .arg(json()),
        )
        .subcommand(
            Command::new("open")
                .about("Reopen sessions in named tabs, in their original harness and permission mode")
                .long_about("Reopen sessions in named tabs, in their original harness and permission mode.\n\nSpecs come as arguments or one per line on standard input: <session-id>|<tab name>|<kick|->, the id optionally prefixed with <harness>: (claude-code, codex).")
                .arg(Arg::new("specs").num_args(0..).value_name("SPEC"))
                .arg(terminal())
                .arg(Arg::new("prompt-file").long("prompt-file").value_name("FILE").help("Restart prompt for kicked sessions"))
                .arg(flag("kick", "Send the restart prompt to specs marked kick"))
                .arg(flag("skip-permissions", "Start with the harness's permission-skipping flag instead of the recorded mode"))
                .arg(flag("dry-run", "Print the plan and the launcher scripts; write and open nothing")),
        )
        .subcommand(
            Command::new("name")
                .about("Record a tab name and apply it now")
                .arg(Arg::new("session").required(true))
                .arg(Arg::new("name").required(true))
                .arg(terminal()),
        )
        .subcommand(
            Command::new("publish")
                .about("Post this computer's session summaries to the bus (only those that changed)")
                .arg(Arg::new("bus").long("bus").value_name("NAME").help("[default: sessions.bus in the foremain config]"))
                .arg(flag("loop", "Keep publishing"))
                .arg(Arg::new("every").long("every").value_name("SECONDS").default_value("300").value_parser(clap::value_parser!(u64))),
        )
        .subcommand(
            Command::new("resolve")
                .about("Find one session by <harness>:<id>, an id prefix, a tab name or track:<name>")
                .arg(Arg::new("ref").required(true).value_name("REF"))
                .arg(flag("hosts", "Also search the computers in sessions.machines (over SSH)"))
                .arg(json()),
        )
        .subcommand(
            Command::new("context")
                .about("Each live session's context size, recent turns, routine share and role; with REF, a redacted, harness-neutral handoff packet for that session")
                .arg(Arg::new("ref").value_name("REF"))
                .arg(flag("hosts", "Also search the computers in sessions.machines (over SSH)"))
                .arg(json()),
        )
        .subcommand(
            Command::new("accounts")
                .about("Each harness account on this computer: its sessions, usage per limit with reset times, MAXED")
                .arg(flag("refresh", "Collect now instead of reading the cache (at most every 10 minutes otherwise)"))
                .arg(json())
                .subcommand(
                    Command::new("add")
                        .about("Make ~/.claude-acct-<NAME> and start Claude Code in it for its one sign-in (design 31.9)")
                        .arg(Arg::new("name").value_name("NAME").required(true))
                        .arg(Arg::new("program").long("program").value_name("PATH").default_value("claude").help("The Claude Code program")),
                )
                .subcommand(
                    Command::new("keychain")
                        .about("Claude Code's login-keychain items by name (never a secret), each account directory, and whether sign-ins are per directory or shared (macOS, design 31.9)")
                        .arg(json()),
                ),
        )
        .subcommand(handoff::command())
        .subcommand(ledger::command())
        .subcommand(
            Command::new("checkpoint")
                .about("Push each ledger session's uncommitted work and unpushed commits to refs/foremain/wip/<session>, leaving its branch, index and files untouched (design 36.4)")
                .arg(Arg::new("only").long("only").value_name("SESSION").action(ArgAction::Append).help("Only this session (an id or its start); repeatable"))
                .arg(flag("no-push", "Keep the checkpoint ref locally")),
        )
        .subcommand(
            Command::new("restore")
                .about("Bring back every session in the ledger that should be running here and is not: worktrees recreated, each resumed under its account with what it was doing and its next step (design 36.3)")
                .arg(flag("dry-run", "Print the plan; change nothing"))
                .arg(Arg::new("only").long("only").value_name("SESSION").help("Only this session (an id or its start)"))
                .arg(
                    Arg::new("max-idle-hours")
                        .long("max-idle-hours")
                        .value_name("HOURS")
                        .default_value("72")
                        .value_parser(clap::value_parser!(u32))
                        .help("Leave sessions idle longer than this to a person (0: no limit)"),
                )
                .arg(terminal()),
        )
        .subcommand(
            Command::new("keeper")
                .about("The background keeper as a launchd agent or systemd user unit; dry run by default")
                .subcommand_required(true)
                .subcommand(Command::new("install").about("Write and start the keeper unit").arg(flag("apply", "Write the unit and start it")))
                .subcommand(Command::new("uninstall").about("Stop the keeper and remove its unit").arg(flag("apply", "Stop it and remove the unit file")))
                .subcommand(Command::new("status").about("Whether the keeper unit is installed and running"))
                .subcommand(
                    Command::new("run")
                        .about("The keeper loop the unit runs")
                        .arg(Arg::new("every").long("every").value_name("SECONDS").default_value("5").value_parser(clap::value_parser!(u64)))
                        .arg(flag("once", "One pass, then exit"))
                        .arg(terminal()),
                ),
        )
        .subcommand(
            Command::new("overwatch")
                .about("The supervising session: off until enabled; the keeper reopens it only while enabled")
                .subcommand_required(true)
                .subcommand(
                    Command::new("enable")
                        .arg(Arg::new("harness").long("harness").value_name("HARNESS").help("[default: sessions.overwatch_harness, then claude-code]"))
                        .arg(flag("skip-permissions", "Start Overwatch with the harness's permission-skipping flag"))
                        .arg(terminal()),
                )
                .subcommand(Command::new("disable"))
                .subcommand(Command::new("status")),
        )
}

fn fail(cmd: &str, msg: &str) -> ExitCode {
    ExitCode::from(fail_to(&mut std::io::stderr(), cmd, msg))
}

fn fail_to(err: &mut dyn Write, cmd: &str, msg: &str) -> u8 {
    crate::say!(err, "foremain {cmd}: {msg}");
    1
}

fn s<'a>(m: &'a ArgMatches, k: &str) -> Option<&'a str> {
    m.get_one::<String>(k).map(String::as_str)
}

/// Run a command this module builds; `None` when it does not build it.
pub fn dispatch(group: &str, gm: &ArgMatches) -> Option<ExitCode> {
    if !matches!(group, "top" | "lens" | "map" | "asks" | "sessions") {
        return None;
    }
    let keeper_run = group == "sessions"
        && gm
            .subcommand()
            .is_some_and(|(v, m)| v == "keeper" && m.subcommand_name() == Some("run"));
    let ctx = if keeper_run {
        Ctx::for_service(|l| eprintln!("keeper: {l}"))
    } else {
        Ctx::from_process()
    };
    let ctx = match ctx {
        Ok(c) => c,
        Err(e) => return Some(fail(group, &e)),
    };
    Some(match (group, gm.subcommand()) {
        ("top", _) => top_cmd(&ctx, gm),
        ("lens", _) => lens_cmd(&ctx, gm),
        ("map", _) => map_cmd(&ctx, gm),
        ("asks", Some((v, m))) => asks_cmd(&ctx, v, m),
        ("sessions", Some((v, m))) => sessions_cmd(&ctx, v, m),
        _ => ExitCode::from(2),
    })
}

fn lens_cmd(ctx: &Ctx, m: &ArgMatches) -> ExitCode {
    let opt = lens::Options {
        harness: s(m, "harness").map(str::to_owned),
        session: s(m, "session").map(str::to_owned),
        limit: m.get_one::<usize>("limit").copied().unwrap_or(40),
        once: m.get_flag("once"),
        json: m.get_flag("json"),
        guide: m.get_flag("guide"),
        ollama_addr: s(m, "ollama-addr")
            .unwrap_or(lens::DEFAULT_OLLAMA_ADDR)
            .to_owned(),
        ollama_model: s(m, "ollama-model")
            .unwrap_or(lens::DEFAULT_OLLAMA_MODEL)
            .to_owned(),
    };
    match lens::run(ctx, &opt) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => fail("lens", &e),
    }
}

fn top_cmd(ctx: &Ctx, m: &ArgMatches) -> ExitCode {
    if let Some(dir) = s(m, "queue") {
        let machine = s(m, "machine").unwrap_or(&ctx.machine).to_owned();
        let dir = dir
            .strip_prefix("~/")
            .map_or_else(|| PathBuf::from(dir), |rest| ctx.home.join(rest));
        if !dir.is_dir() {
            return fail("top", &format!("{}: not a folder", dir.display()));
        }
        let snap = Snapshot {
            schema_version: session_view::SCHEMA_VERSION,
            machine: machine.clone(),
            sessions: queue::rows(&dir, &machine, ctx.now),
            resources: Some(crate::peripheral::resources::sample(&ctx.state, ctx.now)),
        };
        println!("{}", serde_json::to_string(&snap).unwrap_or_default());
        return ExitCode::SUCCESS;
    }
    if m.get_flag("json") {
        if ctx.accounts_on() {
            accounts::refresh_detached(ctx);
        }
        let cache = accounts::read(ctx);
        let snap = Snapshot {
            schema_version: session_view::SCHEMA_VERSION,
            machine: ctx.machine.clone(),
            sessions: top::local_rows(ctx, cache.as_ref()),
            resources: Some(crate::peripheral::resources::sample(&ctx.state, ctx.now)),
        };
        // The accounts and bus health ride along for `top` on another computer.
        let mut v = serde_json::to_value(&snap).unwrap_or_default();
        if let Some(o) = v.as_object_mut() {
            if let Some(c) = cache {
                o.insert(
                    "accounts".into(),
                    serde_json::to_value(c).unwrap_or_default(),
                );
            }
            o.insert(
                "buses".into(),
                serde_json::to_value(accounts::bus_lines(ctx)).unwrap_or_default(),
            );
        }
        println!("{v}");
        return ExitCode::SUCCESS;
    }
    let hosts: Vec<String> = match s(m, "hosts") {
        Some(h) => h
            .split(',')
            .filter(|x| !x.is_empty())
            .map(str::to_owned)
            .collect(),
        None => ctx.config.machines.clone(),
    };
    if m.get_flag("once") {
        let w = m.get_one::<u16>("width").copied().unwrap_or(140).max(40);
        return match top::once(ctx, &hosts, w) {
            Ok(t) => {
                println!("{t}");
                ExitCode::SUCCESS
            }
            Err(e) => fail("top", &e),
        };
    }
    if !(std::io::stdin().is_terminal() && std::io::stdout().is_terminal()) {
        eprintln!("foremain top: needs a terminal; use --once or --json");
        return ExitCode::from(2);
    }
    match top::run(ctx, &hosts) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => fail("top", &e),
    }
}

pub(crate) fn lens_asks(ctx: &Ctx) -> PathBuf {
    ctx.claude().join("lens/asks")
}

/// `asks list`: this machine's asks that need this person, then open asks
/// from other machines on the bus that need them.
fn asks_list(ctx: &Ctx, m: &ArgMatches) -> ExitCode {
    let mut skipped = Vec::new();
    asks::prune(&ctx.asks(), ctx.now);
    let (remote, unread) = match RemoteAsks::read(ctx) {
        Ok(r) => (r, None),
        Err(e) => (None, Some(e)),
    };
    let mut all: Vec<asks::Loaded> = asks::load_all(&ctx.asks(), &lens_asks(ctx), &mut skipped);
    all.sort_by(|a, b| foremain_core::ask::queue_order(&a.ask, &b.ask));
    // An ask routed to someone else is theirs to answer: it is on
    // their queue, not the asker's, unless --all asks for everything.
    let shown: Vec<&asks::Loaded> = all
        .iter()
        .filter(|l| {
            m.get_flag("all")
                || (l.ask.status == AskStatus::Open
                    && l.ask.route == foremain_core::team::Route::Own)
        })
        .collect();
    let local_ids: Vec<String> = all.iter().map(|l| l.ask.id.clone()).collect();
    let others: Vec<foremain_core::ask::Ask> = remote.as_ref().map_or_default(|r| {
        ask_sync::remote_open(&r.folded, &local_ids, &r.me)
            .into_iter()
            .map(|f| f.ask.to_ask())
            .collect()
    });
    for sk in &skipped {
        eprintln!("skipped {sk}");
    }
    if m.get_flag("json") {
        let mut v: Vec<&foremain_core::ask::Ask> = shown.iter().map(|l| &l.ask).collect();
        v.extend(others.iter());
        println!("{}", serde_json::to_string(&v).unwrap_or_default());
    } else if shown.is_empty() && others.is_empty() {
        println!("Nothing needs you right now.");
    } else {
        for l in shown {
            println!("{}", asks::list_line(&l.ask, ctx.now));
        }
        for a in &others {
            println!(
                "{}\n             from {} on the bus",
                asks::list_line(a, ctx.now),
                a.attribution.display()
            );
        }
        println!(
            "\nanswer: foremain asks answer <id> <number or text>   dismiss: foremain asks dismiss <id>"
        );
    }
    match unread {
        Some(e) => fail("asks list", &format!("asks on the bus were not read: {e}")),
        None => ExitCode::SUCCESS,
    }
}

fn asks_cmd(ctx: &Ctx, verb: &str, m: &ArgMatches) -> ExitCode {
    let mut skipped = Vec::new();
    match verb {
        "list" => asks_list(ctx, m),
        "answer" | "dismiss" => {
            let Some(id) = s(m, "id") else {
                return ExitCode::from(2);
            };
            let remote = RemoteAsks::read(ctx);
            let mut all = asks::load_all(&ctx.asks(), &lens_asks(ctx), &mut skipped);
            let l = match asks::find(&mut all, id) {
                Ok(l) => l,
                Err(e) => {
                    return match &remote {
                        Ok(r) => match r.as_ref().and_then(|r| r.find(id).map(|f| (r, f))) {
                            Some((r, f)) => resolve_remote(ctx, verb, m, r, &f),
                            None => fail(&format!("asks {verb}"), &e),
                        },
                        Err(re) => fail(
                            &format!("asks {verb}"),
                            &format!("{e}; asks on the bus were not read: {re}"),
                        ),
                    };
                }
            };
            let r = if verb == "answer" {
                let text = m
                    .get_many::<String>("answer")
                    .map_or_default(|v| v.map(String::as_str).collect::<Vec<_>>().join(" "));
                foremain_core::ask::answer(&mut l.ask, &text, "terminal", ctx.now)
            } else {
                foremain_core::ask::dismiss(
                    &mut l.ask,
                    s(m, "reason").unwrap_or(""),
                    "terminal",
                    ctx.now,
                )
            };
            if let Err(e) = r {
                return fail(
                    &format!("asks {verb}"),
                    &format!("{e}\nfix: foremain asks list --all shows each ask's state"),
                );
            }
            if let Err(e) = asks::save(l, ctx.now) {
                return fail(&format!("asks {verb}"), &e);
            }
            // Other machines (the phone page, the person's other computers,
            // the teammate the ask was routed to) drop it from their queues.
            if let Ok(Some(r)) = &remote
                && l.format == foremain_core::ask::Format::V1
                && let Ok(ns) = ask_sync::ns_for(&l.ask, r.team.as_ref())
            {
                let kind = if verb == "answer" {
                    foremain_core::ask_bus::Kind::Answer
                } else {
                    foremain_core::ask_bus::Kind::Dismiss
                };
                if let Err(e) = ask_sync::publish_resolution(
                    &r.opened,
                    &ns,
                    &l.ask.id,
                    kind,
                    l.ask.answer.as_deref().unwrap_or(""),
                    "terminal",
                    l.ask.answered_at.as_deref().unwrap_or(""),
                    foremain_bus::ops::shared_approved(&ctx.env),
                ) {
                    eprintln!("asks {verb}: recorded here; not posted to {ns}: {e}");
                }
            }
            if let Err(e) = &remote {
                eprintln!("asks {verb}: recorded here; not posted to other machines: {e}");
            }
            let whom = if l.ask.session.is_empty() {
                session_view::clip(&l.ask.session_id, 8).to_owned()
            } else {
                l.ask.session.clone()
            };
            println!(
                "{} {}: {}; delivered to {whom} with its next prompt{}",
                if verb == "answer" {
                    "answered"
                } else {
                    "dismissed"
                },
                l.ask.id,
                l.ask.answer.as_deref().unwrap_or(""),
                if l.format == foremain_core::ask::Format::Lens {
                    " (by lens)"
                } else {
                    ""
                }
            );
            ExitCode::SUCCESS
        }
        "raise" => raise_cmd(ctx, m),
        _ => ExitCode::from(2),
    }
}

/// The asking person, leaving out a field that is not a valid handle or
/// party (a `$USER` with a space, say) rather than refusing the ask.
pub(crate) fn attribution(owner: &str, party: &str) -> foremain_core::team::Attribution {
    let owner = if foremain_core::team::valid_handle(owner) {
        owner
    } else {
        ""
    };
    let party = if foremain_core::team::valid_party(party) {
        party
    } else {
        ""
    };
    foremain_core::team::Attribution::new(owner, party)
}

fn raise_cmd(ctx: &Ctx, m: &ArgMatches) -> ExitCode {
    let cwd = std::env::current_dir().unwrap_or_else(|_| ctx.home.clone());
    let bus_cfg = foremain_bus::location::load_config(&ctx.env).unwrap_or_default();
    // A bus or team directory that is present but does not read refuses the
    // ask before it is raised: posting it on `internal` instead would keep
    // it from the teammates it is for.
    let bus = match ask_sync::open(&ctx.env, &cwd).and_then(|o| {
        o.map(|o| ask_sync::team(&ctx.env).map(|t| (o, t)))
            .transpose()
    }) {
        Ok(b) => b,
        Err(e) => return fail("asks raise", &e),
    };
    let harness = foremain_bus::identity::provider(&ctx.env);
    let sid = ctx
        .env
        .first(&[
            "FOREMAIN_SESSION_ID",
            "CLAUDE_SESSION_ID",
            "CLAUDE_CODE_SESSION_ID",
        ])
        .unwrap_or("")
        .to_owned();
    let roots = foremain_bus::location::git_roots(&cwd);
    // A claim that failed twice holds the repo: the session re-plans before
    // it tells the person anything (design 29.5).
    if let Some(tree) = crate::hook::facts::tree_of(&cwd) {
        let held = crate::code_claims_cmd::held(&tree.main);
        if !held.is_empty() {
            eprintln!(
                "foremain asks raise: refused while a code claim that failed twice is unresolved:\n{}\nwhy: a claim that fails twice means the plan rests on something untrue; telling the person now would pass that on.\nfix: re-read the cited code, re-plan, rewrite the claim to what the code does or drop it, and run foremain code-claims check until it passes; then raise the ask.",
                held.iter()
                    .map(|c| format!("  {c}"))
                    .collect::<Vec<_>>()
                    .join("\n")
            );
            return ExitCode::from(1);
        }
    }
    let repo = roots.map(|(_, main)| main.display().to_string());
    let names = ctx.tab_names();
    let session = names.get(&sid).cloned().unwrap_or_else(|| {
        let base = cwd
            .file_name()
            .map_or_default(|n| n.to_string_lossy().into_owned());
        format!("{base} · {}", session_view::clip(&sid, 8))
    });
    let r = Raise {
        harness: if harness.is_empty() {
            "unknown".into()
        } else {
            harness
        },
        session_id: sid,
        session,
        machine: ctx.machine.clone(),
        repo,
        title: s(m, "question").unwrap_or("").to_owned(),
        why: s(m, "why").unwrap_or("").to_owned(),
        options: m
            .get_many::<String>("option")
            .map_or_default(|v| v.cloned().collect()),
        if_silent: s(m, "if-silent").unwrap_or("").to_owned(),
        attribution: attribution(
            &foremain_bus::identity::owner(&ctx.env, &cwd),
            &bus_cfg.party,
        ),
        route: s(m, "route").unwrap_or("self").to_owned(),
    };
    let now_ms = ctx.now * 1000
        + i64::from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.subsec_millis()),
        );
    match asks::raise(&ctx.asks(), &r, now_ms) {
        Ok(a) => {
            let published = publish_raised(ctx, bus.as_ref(), &a);
            if let Err(e) = &published {
                eprintln!("asks raise: raised on this machine only: {e}");
            }
            if m.get_flag("json") {
                println!("{}", serde_json::to_string(&a).unwrap_or_default());
            } else {
                println!(
                    "raised {}: {}\nThe answer arrives with this session's next prompt. A person answers with: foremain asks answer {} <answer>",
                    a.id, a.title, a.id
                );
            }
            ExitCode::SUCCESS
        }
        Err(e) => fail("asks raise", &e),
    }
}

/// Publish a newly raised ask. Without a declared bus it stays on this
/// machine, as before; a routed ask without a team, or on the team space
/// without the person's approval, is refused with the fix.
fn publish_raised(
    ctx: &Ctx,
    bus: Option<&(foremain_bus::ops::Opened, Option<ask_sync::Team>)>,
    a: &foremain_core::ask::Ask,
) -> Result<(), String> {
    let Some((opened, team)) = bus else {
        if a.route == foremain_core::team::Route::Own {
            return Ok(());
        }
        return Err(format!(
            "ask {} is routed to {}, but this repository declares no bus to carry it\n  fix: declare one (bus: in .foremain.yaml), or raise it with --route self",
            a.id, a.route
        ));
    };
    let ns = ask_sync::ns_for(a, team.as_ref())?;
    ask_sync::publish_ask(opened, a, &ns, foremain_bus::ops::shared_approved(&ctx.env))
}

/// The bus's view of asks for `asks list`, `answer` and `dismiss`: remote
/// resolutions are applied to this machine's asks as it is read.
struct RemoteAsks {
    opened: foremain_bus::ops::Opened,
    team: Option<ask_sync::Team>,
    me: foremain_core::ask_bus::Reader,
    folded: std::collections::BTreeMap<String, foremain_core::ask_bus::Folded>,
}

impl RemoteAsks {
    /// `None` when no bus is declared; an error when the bus or the team
    /// directory is present and does not read.
    fn read(ctx: &Ctx) -> Result<Option<RemoteAsks>, String> {
        let cwd = std::env::current_dir().map_err(|e| format!("current directory: {e}"))?;
        let Some(opened) = ask_sync::open(&ctx.env, &cwd)? else {
            return Ok(None);
        };
        let team = ask_sync::team(&ctx.env)?;
        let events = ask_sync::events(&opened, &ask_sync::namespaces(team.as_ref()));
        ask_sync::apply_remote(&ctx.asks(), &events, team.as_ref(), ctx.now);
        let folded = foremain_core::ask_bus::fold_in(&events, team.as_ref().map(|t| &t.directory));
        let me = ask_sync::reader(&opened, team.as_ref());
        Ok(Some(RemoteAsks {
            opened,
            team,
            me,
            folded,
        }))
    }

    /// An open remote ask addressed to this reader, by id or unique prefix.
    fn find(&self, id: &str) -> Option<foremain_core::ask_bus::Folded> {
        let hits: Vec<&foremain_core::ask_bus::Folded> = self
            .folded
            .values()
            .filter(|f| f.ask.id == id || f.ask.id.starts_with(id))
            .collect();
        match hits[..] {
            [f] => Some(f.clone()),
            _ => self.folded.get(id).cloned(),
        }
    }
}

/// Answer or dismiss an ask raised on another machine: post the resolution
/// on its namespace; the asking machine applies it.
fn resolve_remote(
    ctx: &Ctx,
    verb: &str,
    m: &ArgMatches,
    r: &RemoteAsks,
    f: &foremain_core::ask_bus::Folded,
) -> ExitCode {
    use foremain_core::ask_bus::Kind;
    if let Some(done) = &f.resolution {
        return fail(
            &format!("asks {verb}"),
            &format!(
                "ask {} is already {} by {} ({})\nfix: foremain asks list --all shows each ask's state",
                f.ask.id,
                if done.kind == Kind::Answer {
                    "answered"
                } else {
                    "dismissed"
                },
                done.by,
                done.text
            ),
        );
    }
    let (kind, text) = if verb == "answer" {
        let raw = m
            .get_many::<String>("answer")
            .map_or_default(|v| v.map(String::as_str).collect::<Vec<_>>().join(" "));
        match foremain_core::ask::resolve_answer(&f.ask.to_ask(), &raw) {
            Ok(t) => (Kind::Answer, t),
            Err(e) => return fail(&format!("asks {verb}"), &e),
        }
    } else {
        (Kind::Dismiss, s(m, "reason").unwrap_or("").to_owned())
    };
    // Refuse here what the asking machine would ignore, with the reason.
    if let Err(why) = foremain_core::ask_bus::may_resolve(
        &f.ask,
        kind,
        &f.ns,
        &r.me.handle,
        &r.me.party,
        r.team.as_ref().map(|t| &t.directory),
    ) {
        return fail(
            &format!("asks {verb}"),
            &format!(
                "ask {} is not yours to {verb}: {why}\nfix: the person it is for answers it ({})",
                f.ask.id, f.ask.route
            ),
        );
    }
    let by = if r.me.handle.is_empty() {
        "terminal".to_owned()
    } else {
        r.me.handle.clone()
    };
    let at = foremain_core::time::utc_seconds(ctx.now);
    if let Err(e) = ask_sync::publish_resolution(
        &r.opened,
        &f.ns,
        &f.ask.id,
        kind,
        &text,
        &by,
        &at,
        foremain_bus::ops::shared_approved(&ctx.env),
    ) {
        return fail(&format!("asks {verb}"), &e);
    }
    println!(
        "{} {}: {text}; posted on {} for {} to apply and deliver with its next prompt",
        if kind == Kind::Answer {
            "answered"
        } else {
            "dismissed"
        },
        f.ask.id,
        f.ns,
        f.ask.to_ask().attribution.display()
    );
    ExitCode::SUCCESS
}

fn read_specs(m: &ArgMatches) -> Result<Vec<foremain_core::recover::Spec>, String> {
    let mut text: String = m
        .get_many::<String>("specs")
        .map_or_default(|v| v.cloned().collect::<Vec<_>>().join("\n"));
    if text.trim().is_empty() {
        std::io::stdin()
            .take(1 << 20)
            .read_to_string(&mut text)
            .map_err(|e| format!("read standard input: {e}"))?;
    }
    foremain_core::recover::parse_specs(&text)
}

fn pick_terminal(ctx: &Ctx, m: &ArgMatches) -> Result<Box<dyn terminal::Terminal>, String> {
    terminal::pick(
        s(m, "terminal"),
        ctx.config.terminal.as_deref(),
        &ctx.home,
        ctx.env.get("TMUX").is_some(),
    )
}

#[allow(clippy::too_many_lines)]
fn sessions_cmd(ctx: &Ctx, verb: &str, m: &ArgMatches) -> ExitCode {
    match verb {
        "scan" => {
            let hours = m.get_one::<f64>("hours").copied().unwrap_or(24.0);
            let (rows, live) = recover::scan(ctx, hours);
            if m.get_flag("json") {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&rows).unwrap_or_default()
                );
            } else {
                let _ = recover::print_scan(&rows, live, hours, &mut std::io::stdout());
            }
            ExitCode::SUCCESS
        }
        "open" => {
            let specs = match read_specs(m) {
                Ok(s) => s,
                Err(e) => return fail("sessions open", &e),
            };
            let o = recover::OpenOpts {
                skip_permissions: m.get_flag("skip-permissions"),
                kick: m.get_flag("kick"),
                prompt_file: s(m, "prompt-file").map(PathBuf::from),
            };
            let mut notes = Vec::new();
            let planned = recover::plan(ctx, &specs, &o, &mut notes);
            for n in &notes {
                println!("{n}");
            }
            for p in &planned {
                println!("{}", recover::plan_line(p));
            }
            if m.get_flag("dry-run") {
                for p in &planned {
                    println!("\n# would write {}\n{}", p.script.display(), p.text);
                }
                return ExitCode::SUCCESS;
            }
            if planned.is_empty() {
                return ExitCode::SUCCESS;
            }
            let term = match pick_terminal(ctx, m) {
                Ok(t) => t,
                Err(e) => return fail("sessions open", &e),
            };
            match recover::execute(ctx, &planned, &o, term.as_ref()) {
                Ok(()) => {
                    if term.name() == "iterm" {
                        println!(
                            "tab names stay put while the keeper runs: foremain sessions keeper install"
                        );
                    }
                    ExitCode::SUCCESS
                }
                Err(e) => fail("sessions open", &e),
            }
        }
        "name" => {
            let (Some(sid), Some(name)) = (s(m, "session"), s(m, "name")) else {
                return ExitCode::from(2);
            };
            if let Err(e) = ctx.remember_name(sid, name) {
                return fail("sessions name", &e.to_string());
            }
            let renamed = pick_terminal(ctx, m).map_or(0, |t| t.keep_names(&ctx.tab_names()));
            println!(
                "{} -> {name}; {renamed} tab(s) renamed",
                session_view::clip(sid, 8)
            );
            ExitCode::SUCCESS
        }
        "publish" => {
            let Some(bus) = s(m, "bus")
                .map(str::to_owned)
                .or_else(|| ctx.config.bus.clone())
            else {
                return fail(
                    "sessions publish",
                    "no bus to publish to\nwhy: summaries go to the bus other computers read\nfix: pass --bus <name>, or set sessions.bus in the foremain config",
                );
            };
            let every = m.get_one::<u64>("every").copied().unwrap_or(300);
            loop {
                let c = if m.get_flag("loop") {
                    Ctx::for_service(|l| eprintln!("publish: {l}"))
                } else {
                    Ok(clone_ctx(ctx))
                };
                match c.and_then(|c| recover::publish_once(&c, &bus, !m.get_flag("loop"))) {
                    Ok(n) if !m.get_flag("loop") => {
                        println!("{n} session(s) published to bus {bus}");
                        return ExitCode::SUCCESS;
                    }
                    Err(e) if !m.get_flag("loop") => return fail("sessions publish", &e),
                    Err(e) => eprintln!("publish: {e}"),
                    Ok(_) => {}
                }
                std::thread::sleep(std::time::Duration::from_secs(every));
            }
        }
        "keeper" => keeper_cmd(ctx, m),
        "ledger" => ledger::run(ctx, m),
        "restore" => restore_cmd(ctx, m),
        "checkpoint" => {
            let only: Vec<String> = m
                .get_many::<String>("only")
                .map_or_default(|v| v.cloned().collect());
            let (lines, failed) = checkpoint::run(ctx, &only, !m.get_flag("no-push"));
            for l in &lines {
                println!("{l}");
            }
            if failed == 0 {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(1)
            }
        }
        "overwatch" => overwatch_cmd(ctx, m),
        "handoff" => handoff::cmd(ctx, m),
        "context" if s(m, "ref").is_none() => {
            let rows = match budget::list(ctx) {
                Ok(r) => r,
                Err(e) => return fail("sessions context", &e),
            };
            if m.get_flag("json") {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&rows).unwrap_or_default()
                );
            } else {
                print!("{}", budget::table(&rows));
            }
            ExitCode::SUCCESS
        }
        "resolve" | "context" => {
            let mut all = refs::local(ctx);
            if m.get_flag("hosts") {
                all.extend(refs::remote(ctx));
            }
            let reference = s(m, "ref").unwrap_or("");
            let e = match refs::resolve(&all, reference) {
                Ok(e) => e,
                Err(msg) => return fail(&format!("sessions {verb}"), &msg),
            };
            if verb == "context" {
                print!("{}", refs::context(ctx, e));
            } else if m.get_flag("json") {
                crate::output::emit_json(e);
            } else {
                print!("{}", refs::describe(e));
            }
            ExitCode::SUCCESS
        }
        "accounts" if m.subcommand_matches("add").is_some() => {
            let am = m.subcommand_matches("add").unwrap_or(m);
            let name = s(am, "name").unwrap_or_default();
            let program = s(am, "program").unwrap_or("claude");
            match account_setup::add(ctx, name, program) {
                Ok(dir) => {
                    println!(
                        "Account directory {} is signed in; the keeper uses it from its next pass.",
                        dir.display()
                    );
                    ExitCode::SUCCESS
                }
                Err(e) => fail("sessions accounts add", &e),
            }
        }
        "accounts" if m.subcommand_matches("keychain").is_some() => {
            let km = m.subcommand_matches("keychain").unwrap_or(m);
            account_setup::keychain(ctx, km.get_flag("json"));
            ExitCode::SUCCESS
        }
        "accounts" => match accounts::refresh(ctx, m.get_flag("refresh")) {
            Ok(c) if m.get_flag("json") => {
                crate::output::emit_json(&c);
                ExitCode::SUCCESS
            }
            Ok(c) => {
                if c.accounts.is_empty() {
                    println!("No harness accounts found on this computer.");
                }
                for l in accounts::lines(&c, ctx.now) {
                    println!("{l}");
                }
                for l in accounts::bus_lines(ctx) {
                    println!("{l}");
                }
                ExitCode::SUCCESS
            }
            Err(e) => fail("sessions accounts", &e),
        },
        _ => ExitCode::from(2),
    }
}

fn clone_ctx(c: &Ctx) -> Ctx {
    Ctx {
        home: c.home.clone(),
        state: c.state.clone(),
        env: c.env.clone(),
        now: c.now,
        machine: c.machine.clone(),
        config: c.config.clone(),
        probe: Box::new(ctx::System),
        user_config: c.user_config.clone(),
    }
}

pub(crate) fn current_exe() -> Result<PathBuf, String> {
    std::env::current_exe()
        .and_then(std::fs::canonicalize)
        .map_err(|e| format!("cannot find the foremain binary: {e}"))
}

pub(crate) fn uid() -> u32 {
    rustix::process::getuid().as_raw()
}

#[allow(clippy::too_many_lines)]
fn restore_cmd(ctx: &Ctx, m: &ArgMatches) -> ExitCode {
    let hours = m.get_one::<u32>("max-idle-hours").copied().unwrap_or(72);
    let o = restore::Opts {
        dry_run: m.get_flag("dry-run"),
        only: s(m, "only").map(str::to_owned),
        max_idle_secs: (hours > 0).then(|| i64::from(hours) * 3600),
        fleet_checked: false,
    };
    let term = if o.dry_run {
        None
    } else {
        match pick_terminal(ctx, m) {
            Ok(t) => Some(t),
            Err(e) => return fail("sessions restore", &e),
        }
    };
    match restore::restore(ctx, &o, term.as_deref()) {
        Ok((lines, failed)) => {
            for l in &lines {
                println!("{l}");
            }
            if failed == 0 {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(1)
            }
        }
        Err(e) => fail("sessions restore", &e),
    }
}

fn keeper_cmd(ctx: &Ctx, m: &ArgMatches) -> ExitCode {
    let Some((verb, vm)) = m.subcommand() else {
        return ExitCode::from(2);
    };
    let macos = cfg!(target_os = "macos");
    if !macos && !cfg!(target_os = "linux") {
        return fail(
            "sessions keeper",
            "the keeper unit needs launchd (macOS) or systemd (Linux)",
        );
    }
    if verb == "run" {
        let every =
            std::time::Duration::from_secs(vm.get_one::<u64>("every").copied().unwrap_or(5));
        let term = match pick_terminal(ctx, vm) {
            Ok(t) => t,
            Err(e) => return fail("sessions keeper run", &e),
        };
        return match keeper::run(
            &|| Ctx::for_service(|l| eprintln!("keeper: {l}")),
            term.as_ref(),
            every,
            vm.get_flag("once"),
        ) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => fail("sessions keeper run", &e),
        };
    }
    let bin = match current_exe() {
        Ok(b) => b,
        Err(e) => return fail("sessions keeper", &e),
    };
    let unit = match keeper::unit(ctx, macos, &bin, uid()) {
        Ok(u) => u,
        Err(e) => return fail("sessions keeper", &e),
    };
    unit_verb(
        ctx.env.vars(),
        "sessions keeper",
        "the keeper",
        &unit,
        verb,
        vm.try_get_one::<bool>("apply")
            .ok()
            .flatten()
            .copied()
            .unwrap_or(false),
        "The keeper keeps tab names, reopens Overwatch only while it is enabled, and publishes session summaries when sessions.bus is set.",
    )
}

/// `install`, `uninstall` or `status` of a user unit (launchd or systemd);
/// install and uninstall are dry runs without `apply`. `vars` decide
/// whether `security.isolation` refuses the install.
#[allow(clippy::too_many_arguments)]
pub(crate) fn unit_verb_to(
    io: &mut crate::repo::Io<'_>,
    vars: &foremain_sys::ctx::Vars,
    cmd: &str,
    what: &str,
    unit: &foremain_sys::service::Unit,
    verb: &str,
    apply: bool,
    note: &str,
) -> u8 {
    match verb {
        "install" => {
            if !apply {
                crate::say!(
                    io.out,
                    "would write {}:\n{}",
                    unit.path.display(),
                    unit.text
                );
                for c in &unit.start {
                    crate::say!(io.out, "would run: {}", c.join(" "));
                }
                crate::say!(io.out, "\n{note}\nrun again with --apply to install it");
                return 0;
            }
            if let Some(why) =
                crate::doctor::isolation_refusal(&format!("{cmd} install --apply"), vars)
            {
                return fail_to(io.err, &format!("{cmd} install"), &why);
            }
            if let Err(e) = crate::hook::state::write_private(&unit.path, unit.text.as_bytes()) {
                return fail_to(
                    io.err,
                    &format!("{cmd} install"),
                    &format!("write {}: {e}", unit.path.display()),
                );
            }
            match keeper::run_all(&unit.start) {
                Ok(()) => {
                    crate::say!(
                        io.out,
                        "installed {} and started {what}",
                        unit.path.display()
                    );
                    0
                }
                Err(e) => fail_to(
                    io.err,
                    &format!("{cmd} install"),
                    &format!(
                        "{e}\nthe unit file is at {}; start it by hand or run foremain {cmd} uninstall --apply",
                        unit.path.display()
                    ),
                ),
            }
        }
        "uninstall" => {
            if !apply {
                for c in &unit.stop {
                    crate::say!(io.out, "would run: {}", c.join(" "));
                }
                crate::say!(
                    io.out,
                    "would remove {}\nrun again with --apply",
                    unit.path.display()
                );
                return 0;
            }
            let _stopped = keeper::run_all(&unit.stop);
            match std::fs::remove_file(&unit.path) {
                Ok(()) => {
                    crate::say!(io.out, "stopped {what} and removed {}", unit.path.display());
                    0
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    crate::say!(
                        io.out,
                        "{what} was not installed ({} does not exist)",
                        unit.path.display()
                    );
                    0
                }
                Err(e) => fail_to(
                    io.err,
                    &format!("{cmd} uninstall"),
                    &format!("remove {}: {e}", unit.path.display()),
                ),
            }
        }
        "status" => {
            let installed = unit.path.is_file();
            crate::say!(
                io.out,
                "{what}: {}; {}\nunit: {}",
                if installed {
                    "installed".to_owned()
                } else {
                    format!("not installed (opt-in: foremain {cmd} install)")
                },
                if installed && keeper::running(unit) {
                    "running"
                } else {
                    "not running"
                },
                unit.path.display()
            );
            0
        }
        _ => 2,
    }
}

/// [`unit_verb_to`] on this process's standard output and error.
pub(crate) fn unit_verb(
    vars: &foremain_sys::ctx::Vars,
    cmd: &str,
    what: &str,
    unit: &foremain_sys::service::Unit,
    verb: &str,
    apply: bool,
    note: &str,
) -> ExitCode {
    ExitCode::from(crate::repo::with_process_io(|io| {
        unit_verb_to(io, vars, cmd, what, unit, verb, apply, note)
    }))
}

fn overwatch_cmd(ctx: &Ctx, m: &ArgMatches) -> ExitCode {
    let Some((verb, vm)) = m.subcommand() else {
        return ExitCode::from(2);
    };
    match verb {
        "enable" => {
            let harness = s(vm, "harness")
                .map(str::to_owned)
                .or_else(|| ctx.config.overwatch_harness.clone())
                .unwrap_or_else(|| "claude-code".into());
            if let Err(e) = keeper::enable(ctx, &harness, vm.get_flag("skip-permissions")) {
                return fail("sessions overwatch enable", &e);
            }
            let opened =
                pick_terminal(ctx, vm).and_then(|t| keeper::overwatch_open(ctx, t.as_ref()));
            println!(
                "Overwatch enabled ({harness}); the keeper reopens it while it is enabled. {}",
                match opened {
                    Ok(true) => "Opened.".to_owned(),
                    Ok(false) => "Already running.".to_owned(),
                    Err(e) => format!("Could not open it now: {e}"),
                }
            );
            ExitCode::SUCCESS
        }
        "disable" => match keeper::disable(ctx) {
            Ok(()) => {
                println!(
                    "Overwatch disabled: the keeper will not reopen it. Close its tab if it is open; `foremain sessions overwatch enable` turns it back on."
                );
                ExitCode::SUCCESS
            }
            Err(e) => fail("sessions overwatch disable", &e),
        },
        "status" => {
            let st = keeper::overwatch_state(ctx);
            println!(
                "Overwatch: {}; {}",
                if st.disabled {
                    "disabled".to_owned()
                } else if st.enabled {
                    format!("enabled in {} (the keeper reopens it)", st.harness)
                } else {
                    "off (opt-in: foremain sessions overwatch enable)".to_owned()
                },
                if keeper::overwatch_running(ctx) {
                    "running"
                } else {
                    "not running"
                }
            );
            ExitCode::SUCCESS
        }
        _ => ExitCode::from(2),
    }
}

/// Build the work map for the repository at `dir`.
pub fn build_map(ctx: &Ctx, dir: &Path, bus: Option<&str>) -> Result<WorkMap, String> {
    let rctx = crate::repo::Ctx {
        cwd: dir.to_path_buf(),
        ..crate::repo::Ctx::from_process()
    };
    let repo = crate::repo::Repo::discover(&rctx).map_err(|e| e.to_string())?;
    let main = repo.main_root.clone().unwrap_or_else(|| repo.root.clone());
    let main_s = main.display().to_string();
    let canon = |p: &str| {
        std::fs::canonicalize(p).map_or_else(|_| p.to_owned(), |c| c.display().to_string())
    };
    let main_c = canon(&main_s);
    let tracks = crate::track_cmd::active_tracks(&repo)
        .into_iter()
        .map(|t| TrackLine {
            name: t.name,
            owner: t.owner,
            status: t.status,
            branch: t.branch,
        })
        .collect();
    let in_repo = |r: &session_view::Row| {
        r.repo.as_deref().is_some_and(|x| canon(x) == main_c)
            || foremain_core::path::is_within(&canon(&r.cwd), &main_c)
            || r.cwd.contains(&format!("{main_s}/"))
            || r.cwd == main_s
    };
    let sessions: Vec<session_view::Row> =
        collect::snapshot(ctx).into_iter().filter(in_repo).collect();
    let ids: Vec<&str> = sessions.iter().map(|r| r.session_id.as_str()).collect();
    let mut skipped = Vec::new();
    let mut asks: Vec<foremain_core::ask::Ask> =
        asks::load_all(&ctx.asks(), &lens_asks(ctx), &mut skipped)
            .into_iter()
            .map(|l| l.ask)
            .filter(|a| {
                ids.contains(&a.session_id.as_str())
                    || a.repo.as_deref().is_some_and(|r| canon(r) == main_c)
            })
            .collect();
    asks.sort_by(foremain_core::ask::queue_order);
    let mut bus_lines = Vec::new();
    let mut bus_name = None;
    if let Ok(opened) = foremain_bus::ops::open(&ctx.env, dir, bus) {
        bus_name = Some(opened.bus.layout.bus.clone());
        let size = opened.bus.size(foremain_core::bus::INTERNAL).unwrap_or(0);
        if let Ok((recs, _)) = opened.bus.read(
            foremain_core::bus::INTERNAL,
            size.saturating_sub(256 * 1024),
        ) {
            let recent: Vec<&foremain_bus::file::Record> = recs
                .iter()
                .rev()
                .filter(|r| r.event.topic != "session")
                .take(10)
                .collect();
            for r in recent.into_iter().rev() {
                let from = if r.event.agent.is_empty() {
                    r.event.session_id.clone()
                } else {
                    r.event.agent.clone()
                };
                bus_lines.push(BusLine {
                    ts: r.event.ts.clone(),
                    level: r.event.level.clone(),
                    from,
                    msg: r.event.msg.clone(),
                });
            }
        }
    }
    let progress = maps::progress(ctx)
        .into_iter()
        .filter_map(|(k, p)| k.rsplit_once('/').map(|(_, id)| (id.to_owned(), p)))
        .collect();
    Ok(WorkMap {
        schema_version: foremain_core::map::SCHEMA_VERSION,
        repo: main_s,
        tracks,
        sessions,
        asks,
        bus: bus_lines,
        progress,
        bus_name,
    })
}

fn map_cmd(ctx: &Ctx, m: &ArgMatches) -> ExitCode {
    let dir = s(m, "repo").map_or_else(
        || std::env::current_dir().unwrap_or_else(|_| ctx.home.clone()),
        PathBuf::from,
    );
    match build_map(ctx, &dir, s(m, "bus")) {
        Ok(map) => {
            if m.get_flag("json") {
                crate::output::emit_json(&map);
            } else {
                let _ = write!(
                    std::io::stdout(),
                    "{}",
                    foremain_core::map::render(&map, ctx.now, 100)
                );
            }
            ExitCode::SUCCESS
        }
        Err(e) => fail("map", &e),
    }
}
