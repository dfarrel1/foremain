//! `foremain bus`: post and read messages between sessions (design 8.1).
//!
//! Replaces today's `abus` CLI and the per-clone bus of `work bus`. The files
//! are the contract: what this writes, today's `abus` and `abusd` read, and
//! the other way round.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use clap::{Arg, ArgAction, ArgMatches, Command};
use foremain_bus::deliver::{self, Harness};
use foremain_bus::file::{Record, system_clock};
use foremain_bus::ops::{self, FRAMING, PostOpts};
use foremain_bus::service::{self, Manager};
use foremain_bus::{Env, legacy, location, mcp};
use foremain_core::bus::{INTERNAL, LEVELS, validate_ns};
use foremain_sys::fsx;

fn bus_arg() -> Arg {
    Arg::new("bus")
        .long("bus")
        .value_name("NAME")
        .help("Bus name [default: FOREMAIN_BUS, AGENT_BUS, then the repository's declaration]")
}

fn ns_arg() -> Arg {
    Arg::new("ns")
        .long("ns")
        .value_name("NS")
        .default_value(INTERNAL)
        .help("Namespace: internal or shared/<space>")
}

fn flag(name: &'static str, help: &'static str) -> Arg {
    Arg::new(name)
        .long(name)
        .action(ArgAction::SetTrue)
        .help(help)
}

fn post_command() -> Command {
    Command::new("post")
                .about("Post info, warn or urgent; prints the event id")
                .arg(
                    Arg::new("level")
                        .required(true)
                        .value_parser(LEVELS)
                        .help("info, warn or urgent"),
                )
                .arg(Arg::new("msg").required(true).num_args(1..).help("Message text"))
                .arg(Arg::new("topic").long("topic").conflicts_with("kind").help("sync, update, issue, claim, ask, answer, ack, or another lowercase name"))
                .arg(Arg::new("kind").long("kind").value_parser(["request", "decision", "status"]).help("What the message is for, written as its topic: request (someone must act; expects an ack), decision, or status (better left to foremain top and sessions publish)"))
                .arg(ns_arg())
                .arg(
                    Arg::new("to")
                        .long("to")
                        .action(ArgAction::Append)
                        .value_name("KIND:VALUE")
                        .help("Recipient: session:<id>, track:<name>, agent:<name> or party:<name>; repeatable"),
                )
                .arg(Arg::new("ref").long("ref").value_name("ID|TS").help("The event this one answers"))
                .arg(Arg::new("track").long("track").help("Track to record [default: from a track/<name> branch]"))
                .arg(flag("force", "Write even an identical event posted within the last minute"))
                .arg(Arg::new("wait-ack").long("wait-ack").value_name("SECONDS").requires("to").value_parser(clap::value_parser!(u64).range(1..=3600)).help("Wait this long for an acknowledgement or reply to this message; exit 3 when none arrives"))
                .arg(bus_arg())
}

fn service_command() -> Command {
    Command::new("service")
        .about("The launchd agent or systemd user unit that runs abusd; dry run by default")
        .subcommand_required(true)
        .subcommand(
            Command::new("install")
                .about("Write and start the unit")
                .arg(flag("apply", "Write the unit and start abusd"))
                .arg(
                    Arg::new("abusd")
                        .long("abusd")
                        .value_name("PATH")
                        .help("abusd binary [default: next to foremain, then PATH]"),
                )
                .arg(flag(
                    "force",
                    "Install even though another abusd unit exists",
                )),
        )
        .subcommand(
            Command::new("uninstall")
                .about("Stop abusd and remove the unit")
                .arg(flag("apply", "Stop abusd and remove the unit file")),
        )
        .subcommand(
            Command::new("status")
                .about("Show the unit, whether abusd runs, and other abusd units"),
        )
}

/// The `bus` command tree.
pub fn command() -> Command {
    Command::new("bus")
        .about("Post and read messages between sessions")
        .subcommand_required(true)
        .subcommand(post_command())
        .subcommand(
            Command::new("read")
                .about("Read new events in every namespace since this session's cursor, and advance it; a first read starts at the catch-up window, and each read is paged")
                .arg(Arg::new("topic").long("topic").help("Only events with this topic"))
                .arg(
                    Arg::new("limit")
                        .long("limit")
                        .value_name("N")
                        .value_parser(clap::value_parser!(u64).range(1..=200))
                        .help("Most events to print [default: 50]; run again for the rest"),
                )
                .arg(flag("include-own", "Also show this session's own events"))
                .arg(flag("json", "One JSON object per event"))
                .arg(bus_arg()),
        )
        .subcommand(
            Command::new("tail")
                .about("Print one namespace's events from an offset or the session's cursor")
                .arg(Arg::new("since").long("since").value_name("OFFSET").value_parser(clap::value_parser!(u64)).conflicts_with("cursor"))
                .arg(flag("cursor", "Start at this session's cursor and advance it"))
                .arg(Arg::new("track").long("track").help("Only events of this track"))
                .arg(Arg::new("topic").long("topic").help("Only events with this topic"))
                .arg(ns_arg())
                .arg(
                    Arg::new("format")
                        .long("format")
                        .value_parser(["raw", "json", "text"])
                        .default_value("raw"),
                )
                .arg(bus_arg()),
        )
        .subcommand(
            Command::new("ack")
                .about("Acknowledge a message to its sender")
                .arg(Arg::new("id").required(true).value_name("ID|TS"))
                .arg(Arg::new("note").long("note").help("A short note to the sender"))
                .arg(ns_arg())
                .arg(bus_arg()),
        )
        .subcommand(
            Command::new("cursor")
                .about("Show a namespace's end offset, or show or move this session's cursor")
                .arg(ns_arg())
                .arg(flag("stored", "Print this session's stored cursor instead of the end offset"))
                .arg(Arg::new("set").long("set").value_name("OFFSET|end").help("Move this session's cursor"))
                .arg(bus_arg()),
        )
        .subcommand(
            Command::new("mcp")
                .about("MCP server with bus_post and bus_read on standard input and output")
                .arg(bus_arg()),
        )
        .subcommand(
            Command::new("import-legacy")
                .about("Add this clone's version 1 per-clone bus file to abusd's import list; dry run by default")
                .arg(flag("path", "Only print the version 1 file of this clone"))
                .arg(flag("apply", "Write the change to abusd.json"))
                .arg(Arg::new("config").long("config").value_name("FILE").help("abusd.json [default: in the bus configuration directory]"))
                .arg(bus_arg()),
        )
        .subcommand(
            Command::new("watch")
                .about("Live read-only view of every message on the buses: who sent what to whom, requests, decisions, status and acks; open requests first")
                .arg(Arg::new("bus").long("bus").value_name("NAME").action(ArgAction::Append).help("A bus to watch (repeat) [default: every bus with a file, per-clone buses only with --all]"))
                .arg(flag("all", "Also watch per-clone buses (named by a 12-character hash)"))
                .arg(Arg::new("machine").long("machine").value_name("NAME").help("Only messages from this computer"))
                .arg(Arg::new("program").long("program").value_name("NAME").help("Only messages from this program (claude-code, codex, ...)"))
                .arg(Arg::new("session").long("session").value_name("ID").help("Only messages from or to this session (an id prefix)"))
                .arg(Arg::new("kind").long("kind").value_parser(["request", "decision", "status", "ack"]).help("Only this kind of message"))
                .arg(flag("hide-status", "Hide status messages"))
                .arg(flag("once", "Print one frame as plain text and exit"))
                .arg(Arg::new("width").long("width").value_name("COLUMNS").default_value("160").value_parser(clap::value_parser!(u16)).help("With --once: the frame's width")),
        )
        .subcommand(service_command())
        .subcommand(crate::bus_status::status_command())
        .subcommand(crate::bus_status::repair_command())
        .subcommand(
            Command::new("deliver")
                .hide(true)
                .about("Delivery hook: reads the harness's hook JSON on standard input")
                .arg(
                    Arg::new("harness")
                        .long("harness")
                        .alias("hook")
                        .required(true)
                        .value_name("HARNESS"),
                )
                .arg(bus_arg()),
        )
}

fn cwd() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

fn s<'a>(m: &'a ArgMatches, k: &str) -> Option<&'a str> {
    m.get_one::<String>(k).map(String::as_str)
}

fn ns_of(m: &ArgMatches) -> Result<String> {
    let ns = s(m, "ns").unwrap_or(INTERNAL).to_string();
    validate_ns(&ns).map_err(|e| anyhow!(e))?;
    Ok(ns)
}

/// Run `foremain bus <verb>`.
pub fn run(m: &ArgMatches) -> ExitCode {
    let env = Env::from_process();
    let Some((verb, vm)) = m.subcommand() else {
        return ExitCode::from(2);
    };
    if verb == "deliver" {
        return run_deliver(&env, s(vm, "harness").unwrap_or_default(), s(vm, "bus"));
    }
    match verb {
        "status" => return crate::bus_status::run_status(&env, vm),
        "repair" => return crate::bus_status::run_repair(&env, vm),
        _ => {}
    }
    let r = match verb {
        "post" => post(&env, vm),
        "read" => read(&env, vm),
        "tail" => tail(&env, vm),
        "watch" => watch(&env, vm),
        "ack" => ack(&env, vm),
        "cursor" => cursor(&env, vm),
        "mcp" => run_mcp(&env, vm),
        "import-legacy" => import_legacy(&env, vm),
        "service" => service_cmd(&env, vm),
        _ => Err(anyhow!("unknown verb {verb}")),
    };
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("foremain bus {verb}: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn post(env: &Env, m: &ArgMatches) -> Result<()> {
    let o = ops::open(env, &cwd(), s(m, "bus"))?;
    let msg: Vec<&str> = m
        .get_many::<String>("msg")
        .into_iter()
        .flatten()
        .map(String::as_str)
        .collect();
    let ev = ops::post(
        &o.bus,
        &o.identity,
        &PostOpts {
            level: s(m, "level").unwrap_or("info").into(),
            topic: s(m, "topic")
                .or_else(|| s(m, "kind"))
                .unwrap_or_default()
                .into(),
            ns: ns_of(m)?,
            reference: s(m, "ref").unwrap_or_default().into(),
            track: s(m, "track").unwrap_or_default().into(),
            msg: msg.join(" "),
            to: m
                .get_many::<String>("to")
                .into_iter()
                .flatten()
                .cloned()
                .collect(),
            force: m.get_flag("force"),
            shared_ok: ops::shared_approved(env),
        },
    )?;
    println!("{}", ev.id);
    eprintln!(
        "bus[{}] ns={} topic={} track={} session={}: {}",
        ev.level, ev.ns, ev.topic, ev.track, ev.session_id, ev.msg
    );
    if let Some(secs) = m.get_one::<u64>("wait-ack").copied() {
        let Some(a) = wait_ack(&o.bus, &ev, Duration::from_secs(secs))? else {
            eprintln!(
                "no acknowledgement of {} in {secs} s: the recipient reads it at its next prompt; check again with foremain bus watch",
                ev.id
            );
            std::process::exit(3);
        };
        println!(
            "acknowledged {} by {} {} at {}: {}",
            ev.id,
            if a.host.is_empty() { "?" } else { &a.host },
            foremain_core::session_view::clip(&a.session_id, 8),
            a.ts,
            foremain_core::session_view::clip(&a.msg, 200)
        );
    }
    Ok(())
}

/// Wait up to `limit` for an event that answers `ev` (its `ref_id` is
/// `ev`'s id, or its `ref` is `ev`'s time), reading the namespace file
/// from where `ev` was written.
fn wait_ack(
    bus: &foremain_bus::file::Bus,
    ev: &foremain_core::bus::Event,
    limit: Duration,
) -> Result<Option<foremain_core::bus::Event>> {
    let ns = if ev.ns.is_empty() {
        INTERNAL
    } else {
        ev.ns.as_str()
    };
    let start = std::time::Instant::now();
    let mut since = 0;
    loop {
        let (recs, end) = bus.read(ns, since)?;
        since = end;
        if let Some(r) = recs.into_iter().find(|r| {
            r.event.ref_id == ev.id
                || (!ev.ts.is_empty() && r.event.reference == ev.ts && r.event.id != ev.id)
        }) {
            return Ok(Some(r.event));
        }
        if start.elapsed() >= limit {
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(500).min(limit.saturating_sub(start.elapsed())));
    }
}

fn print_json(recs: &[Record], ns: &str) -> Result<()> {
    for r in recs {
        println!(
            "{}",
            serde_json::Value::Object(ops::normalized(r, ns != INTERNAL)?)
        );
    }
    Ok(())
}

fn framed(text: &str) -> String {
    if text.is_empty() {
        String::new()
    } else {
        format!("{FRAMING}\n{text}")
    }
}

fn read(env: &Env, m: &ArgMatches) -> Result<()> {
    let o = ops::open(env, &cwd(), s(m, "bus"))?;
    let sid = &o.identity.session_id;
    let topic = s(m, "topic").unwrap_or_default();
    let include_own = m.get_flag("include-own");
    let pol = deliver::Policy::from_env(env, o.bus.now_ms());
    let mut left = m
        .get_one::<u64>("limit")
        .and_then(|l| usize::try_from(*l).ok())
        .unwrap_or(ops::DEFAULT_READ_LIMIT);
    let mut bytes_left = ops::READ_BYTES;
    let mut text = String::new();
    let mut shown = 0usize;
    let mut more = false;
    for ns in o.bus.namespaces()? {
        if left == 0 || bytes_left == 0 {
            more = true;
            break;
        }
        let (since, cutoff) = ops::read_start(&o.bus, &ns, sid, pol.now_ms, pol.catchup_hours)?;
        let page = ops::read_page(
            &o.bus,
            &ns,
            since,
            cutoff.as_deref(),
            left,
            bytes_left,
            |r| {
                (topic.is_empty() || r.event.effective_topic() == topic)
                    && (include_own || r.event.session_id.is_empty() || r.event.session_id != *sid)
            },
        )?;
        left -= page.records.len();
        bytes_left = bytes_left.saturating_sub(page.records.iter().map(|r| r.line.len()).sum());
        more |= page.more;
        shown += page.records.len();
        if m.get_flag("json") {
            print_json(&page.records, &ns)?;
        } else {
            text.push_str(&ops::render_text(&page.records, &ns, &o.identity));
        }
        o.bus.store_cursor(&ns, sid, page.next)?;
    }
    print!("{}", framed(&text));
    if shown == 0 {
        eprintln!("(no new events)");
    }
    if more {
        eprintln!("(more events remain; run foremain bus read again)");
    }
    Ok(())
}

fn tail(env: &Env, m: &ArgMatches) -> Result<()> {
    let o = ops::open(env, &cwd(), s(m, "bus"))?;
    let ns = ns_of(m)?;
    let sid = &o.identity.session_id;
    let since = if m.get_flag("cursor") {
        o.bus.load_cursor(&ns, sid)?
    } else {
        m.get_one::<u64>("since").copied().unwrap_or(0)
    };
    let (recs, end) = o.bus.read(&ns, since)?;
    let shown: Vec<Record> = recs
        .into_iter()
        .filter(|r| s(m, "track").is_none_or(|t| r.event.track == t))
        .filter(|r| s(m, "topic").is_none_or(|t| r.event.effective_topic() == t))
        .collect();
    match s(m, "format").unwrap_or("raw") {
        "json" => print_json(&shown, &ns)?,
        "text" => print!("{}", framed(&ops::render_text(&shown, &ns, &o.identity))),
        _ => {
            for r in &shown {
                println!("{}", r.line);
            }
        }
    }
    if shown.is_empty() && s(m, "format") != Some("text") {
        eprintln!("(no events)");
    }
    if m.get_flag("cursor") {
        o.bus.store_cursor(&ns, sid, end)?;
    }
    Ok(())
}

fn watch(env: &Env, m: &ArgMatches) -> Result<()> {
    use foremain_core::bus_view::{Filter, Kind};
    let kind = s(m, "kind").and_then(|k| Kind::ALL.into_iter().find(|x| x.word() == k));
    let o = crate::bus_watch::Options {
        buses: m
            .get_many::<String>("bus")
            .map_or_else(Vec::new, |v| v.cloned().collect()),
        all: m.get_flag("all"),
        filter: Filter {
            bus: None,
            machine: s(m, "machine").map(str::to_owned),
            program: s(m, "program").map(str::to_owned),
            session: s(m, "session").map(str::to_owned),
            kind,
            hide_status: m.get_flag("hide-status"),
        },
        once: m.get_flag("once"),
        width: m.get_one::<u16>("width").copied().unwrap_or(160),
    };
    crate::bus_watch::run(env, &o)
}

fn ack(env: &Env, m: &ArgMatches) -> Result<()> {
    let o = ops::open(env, &cwd(), s(m, "bus"))?;
    let (ev, orig) = ops::ack(
        &o.bus,
        &o.identity,
        &ns_of(m)?,
        s(m, "id").unwrap_or_default(),
        s(m, "note").unwrap_or_default(),
        ops::shared_approved(env),
    )?;
    println!("{}", ev.id);
    eprintln!(
        "bus[ack] -> session={} ref={} ref_id={}",
        orig.event.session_id, ev.reference, ev.ref_id
    );
    Ok(())
}

fn cursor(env: &Env, m: &ArgMatches) -> Result<()> {
    let o = ops::open(env, &cwd(), s(m, "bus"))?;
    let ns = ns_of(m)?;
    let sid = &o.identity.session_id;
    if let Some(v) = s(m, "set") {
        let off = if v == "end" {
            o.bus.size(&ns)?
        } else {
            v.parse()
                .map_err(|_| anyhow!("--set takes a byte offset or end, got {v:?}"))?
        };
        o.bus.store_cursor(&ns, sid, off)?;
        println!("{off}");
        return Ok(());
    }
    let n = if m.get_flag("stored") {
        o.bus.load_cursor(&ns, sid)?
    } else {
        o.bus.size(&ns)?
    };
    println!("{n}");
    Ok(())
}

fn run_mcp(env: &Env, m: &ArgMatches) -> Result<()> {
    let o = ops::open(env, &cwd(), s(m, "bus"))?;
    mcp::Server::new(env.clone(), o.bus, o.config, o.dir).serve_stdio_blocking()
}

fn import_legacy(env: &Env, m: &ArgMatches) -> Result<()> {
    let dir = cwd();
    if m.get_flag("path") {
        println!("{}", location::clone_legacy_file(env, &dir)?.display());
        return Ok(());
    }
    let p = legacy::plan(env, &dir, s(m, "bus"), s(m, "config").map(Path::new))?;
    if !p.change {
        println!(
            "{} is already in legacy_sources.{} in {}",
            p.source.display(),
            p.bus,
            p.config.display()
        );
        return Ok(());
    }
    if !m.get_flag("apply") {
        println!(
            "would add {} to legacy_sources.{} in {}; run again with --apply to write it",
            p.source.display(),
            p.bus,
            p.config.display()
        );
        return Ok(());
    }
    legacy::apply(&p)?;
    println!(
        "added {} to legacy_sources.{} in {}",
        p.source.display(),
        p.bus,
        p.config.display()
    );
    println!(
        "abusd reads abusd.json only at start; restart it: foremain bus service install --apply restarts the unit, or restart abusd by hand"
    );
    Ok(())
}

fn uid() -> Result<String> {
    match foremain_git::run("id", ["-u"], None, Duration::from_secs(5)) {
        foremain_git::Outcome::Success(o) => Ok(o.stdout.trim().to_string()),
        other => Err(anyhow!(
            "could not find this user's id with `id -u`: {other:?}"
        )),
    }
}

/// `abusd` next to the running `foremain`, then on `PATH`.
fn find_abusd(env: &Env) -> Option<PathBuf> {
    let beside = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(|d| d.join("abusd")))
        .filter(|p| p.is_file());
    beside.or_else(|| {
        env.get("PATH")?
            .split(':')
            .map(|d| Path::new(d).join("abusd"))
            .find(|p| p.is_file())
    })
}

fn run_argv(argv: &[String]) -> Result<foremain_git::Output> {
    let (program, rest) = argv.split_first().context("empty command")?;
    match foremain_git::run(program, rest, None, Duration::from_secs(30)) {
        foremain_git::Outcome::Success(o) => Ok(o),
        foremain_git::Outcome::Failed(o) => Err(anyhow!(
            "`{}` exited {:?}: {}{}",
            argv.join(" "),
            o.code,
            o.stdout.trim(),
            o.stderr.trim()
        )),
        other => Err(anyhow!("`{}`: {other:?}", argv.join(" "))),
    }
}

fn manager() -> Result<Manager> {
    Manager::current().ok_or_else(|| {
        anyhow!(
            "this computer has neither launchd nor systemd; run abusd run under your own supervisor"
        )
    })
}

fn service_cmd(env: &Env, m: &ArgMatches) -> Result<()> {
    let Some((verb, vm)) = m.subcommand() else {
        bail!("service needs install, uninstall or status");
    };
    let mgr = manager()?;
    let uid = uid()?;
    match verb {
        "install" => service_install(env, vm, mgr, &uid),
        "uninstall" => service_uninstall(env, vm, mgr, &uid),
        "status" => service_status(env, mgr, &uid),
        _ => bail!("service needs install, uninstall or status"),
    }
}

fn service_install(env: &Env, vm: &ArgMatches, mgr: Manager, uid: &str) -> Result<()> {
    let abusd = match s(vm, "abusd") {
        Some(p) => PathBuf::from(p),
        None => find_abusd(env).ok_or_else(|| {
            anyhow!("abusd was not found next to foremain or on PATH; install it (cargo install --path crates/abusd) or pass --abusd <path>")
        })?,
    };
    let abusd =
        std::fs::canonicalize(&abusd).with_context(|| format!("abusd at {}", abusd.display()))?;
    let unit = service::unit(env, mgr, &abusd, uid)?;
    let others = service::other_units(env, mgr);
    let cfg = env.config_dir()?.join("abusd.json");
    if vm.get_flag("apply")
        && let Some(why) = crate::doctor::isolation_refusal("foremain bus service install --apply")
    {
        bail!("{why}");
    }
    if !vm.get_flag("apply") {
        println!("would write {}:\n{}", unit.path.display(), unit.text);
        for c in &unit.start {
            println!("would run: {}", c.join(" "));
        }
        if !cfg.exists() {
            println!(
                "note: {} does not exist yet; abusd will not start without it",
                cfg.display()
            );
        }
        for o in &others {
            println!(
                "note: another abusd unit exists: {}; stop and remove it before --apply, or pass --force",
                o.display()
            );
        }
        println!("run again with --apply to write the unit and start abusd");
        return Ok(());
    }
    if !others.is_empty() && !vm.get_flag("force") {
        bail!(
            "another abusd unit exists ({}); two daemons would fight over the same port\n  fix: stop and remove it first, or pass --force to install anyway",
            others
                .iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    if !cfg.exists() {
        bail!(
            "{} does not exist; abusd needs it to know which buses to sync\n  fix: write it (buses, listen or connect endpoints, tls), then run {} check",
            cfg.display(),
            abusd.display()
        );
    }
    let check = run_argv(&[abusd.to_string_lossy().into_owned(), "check".into()])
        .context("abusd check must pass before the unit is installed")?;
    print!("{}", check.stdout);
    if let Some(d) = unit.path.parent() {
        std::fs::create_dir_all(d)?;
    }
    if let Some(d) = unit.log.parent() {
        fsx::ensure_private_dir(d)?;
    }
    std::fs::write(&unit.path, &unit.text)
        .with_context(|| format!("write {}", unit.path.display()))?;
    println!("wrote {}", unit.path.display());
    // A unit already loaded is replaced: stop it first, ignoring "not loaded".
    for c in &unit.stop {
        let _ = run_argv(c);
    }
    for c in &unit.start {
        run_argv(c)?;
        println!("ran: {}", c.join(" "));
    }
    println!(
        "abusd runs as {}; its log is {}",
        unit.path.display(),
        unit.log.display()
    );
    Ok(())
}

fn service_uninstall(env: &Env, vm: &ArgMatches, mgr: Manager, uid: &str) -> Result<()> {
    let unit = service::unit(env, mgr, Path::new("abusd"), uid)?;
    if !unit.path.exists() {
        println!("{} is not installed; nothing to do", unit.path.display());
        return Ok(());
    }
    if !vm.get_flag("apply") {
        for c in &unit.stop {
            println!("would run: {}", c.join(" "));
        }
        println!("would remove {}", unit.path.display());
        println!("run again with --apply to stop abusd and remove the unit");
        return Ok(());
    }
    for c in &unit.stop {
        match run_argv(c) {
            Ok(_) => println!("ran: {}", c.join(" ")),
            Err(e) => println!("note: {e} (the unit was probably not running)"),
        }
    }
    std::fs::remove_file(&unit.path)?;
    println!("removed {}", unit.path.display());
    Ok(())
}

fn service_status(env: &Env, mgr: Manager, uid: &str) -> Result<()> {
    let unit = service::unit(env, mgr, Path::new("abusd"), uid)?;
    let installed = unit.path.exists();
    println!(
        "unit:    {} ({})",
        unit.path.display(),
        if installed {
            "installed"
        } else {
            "not installed"
        }
    );
    let running = installed && run_argv(&unit.status).is_ok();
    println!("running: {}", if running { "yes" } else { "no" });
    println!("log:     {}", unit.log.display());
    let cfg = env.config_dir()?.join("abusd.json");
    println!(
        "config:  {} ({})",
        cfg.display(),
        if cfg.exists() { "present" } else { "absent" }
    );
    for o in service::other_units(env, mgr) {
        println!("other:   {} (another abusd unit)", o.display());
    }
    Ok(())
}

/// The delivery log: `${XDG_STATE_HOME}/foremain/deliver.log`, kept near
/// 256 KB by `fsx::append_line`, which drops the older half at a line
/// boundary.
fn deliver_log(env: &Env, lines: &[String]) {
    const CAP: u64 = 256 * 1024;
    let Ok(dir) = env.paths().state() else { return };
    let p = dir.join("deliver.log");
    let ts = foremain_core::bus::time::format_ts((system_clock())().div_euclid(1000));
    for l in lines {
        let _ = fsx::append_line(&p, &format!("{ts} {l}"), CAP);
    }
}

/// `foremain bus deliver ...` before clap sees it: a delivery hook must
/// never exit non-zero or write to standard error, even on a bad flag, so its
/// arguments are read leniently and problems go to the log. `None` when
/// `args` is not a delivery.
pub fn deliver_early(args: &[std::ffi::OsString]) -> Option<ExitCode> {
    let a: Vec<String> = args
        .iter()
        .map(|x| x.to_string_lossy().into_owned())
        .collect();
    if a.get(1).map(String::as_str) != Some("bus")
        || a.get(2).map(String::as_str) != Some("deliver")
    {
        return None;
    }
    let env = Env::from_process();
    let (mut harness, mut bus, mut problems) = (String::new(), None, vec![]);
    let mut it = a[3..].iter();
    while let Some(x) = it.next() {
        let (k, inline) = match x.split_once('=') {
            Some((k, v)) => (k, Some(v.to_string())),
            None => (x.as_str(), None),
        };
        match k {
            "--harness" | "--hook" => {
                harness = inline.or_else(|| it.next().cloned()).unwrap_or_default();
            }
            "--bus" => bus = inline.or_else(|| it.next().cloned()),
            _ => problems.push(format!("deliver: unknown argument {x:?}")),
        }
    }
    if !problems.is_empty() {
        deliver_log(&env, &problems);
        return Some(ExitCode::SUCCESS);
    }
    Some(run_deliver(&env, &harness, bus.as_deref()))
}

fn run_deliver(env: &Env, name: &str, bus: Option<&str>) -> ExitCode {
    let name = name.to_string();
    let bus = bus.map(String::from);
    let result = std::panic::catch_unwind(|| {
        let Some(h) = Harness::parse(&name) else {
            return deliver::Delivery {
                output: String::new(),
                errors: vec![format!(
                    "deliver: --harness must be one of {}, got {name:?}",
                    Harness::NAMES.join(", ")
                )],
            };
        };
        let mut input = String::new();
        let _ = std::io::stdin().take(4 << 20).read_to_string(&mut input);
        let policy = deliver::Policy::from_env(env, (system_clock())());
        deliver::deliver(env, h, bus.as_deref(), &input, &cwd(), policy)
    });
    let d = result.unwrap_or_else(|_| deliver::Delivery {
        output: String::new(),
        errors: vec!["deliver: panicked".into()],
    });
    if !d.errors.is_empty() {
        deliver_log(env, &d.errors);
    }
    let _ = std::io::stdout().write_all(d.output.as_bytes());
    // A failing hook must not block a prompt.
    ExitCode::SUCCESS
}
