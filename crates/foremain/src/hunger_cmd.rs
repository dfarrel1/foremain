//! `foremain hunger` (design 46): how hard foremAIn uses the capacity it
//! has. `hunger` shows the setting, what it allows under the deployment's
//! limits, every machine and account, and what goldilocks proposes;
//! `hunger set` changes the setting; `hunger history` lists every change.
//!
//! The setting is the newest line of `registers/hunger/<machine>.jsonl` in
//! the fleet store, or under `${state}/hunger/` without one. The keeper
//! runs goldilocks in shadow mode: it logs what it would do to
//! `${state}/hunger/goldilocks.jsonl` and starts, stops and posts nothing.

use std::path::{Path, PathBuf};

use clap::{Arg, ArgAction, ArgMatches, Command};
use foremain_core::effort_links::{Placed, Proposal, WAITS};
use foremain_core::fleet::{self, FleetConfig, Liveness, MachineFile};
use foremain_core::session_view::{Row, ago};
use foremain_workgraph::WorkGraph;
use foremain_workgraph::goldilocks::{self, Card, Kind, Ready, Report};
use foremain_workgraph::hunger::{self, Allowed, Entry, Level, Limits, Overrides};
use foremain_workgraph::reconcile::Status;

use crate::fleet_cmd::Store;
use crate::repo::{Ctx, Io};
use crate::say;
use crate::sessions::ctx::Ctx as SCtx;

/// Proposals shown without `--all`.
const SHOWN: usize = 12;
/// A program's status older than this is not read as ready work.
const STATUS_FRESH_SECS: i64 = 3600;
/// Where a register line or a log line is cut back.
const LOG_CAP: u64 = 8 << 20;

/// `foremain hunger`.
pub fn command() -> Command {
    Command::new("hunger")
        .about("How hard foremAIn uses the machines and accounts it has, within this deployment's limits (design 46)")
        .args_conflicts_with_subcommands(true)
        .arg(crate::output::json_flag())
        .arg(
            Arg::new("all")
                .long("all")
                .action(ArgAction::SetTrue)
                .help("Every proposal, not the first 12"),
        )
        .subcommand(
            Command::new("set")
                .about("Set the level, or one value on its own; the deployment's limits still hold")
                .arg(
                    Arg::new("level")
                        .value_name("LEVEL")
                        .value_parser(Level::ALL.map(Level::name))
                        .help("Start from this level's values: off, low, medium, high or max"),
                )
                .arg(
                    Arg::new("max-machines")
                        .long("max-machines")
                        .value_name("N")
                        .value_parser(clap::value_parser!(u32)),
                )
                .arg(
                    Arg::new("max-lanes-per-account")
                        .long("max-lanes-per-account")
                        .value_name("N")
                        .value_parser(clap::value_parser!(u32)),
                )
                .arg(
                    Arg::new("accounts")
                        .long("accounts")
                        .value_name("A,B")
                        .help("The accounts new lanes may use"),
                )
                .arg(
                    Arg::new("burst")
                        .long("burst")
                        .value_name("on|off")
                        .value_parser(["on", "off"]),
                )
                .arg(
                    Arg::new("spend-cap")
                        .long("spend-cap")
                        .value_name("USD")
                        .value_parser(clap::value_parser!(f64))
                        .help("Monthly spend on all work machines, under the deployment's cap"),
                ),
        )
        .subcommand(
            Command::new("act")
                .about("Carry out goldilocks' start and stop cards, or only propose them (design 46.7)")
                .arg(
                    Arg::new("switch")
                        .value_name("on|off")
                        .required(true)
                        .value_parser(["on", "off"]),
                ),
        )
        .subcommand(
            Command::new("focus")
                .about("The lanes the keeper keeps going when they sit idle at their prompt (design 46.8)")
                .subcommand(
                    Command::new("add")
                        .about("Keep these lanes going")
                        .arg(focus_lanes()),
                )
                .subcommand(
                    Command::new("remove")
                        .about("Leave these lanes alone again")
                        .arg(focus_lanes()),
                ),
        )
        .subcommand(
            Command::new("history")
                .about("Every change to the setting, oldest first")
                .arg(crate::output::json_flag()),
        )
}

fn focus_lanes() -> Arg {
    Arg::new("lanes")
        .value_name("LANE")
        .required(true)
        .num_args(1..)
        .help("A lane, or a session by its tab name")
}

/// Run `foremain hunger`.
pub fn run(m: &ArgMatches, ctx: &Ctx, io: &mut Io<'_>) -> u8 {
    let (verb, r) = match m.subcommand() {
        Some(("set", sm)) => ("hunger set", set(sm, ctx, io)),
        Some(("act", sm)) => ("hunger act", act(sm, ctx, io)),
        Some(("focus", sm)) => ("hunger focus", focus(sm, ctx, io)),
        Some(("history", sm)) => ("hunger history", history(sm, ctx, io)),
        _ => ("hunger", show(m, ctx, io)),
    };
    match r {
        Ok(()) => 0,
        Err(e) => {
            say!(io.err, "foremain {verb}: {e}");
            1
        }
    }
}

/// Where the setting and the limits come from.
struct Place {
    sctx: SCtx,
    fleet: FleetConfig,
    store: Option<Store>,
    limits: Limits,
}

impl Place {
    fn of(ctx: &Ctx) -> Result<Place, String> {
        let user = ctx.user_config().required()?;
        let sctx = SCtx::from_repo(ctx)?;
        let (fleet, store, limits) = parts(&sctx, &user)?;
        Ok(Place {
            sctx,
            fleet,
            store,
            limits,
        })
    }

    fn registers(&self) -> PathBuf {
        registers(self.store.as_ref(), &self.sctx.state)
    }
}

/// The fleet section, its store and the limits, from the user config.
fn parts(
    sctx: &SCtx,
    user: &foremain_core::user_config::UserConfig,
) -> Result<(FleetConfig, Option<Store>, Limits), String> {
    let fleet = user
        .parse_section::<FleetConfig>("fleet")?
        .unwrap_or_default();
    let limits = limits_of(user)?;
    let store = Store::from_config(&fleet, sctx.env.vars(), &sctx.machine)?;
    Ok((fleet, store, limits))
}

/// The `hunger` section of the user config, checked; none is every
/// default, which adds no machine and spends nothing.
pub(crate) fn limits_of(user: &foremain_core::user_config::UserConfig) -> Result<Limits, String> {
    let l = user.parse_section::<Limits>("hunger")?.unwrap_or_default();
    l.check()?;
    Ok(l)
}

/// The register folder: in the fleet store when there is one.
pub(crate) fn registers(store: Option<&Store>, state: &Path) -> PathBuf {
    store
        .map_or_else(|| state.join("hunger"), |s| s.dir.clone())
        .join("registers")
        .join("hunger")
}

/// Every entry of every register file, oldest first. A file that does not
/// parse is an error naming it: skipping it could bring an older setting
/// back in force.
pub(crate) fn entries(dir: &Path) -> Result<Vec<Entry>, String> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Ok(Vec::new());
    };
    let mut files: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "jsonl"))
        .collect();
    files.sort();
    let mut out = Vec::new();
    for f in files {
        let text = std::fs::read_to_string(&f).map_err(|e| format!("{}: {e}", f.display()))?;
        out.extend(hunger::parse(&text).map_err(|e| format!("{}: {e}", f.display()))?);
    }
    hunger::sort(&mut out);
    Ok(out)
}

/// One dry pass: the setting, what it allows, and what goldilocks proposes.
struct Reading {
    /// Every entry of the setting's registers, oldest first.
    entries: Vec<Entry>,
    allowed: Allowed,
    /// Machines up.
    up: u32,
    report: Report,
    /// The heartbeats, placements and rules it was placed by.
    placed: crate::place::Inputs,
    /// Programs whose last pass was not read.
    unread: Vec<String>,
}

fn reading(
    sctx: &SCtx,
    fleet: &FleetConfig,
    store: Option<&Store>,
    limits: &Limits,
) -> Result<Reading, String> {
    let entries = entries(&registers(store, &sctx.state))?;
    let now = sctx.now;
    let mut machines = live_machines(sctx, fleet, store)?;
    hold_nodes(store, &mut machines);
    let up = u32::try_from(machines.len()).unwrap_or(u32::MAX);
    let allowed = hunger::allowed(entries.last(), limits, up, now);
    let (passes, unread) = last_passes(sctx);
    let heartbeat = fleet.durations()?.heartbeat;
    let register = crate::place::register(&crate::place::register_dir(store, &sctx.state))?;
    let (_, report) = pass_with_holds(passes.as_deref(), store, now, |ready| {
        goldilocks::pass(
            &machines,
            ready,
            &register,
            &allowed,
            limits,
            fleet.min_disk_gib,
            heartbeat,
            now,
        )
    });
    let placed = crate::place::Inputs {
        rules: allowed.rules(limits, fleet.min_disk_gib, heartbeat),
        machines,
        register,
    };
    Ok(Reading {
        entries,
        allowed,
        up,
        report,
        placed,
        unread,
    })
}

/// What hunger proposes and why the rest of the ready work waits, in the
/// plain facts the effort board links (design 50.5).
fn proposals(report: &Report) -> Vec<Proposal> {
    let cards = report.cards.iter().map(|c| Proposal {
        kind: c.kind.word().to_owned(),
        subject: c.subject.clone(),
        place: c.machine.clone(),
        why: c.why.clone(),
    });
    let waits = report.waits.iter().map(|(subject, why)| Proposal {
        kind: WAITS.into(),
        subject: subject.clone(),
        place: None,
        why: why.clone(),
    });
    cards.chain(waits).collect()
}

/// Hunger's proposals and the standing placements, for the effort board
/// (design 50.5).
pub(crate) fn for_links(sctx: &SCtx) -> Result<(Vec<Proposal>, Vec<Placed>), String> {
    let user = sctx.user_config().required()?;
    let (fleet, store, limits) = parts(sctx, &user)?;
    let r = reading(sctx, &fleet, store.as_ref(), &limits)?;
    Ok((
        proposals(&r.report),
        crate::place::placed(&r.placed, sctx.now),
    ))
}

fn show(m: &ArgMatches, ctx: &Ctx, io: &mut Io<'_>) -> Result<(), String> {
    let p = Place::of(ctx)?;
    let now = p.sctx.now;
    let Reading {
        entries: all,
        allowed,
        up,
        report,
        placed,
        unread,
    } = reading(&p.sctx, &p.fleet, p.store.as_ref(), &p.limits)?;
    let current = all.last();
    let pending = crate::place::pending_lines(&placed, now);
    let back = crate::status_links::back(&p.sctx, |i| {
        proposals(&report)
            .into_iter()
            .map(|x| (x.subject.clone(), i.of_name(&x.subject)))
            .chain(
                crate::place::placed(&placed, now)
                    .into_iter()
                    .map(|x| (x.lane.clone(), i.of_name(&x.lane))),
            )
            .collect()
    });
    if m.get_flag("json") {
        crate::output::write_json(
            io.out,
            &crate::output::stamped(
                foremain_core::schema::Output::Hunger,
                &crate::status_links::with_back(
                    serde_json::json!({
                        "setting": current,
                        "allowed": allowed,
                        "report": report,
                        "not_read": unread,
                    }),
                    back.as_ref(),
                ),
            ),
        );
        return Ok(());
    }
    let limit = if m.get_flag("all") { usize::MAX } else { SHOWN };
    let acted = hunger::act_set(&all);
    for l in show_lines(current, acted, &allowed, &report, &unread, up, limit, now) {
        say!(io.out, "{l}");
    }
    if !pending.is_empty() {
        say!(io.out, "\nplacements (design 48)");
        for l in pending {
            say!(io.out, "{l}");
        }
    }
    crate::status_links::say_back(back.as_ref(), io);
    Ok(())
}

/// The text of `foremain hunger`.
#[allow(clippy::too_many_arguments)]
fn show_lines(
    current: Option<&Entry>,
    acted: Option<&Entry>,
    a: &Allowed,
    r: &Report,
    unread: &[String],
    up: u32,
    limit: usize,
    now: i64,
) -> Vec<String> {
    let mut out = Vec::new();
    let ladder: Vec<String> = Level::ALL
        .iter()
        .map(|l| {
            if *l == a.level {
                format!("[{}]", l.name())
            } else {
                l.name().to_owned()
            }
        })
        .collect();
    out.push(format!("hunger  {}", ladder.join("  ")));
    out.push(match current {
        Some(e) => {
            let own = e.overrides.words();
            format!(
                "set on {} {} ago{}",
                e.machine,
                ago(now, e.at),
                if own.is_empty() {
                    String::new()
                } else {
                    format!(" · set on their own: {}", own.join(" · "))
                }
            )
        }
        None => "not set: off until `foremain hunger set <level>`".to_owned(),
    });
    out.push(match acted {
        Some(e) if e.act => format!(
            "acting: on, set on {} {} ago: starts and stops lanes (design 46.7)",
            e.machine,
            ago(now, e.at)
        ),
        _ => {
            "shadow mode: proposes and acts on nothing (`foremain hunger act on` to act)".to_owned()
        }
    });
    if let Some(e) = current.filter(|e| !e.focus.is_empty()) {
        out.push(focus_line(&e.focus));
    }
    let spend = a
        .spend_cap_usd
        .map_or_else(|| "none".to_owned(), |c| format!("${c:.0} a month"));
    out.push(if a.level == Level::Off {
        format!("allowed  no new lanes; running lanes finish · machines {} ({up} up) · spend cap {spend}", a.machines)
    } else {
        format!(
            "allowed  machines {} ({up} up) · lanes per account {} · no new lane past {:.0}% used · burst {} · spend cap {spend}",
            a.machines,
            a.lanes_per_account,
            a.ceiling,
            if a.burst { "on" } else { "off" },
        )
    });
    if let Some(acc) = &a.accounts {
        out.push(format!("accounts allowed  {}", acc.join(", ")));
    }
    for h in &a.held {
        out.push(format!("held by this deployment's limits: {h}"));
    }
    out.extend(table_lines(r));
    out.extend(proposal_lines(r, unread, limit));
    out
}

/// The accounts and machines tables.
fn table_lines(r: &Report) -> Vec<String> {
    let mut out = vec![String::new()];
    let w = r
        .accounts
        .iter()
        .map(|l| l.account.chars().count())
        .max()
        .unwrap_or(0)
        .max(23);
    out.push(format!(
        "{:<w$} {:>8} {:>6}  {}",
        "account", "sessions", "used", "new lane"
    ));
    for l in &r.accounts {
        out.push(format!(
            "{:<w$} {:>8} {:>6}  {}",
            l.account,
            l.sessions,
            l.used_percent
                .map_or_else(|| "-".to_owned(), |u| format!("{u:.0}%")),
            l.no_room.as_deref().unwrap_or("room")
        ));
    }
    out.push(String::new());
    out.push(format!(
        "{:<20} {:<8} {:>9} {:>11} {:>5} {:>5} {:>5}",
        "machine", "load", "per core", "band", "busy", "idle", "free"
    ));
    for l in &r.machines {
        out.push(format!(
            "{:<20} {:<8} {:>9.2} {:>11} {:>5} {:>5} {:>5}",
            l.machine,
            l.standing.word(),
            l.load_per_core,
            format!("{:.2}-{:.2}", l.band.low, l.band.high),
            l.busy,
            l.idle,
            l.free
        ));
    }
    out
}

/// The ready work, what was not read, and the proposals.
fn proposal_lines(r: &Report, unread: &[String], limit: usize) -> Vec<String> {
    let mut out = vec![String::new()];
    out.push(match r.ready {
        Some(n) => format!("ready work: {n} item(s) no live session holds"),
        None => "ready work: not known (no dag.graphs program is configured)".to_owned(),
    });
    for u in unread {
        out.push(format!("not read: {u}"));
    }
    out.push(format!(
        "proposals (shadow mode: shown and logged; nothing starts or stops): {}",
        r.cards.len()
    ));
    for c in r.cards.iter().take(limit) {
        let place = match (&c.machine, &c.account) {
            (Some(m), Some(a)) => format!(" on {m} as {a}"),
            (Some(m), None) => format!(" on {m}"),
            _ => String::new(),
        };
        out.push(format!(
            "  {:<11} {}{place} · {}",
            c.kind.word(),
            c.subject,
            c.why
        ));
    }
    if r.cards.len() > limit {
        out.push(format!(
            "  {} more: foremain hunger --all",
            r.cards.len() - limit
        ));
    }
    out
}

/// What `foremain waits` (54) reads.
pub(crate) struct Seen {
    /// The live machines' heartbeats, this one's taken now.
    pub machines: Vec<MachineFile>,
    /// The lanes' leases.
    pub leases: crate::fleet_cmd::Leases,
    /// Each program's graph and last pass.
    pub passes: Vec<(WorkGraph, Status)>,
    /// The floor of free disk on every machine.
    pub min_disk_gib: u64,
    /// Machines and programs that could not be read, with why.
    pub unread: Vec<String>,
}

/// Read the machines, leases and programs once, changing nothing.
pub(crate) fn seen(sctx: &SCtx) -> Result<Seen, String> {
    let user = sctx.user_config().required()?;
    let (fleet, store, _) = parts(sctx, &user)?;
    let machines = live_machines(sctx, &fleet, store.as_ref())?;
    let (passes, mut unread) = last_passes(sctx);
    let mut leases = crate::fleet_cmd::Leases::default();
    if let Some(s) = &store {
        leases = s.read_leases();
        unread.extend(leases.unread.iter().map(|(_, e)| format!("lease {e}")));
        unread.extend(
            s.machines()
                .iter()
                .filter(|f| !machines.iter().any(|m| m.machine == f.machine))
                .map(|f| format!("{}: last heard from {} ago", f.machine, ago(sctx.now, f.at))),
        );
    }
    Ok(Seen {
        machines,
        leases,
        passes: passes.unwrap_or_default(),
        min_disk_gib: fleet.min_disk_gib,
        unread,
    })
}

/// The heartbeats of the machines heard from within `fleet.severed_after`,
/// this machine's taken fresh; without a fleet store, this machine alone.
fn live_machines(
    sctx: &SCtx,
    config: &FleetConfig,
    store: Option<&Store>,
) -> Result<Vec<MachineFile>, String> {
    let others = live_others(sctx, config, store)?;
    Ok(with_own(sctx, config, store, others))
}

/// The heartbeats of the other live machines in the fleet store.
pub(crate) fn live_others(
    sctx: &SCtx,
    config: &FleetConfig,
    store: Option<&Store>,
) -> Result<Vec<MachineFile>, String> {
    let Some(store) = store else {
        return Ok(Vec::new());
    };
    let severed_after = config.durations()?.severed_after;
    Ok(store
        .machines()
        .into_iter()
        .filter(|f| f.machine != sctx.machine)
        .filter(|f| {
            matches!(
                fleet::liveness(f.at, sctx.now, severed_after),
                Liveness::Live(_)
            )
        })
        .collect())
}

/// `others` and this machine's heartbeat, taken now, by machine name.
pub(crate) fn with_own(
    sctx: &SCtx,
    config: &FleetConfig,
    store: Option<&Store>,
    others: Vec<MachineFile>,
) -> Vec<MachineFile> {
    let mut out = others;
    out.push(match store {
        Some(s) => crate::fleet_cmd::heartbeat_of(sctx, config, s),
        None => crate::fleet_cmd::heartbeat_with(sctx, config.slots, 0),
    });
    out.sort_by(|a, b| a.machine.cmp(&b.machine));
    out
}

/// Hunger's pass over the ready work, `run`, with the items coordination
/// holds (design 51.8) left out of it and their cards added; in shadow
/// mode they stay in the ready work. A hold behind a ready item the pass
/// does not start is dropped and the pass run again, so nothing waits for
/// a substrate nobody is about to use. Returns the ready work that may
/// start, and the report.
fn pass_with_holds(
    passes: Option<&[(WorkGraph, Status)]>,
    store: Option<&Store>,
    now: i64,
    run: impl Fn(Option<&[Ready]>) -> Report,
) -> (Option<Vec<Ready>>, Report) {
    use foremain_workgraph::hold;
    let Some(passes) = passes else {
        return (None, run(None));
    };
    let blocks: Vec<&hold::Block> = passes
        .iter()
        .filter_map(|(_, s)| s.coupling.as_ref())
        .collect();
    let all = unheld(passes, store);
    let mut released = std::collections::BTreeSet::new();
    // Each round releases at least one more held item, so it ends.
    loop {
        let (ready, held) = hold::cards(&blocks, all.clone(), &released, now);
        let mut report = run(Some(&ready));
        let more = hold::unstarted(&blocks, &all, &released, &report);
        if more.is_empty() {
            with_held(&mut report, held);
            return (Some(ready), report);
        }
        released.extend(more);
    }
}

/// Cards for held items, after the starts.
fn with_held(report: &mut Report, held: Vec<Card>) {
    let at = report
        .cards
        .iter()
        .position(|c| c.kind != Kind::Start)
        .unwrap_or(report.cards.len());
    report.cards.splice(at..at, held);
}

/// The ready work of `passes`, most urgent first within each program.
/// Work whose lane has a lease on any machine is taken and left out, so
/// it is started once (design 46.7).
fn unheld(passes: &[(WorkGraph, Status)], store: Option<&Store>) -> Vec<Ready> {
    let mut ready: Vec<Ready> = passes
        .iter()
        .flat_map(|(g, s)| goldilocks::ready_of(s, Some(g)))
        .collect();
    if let Some(st) = store {
        let leased: std::collections::BTreeSet<String> =
            st.leases().into_iter().map(|l| l.lane).collect();
        ready.retain(|r| !leased.contains(&r.lane));
    }
    ready
}

/// Every `dag.graphs` program's graph and last pass; `None` when no
/// program is configured. A program whose graph or status cannot be read,
/// or whose last pass is over an hour old, is named in the second list and
/// left out.
pub(crate) fn last_passes(sctx: &SCtx) -> (Option<Vec<(WorkGraph, Status)>>, Vec<String>) {
    let graphs = match crate::dag::load_config(sctx) {
        Ok(c) => c.graphs,
        Err(e) => return (None, vec![e]),
    };
    if graphs.is_empty() {
        return (None, Vec::new());
    }
    let mut passes = Vec::new();
    let mut unread = Vec::new();
    for g in &graphs {
        let graph = match crate::dag::load_graph(Path::new(g)) {
            Ok(l) => l.graph,
            Err(e) => {
                unread.push(format!("{g}: {}", e.join("; ")));
                continue;
            }
        };
        let program = graph.program.clone();
        let path = crate::dag::state_dir(&sctx.state, &program).join("status.json");
        let status = std::fs::read_to_string(&path)
            .map_err(|e| e.to_string())
            .and_then(|t| serde_json::from_str::<Status>(&t).map_err(|e| e.to_string()));
        match status {
            Ok(s) if sctx.now - s.at <= STATUS_FRESH_SECS => passes.push((graph, s)),
            Ok(s) => unread.push(format!(
                "{program}: its last pass is {} old",
                ago(sctx.now, s.at)
            )),
            Err(e) => unread.push(format!("{program}: {}: {e}", path.display())),
        }
    }
    (Some(passes), unread)
}

/// Each machine's sessions with the open work nodes of their lanes as
/// work they hold, so an idle one is handed off, not closed.
fn hold_nodes(store: Option<&Store>, machines: &mut [MachineFile]) {
    if let Some(s) = store {
        for m in machines {
            crate::hunger_act::hold_open_nodes(s, &m.machine.clone(), &mut m.top.sessions);
        }
    }
}

fn set(m: &ArgMatches, ctx: &Ctx, io: &mut Io<'_>) -> Result<(), String> {
    let p = Place::of(ctx)?;
    let level = m.get_one::<String>("level").and_then(|s| Level::parse(s));
    let over = Overrides {
        max_machines: m.get_one::<u32>("max-machines").copied(),
        max_lanes_per_account: m.get_one::<u32>("max-lanes-per-account").copied(),
        accounts: m
            .get_one::<String>("accounts")
            .map(|s| s.split(',').map(|x| x.trim().to_owned()).collect()),
        burst: m.get_one::<String>("burst").map(|s| s == "on"),
        spend_cap_usd: m.get_one::<f64>("spend-cap").copied(),
    };
    if level.is_none() && over.is_empty() {
        return Err(
            "nothing to set\nfix: foremain hunger set medium, or a value such as --max-lanes-per-account 3"
                .into(),
        );
    }
    hunger::check_overrides(&over)?;
    let e = write_setting(&p, "set", io, |cur, machine, now| {
        hunger::next(cur, level, &over, machine, now)
    })?;
    let up =
        u32::try_from(live_machines(&p.sctx, &p.fleet, p.store.as_ref()).map_or(1, |v| v.len()))
            .unwrap_or(u32::MAX);
    let a = hunger::allowed(Some(&e), &p.limits, up, p.sctx.now);
    say!(
        io.out,
        "hunger {}: machines {} · lanes per account {} · burst {}",
        e.level.name(),
        a.machines,
        a.lanes_per_account,
        if a.burst { "on" } else { "off" }
    );
    for h in &a.held {
        say!(io.out, "held by this deployment's limits: {h}");
    }
    Ok(())
}

/// Sync, read the setting in force, append the line `make` builds from it
/// to this machine's register, and sync again. The newest setting may be on
/// another machine, so it is read after the first sync; an unreachable
/// store is said and the line is shared at the keeper's next sync.
fn write_setting(
    p: &Place,
    verb: &str,
    io: &mut Io<'_>,
    make: impl FnOnce(Option<&Entry>, &str, i64) -> Entry,
) -> Result<Entry, String> {
    if let Some(s) = &p.store
        && let Err(e) = s.sync()
    {
        say!(
            io.err,
            "foremain hunger {verb}: the fleet store did not sync ({e}); set here, and shared at the keeper's next sync"
        );
    }
    let dir = p.registers();
    let all = entries(&dir)?;
    let e = make(all.last(), &p.sctx.machine, p.sctx.now);
    let line = serde_json::to_string(&e).map_err(|e| e.to_string())?;
    let file = dir.join(format!("{}.jsonl", p.sctx.machine));
    foremain_sys::fsx::append_line(&file, &line, LOG_CAP)
        .map_err(|e| format!("{}: {e}", file.display()))?;
    if let Some(s) = &p.store
        && let Err(e) = s.sync()
    {
        say!(
            io.err,
            "foremain hunger {verb}: written here; the fleet store did not sync ({e}), the keeper's next sync shares it"
        );
    }
    Ok(e)
}

/// `hunger act on|off` (design 46.7): keeps the level and values.
fn act(m: &ArgMatches, ctx: &Ctx, io: &mut Io<'_>) -> Result<(), String> {
    let p = Place::of(ctx)?;
    let on = m.get_one::<String>("switch").is_some_and(|s| s == "on");
    let e = write_setting(&p, "act", io, |cur, machine, now| {
        hunger::with_act(cur, on, machine, now)
    })?;
    say!(
        io.out,
        "{} at hunger {}",
        if on {
            "acting: the keeper starts lanes for ready work and closes idle lanes that hold nothing"
        } else {
            "shadow mode: goldilocks proposes and acts on nothing"
        },
        e.level.name()
    );
    if on && p.store.is_none() {
        say!(
            io.out,
            "no fleet.repo is set: no lane is started or closed until one is (design 46.7)"
        );
    }
    Ok(())
}

/// `hunger focus [add|remove <lane>...]` (design 46.8): keeps the level,
/// the values and acting.
fn focus(m: &ArgMatches, ctx: &Ctx, io: &mut Io<'_>) -> Result<(), String> {
    let p = Place::of(ctx)?;
    let Some((verb, sm)) = m.subcommand() else {
        let all = entries(&p.registers())?;
        let lanes = all.last().map_or_default(|e| e.focus.clone());
        if lanes.is_empty() {
            say!(
                io.out,
                "no focus lanes: foremain hunger focus add <lane> names one"
            );
        }
        for l in lanes {
            say!(io.out, "{l}");
        }
        return Ok(());
    };
    let lanes: Vec<String> = sm
        .get_many::<String>("lanes")
        .map_or_default(|v| v.map(|l| l.trim().to_owned()).collect());
    if let Some(bad) = lanes
        .iter()
        .find(|l| l.is_empty() || l.contains(char::is_control))
    {
        return Err(format!(
            "{bad:?} is not a lane name\nfix: foremain hunger focus add <lane>"
        ));
    }
    let e = write_setting(&p, "focus", io, |cur, machine, now| {
        let (add, remove) = if verb == "add" {
            (lanes.as_slice(), &[][..])
        } else {
            (&[][..], lanes.as_slice())
        };
        hunger::with_focus(cur, add, remove, machine, now)
    })?;
    say!(io.out, "{}", focus_line(&e.focus));
    Ok(())
}

/// The focus lanes in one line.
fn focus_line(lanes: &[String]) -> String {
    if lanes.is_empty() {
        "focus lanes  none".to_owned()
    } else {
        format!(
            "focus lanes  {}: each is told to keep going when it sits idle at its prompt",
            lanes.join(", ")
        )
    }
}

fn history(m: &ArgMatches, ctx: &Ctx, io: &mut Io<'_>) -> Result<(), String> {
    let p = Place::of(ctx)?;
    let all = entries(&p.registers())?;
    if m.get_flag("json") {
        crate::output::write_json(io.out, &all);
        return Ok(());
    }
    if all.is_empty() {
        say!(io.out, "hunger has never been set: it is off");
    }
    let mut acting = false;
    let mut focus: &[String] = &[];
    for e in &all {
        let mut own = e.overrides.words();
        if e.act != acting {
            own.push(format!("act {}", if e.act { "on" } else { "off" }));
            acting = e.act;
        }
        if e.focus != focus {
            own.push(if e.focus.is_empty() {
                "focus none".to_owned()
            } else {
                format!("focus {}", e.focus.join(","))
            });
            focus = &e.focus;
        }
        say!(
            io.out,
            "{}  {:<16} {:<6}{}",
            foremain_core::time::utc_seconds(e.at),
            e.machine,
            e.level.name(),
            if own.is_empty() {
                String::new()
            } else {
                format!("  {}", own.join(" · "))
            }
        );
    }
    Ok(())
}

/// The keeper's goldilocks pass (design 46.4), with the fleet store's
/// sync: on the proposer among the live machines, or on the one machine
/// when there is no store. Appends the report to
/// `${state}/hunger/goldilocks.jsonl` when its proposals changed. In shadow
/// mode nothing starts, stops or posts. When acting (46.7), every machine
/// closes its own idle lanes that hold nothing, and the proposer places a
/// lane for each granted start card on every pass; each action is a line
/// of `${state}/hunger/acted.jsonl`. Every machine also keeps its own focus
/// lanes going (46.8), acting or not. Returns a line for the keeper's log
/// when something failed.
pub fn keeper_pass(sctx: &SCtx) -> Option<String> {
    let r = (|| -> Result<(), String> {
        let user = sctx.user_config().or_default();
        let fleet = user
            .parse_section::<FleetConfig>("fleet")?
            .unwrap_or_default();
        let limits = limits_of(&user)?;
        let store = Store::from_config(&fleet, sctx.env.vars(), &sctx.machine)?;
        let all = entries(&registers(store.as_ref(), &sctx.state))?;
        let acting = all.last().is_some_and(|e| e.act);
        let focus = all.last().map_or(&[][..], |e| e.focus.as_slice());
        own_sessions(sctx, store.as_ref(), acting, focus, &limits)?;
        let others = live_others(sctx, &fleet, store.as_ref())?;
        // Decided by name first: a machine that will not propose takes no
        // heartbeat of its own here.
        let names: Vec<&str> = others
            .iter()
            .map(|m| m.machine.as_str())
            .chain([sctx.machine.as_str()])
            .collect();
        if fleet::proposer(&names).as_deref() != Some(sctx.machine.as_str()) {
            return Ok(());
        }
        let (passes, _) = last_passes(sctx);
        let mut machines = with_own(sctx, &fleet, store.as_ref(), others);
        // Marked whether or not this machine acts: the marks also decide
        // which idle sessions the cards hand off rather than stop.
        if let (Some(s), Some(ps)) = (&store, &passes) {
            let statuses: Vec<Status> = ps.iter().map(|(_, st)| st.clone()).collect();
            let sessions: Vec<(&str, &[Row])> = machines
                .iter()
                .map(|m| (m.machine.as_str(), m.top.sessions.as_slice()))
                .collect();
            crate::hunger_act::mark_nodes(s, &statuses, &sessions)?;
        }
        hold_nodes(store.as_ref(), &mut machines);
        let up = u32::try_from(machines.len()).unwrap_or(u32::MAX);
        let allowed = hunger::allowed(all.last(), &limits, up, sctx.now);
        let register =
            crate::place::register(&crate::place::register_dir(store.as_ref(), &sctx.state))?;
        let heartbeat = fleet.durations()?.heartbeat;
        let (ready, report) =
            pass_with_holds(passes.as_deref(), store.as_ref(), sctx.now, |ready| {
                goldilocks::pass(
                    &machines,
                    ready,
                    &register,
                    &allowed,
                    &limits,
                    fleet.min_disk_gib,
                    heartbeat,
                    sctx.now,
                )
            });
        // Acting places on every pass, not only when the cards changed: a
        // placed lane's lease takes its work off the next pass's list.
        if acting && let Some(s) = &store {
            let started = crate::hunger_act::starts(
                sctx,
                s,
                &report,
                ready.as_deref().unwrap_or_default(),
                fleet.durations()?.lease_ttl,
            );
            crate::hunger_act::record(&sctx.state, &started)?;
        }
        let log = sctx.state.join("hunger").join("goldilocks.jsonl");
        if last_report(&log).is_some_and(|l| l.same_cards(&report)) {
            return Ok(());
        }
        let line = serde_json::to_string(&report).map_err(|e| e.to_string())?;
        foremain_sys::fsx::append_line(&log, &line, LOG_CAP)
            .map_err(|e| format!("{}: {e}", log.display()))?;
        let starts = report
            .cards
            .iter()
            .filter(|c| c.kind == Kind::Start)
            .count();
        eprintln!(
            "keeper: hunger {}: {} proposal(s), {starts} start(s), {}",
            report.level.name(),
            report.cards.len(),
            if acting { "acting" } else { "shadow mode" }
        );
        Ok(())
    })();
    r.err().map(|e| format!("hunger: {e}"))
}

/// This machine's part of a keeper pass on its own sessions: focus lanes
/// kept going (46.8), and idle lanes closed when acting (46.7). Only the
/// machine a session runs on can close it or type into it.
fn own_sessions(
    sctx: &SCtx,
    store: Option<&Store>,
    acting: bool,
    focus: &[String],
    limits: &Limits,
) -> Result<(), String> {
    let closing = store.filter(|_| acting);
    if closing.is_some() || !focus.is_empty() {
        let rows = || {
            let cache = crate::sessions::accounts::read(sctx);
            let mut rows = crate::sessions::top::local_rows(sctx, cache.as_ref());
            if let Some(s) = store {
                crate::hunger_act::hold_open_nodes(s, &sctx.machine, &mut rows);
            }
            rows
        };
        let now_rows = rows();
        if !focus.is_empty() {
            let told = crate::focus::keep_going(
                sctx,
                focus,
                &store.map_or_default(Store::leases),
                &now_rows,
                &crate::sessions::limits::terminals(),
                &crate::sessions::top::tty_of,
                limits
                    .focus_prompt
                    .as_deref()
                    .unwrap_or(hunger::FOCUS_PROMPT),
            )?;
            for l in told {
                eprintln!("keeper: {l}");
            }
        }
        if let Some(s) = closing {
            let stopped =
                crate::hunger_act::stops(sctx, s, &now_rows, focus, limits.idle_secs()?, &rows);
            crate::hunger_act::record(&sctx.state, &stopped)?;
        }
    }
    Ok(())
}

/// The newest report in the log; none when it is empty or its last line
/// does not parse.
fn last_report(log: &Path) -> Option<Report> {
    let text = std::fs::read_to_string(log).ok()?;
    let last = text.lines().rev().find(|l| !l.trim().is_empty())?;
    serde_json::from_str(last).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(at: i64, machine: &str, level: Level) -> Entry {
        hunger::next(None, Some(level), &Overrides::default(), machine, at)
    }

    #[test]
    fn the_setting_is_the_newest_line_of_every_machines_file() {
        let t = tempfile::tempdir().unwrap();
        let dir = registers(None, t.path());
        std::fs::create_dir_all(&dir).unwrap();
        let line = |e: &Entry| serde_json::to_string(e).unwrap() + "\n";
        std::fs::write(
            dir.join("host-a.jsonl"),
            line(&entry(10, "host-a", Level::Low)) + &line(&entry(30, "host-a", Level::High)),
        )
        .unwrap();
        std::fs::write(
            dir.join("host-b.jsonl"),
            line(&entry(20, "host-b", Level::Max)),
        )
        .unwrap();
        let all = entries(&dir).unwrap();
        assert_eq!(
            all.iter().map(|e| e.level).collect::<Vec<_>>(),
            [Level::Low, Level::Max, Level::High]
        );
        std::fs::write(dir.join("host-c.jsonl"), "not json\n").unwrap();
        let err = entries(&dir).unwrap_err();
        assert!(
            err.contains("host-c.jsonl") && err.contains("line 1"),
            "{err}"
        );
    }

    #[test]
    fn cards_for_held_items_come_after_the_starts() {
        let card = |kind: Kind, subject: &str| Card {
            kind,
            subject: subject.into(),
            machine: None,
            account: None,
            why: String::new(),
        };
        let a = hunger::allowed(None, &Limits::default(), 1, 0);
        let mut r = goldilocks::pass(&[], None, &[], &a, &Limits::default(), 20, 300, 0);
        let held = || vec![card(Kind::Hold, "app/b"), card(Kind::Offer, "app/b")];
        let kinds = |r: &Report| r.cards.iter().map(|c| c.kind).collect::<Vec<_>>();
        r.cards = vec![
            card(Kind::Start, "app/a"),
            card(Kind::Start, "app/c"),
            card(Kind::Stop, "s1"),
        ];
        with_held(&mut r, held());
        assert_eq!(
            kinds(&r),
            [
                Kind::Start,
                Kind::Start,
                Kind::Hold,
                Kind::Offer,
                Kind::Stop
            ]
        );
        r.cards = vec![card(Kind::Start, "app/a")];
        with_held(&mut r, held());
        assert_eq!(kinds(&r), [Kind::Start, Kind::Hold, Kind::Offer]);
    }

    #[test]
    fn a_held_item_is_ready_in_shadow_mode_and_not_with_hold_on() {
        use foremain_workgraph::coupling::SubKind;
        use foremain_workgraph::hold::{Block, Held};
        let g = WorkGraph::parse("schema_version: 1\nprogram: app\nnodes:\n  - {id: b}\n").unwrap();
        let pass = |hold: bool| {
            let held = Held {
                node: "app/b".into(),
                on: "lock:deploy".into(),
                kind: SubKind::Lock,
                waits_on: vec!["app/a".into()],
                expected_h: 2.0,
                remaining_h: 3.0,
                since: 0,
                until: 7200,
                offer_to: None,
                offer_after: None,
            };
            let s = Status {
                program: "app".into(),
                nodes: vec![foremain_workgraph::reconcile::NodeStatus {
                    id: "b".into(),
                    owner: "unassigned".into(),
                    outcome: foremain_workgraph::reconcile::Outcome::OnTrack,
                    ..Default::default()
                }],
                coupling: Some(Block {
                    hold,
                    held: vec![held],
                    ..Block::default()
                }),
                ..Status::default()
            };
            vec![(g.clone(), s)]
        };
        let report = |starts: &[Ready]| {
            let a = hunger::allowed(None, &Limits::default(), 1, 0);
            let mut r = goldilocks::pass(&[], None, &[], &a, &Limits::default(), 20, 300, 0);
            r.cards = starts
                .iter()
                .map(|r| Card {
                    kind: Kind::Start,
                    subject: r.id.clone(),
                    machine: None,
                    account: None,
                    why: String::new(),
                })
                .collect();
            r
        };
        for (hold, left) in [(false, 1), (true, 0)] {
            let run = |r: Option<&[Ready]>| report(r.unwrap());
            let (ready, r) = pass_with_holds(Some(&pass(hold)), None, 60, run);
            assert_eq!(ready.unwrap().len(), left, "hold {hold}");
            let c = r.cards.iter().find(|c| c.kind == Kind::Hold).unwrap();
            assert_eq!(c.why.starts_with("would "), !hold, "{c:?}");
        }
        let (ready, r) = pass_with_holds(None, None, 60, |r| {
            assert!(r.is_none());
            report(&[])
        });
        assert!(ready.is_none() && r.cards.is_empty());
    }

    #[test]
    fn an_item_is_not_held_behind_a_ready_one_that_hunger_does_not_start() {
        use foremain_workgraph::coupling::SubKind;
        use foremain_workgraph::hold::{Block, Held};
        // `a` and `b` are ready on one free lock and `b` is held behind `a`.
        let pass = |grants: &str, hold: bool| {
            let g = WorkGraph::parse(&format!(
                "schema_version: 1\nprogram: app\nrepo: https://github.com/acme/app\ngrants: [{grants}]\nnodes:\n  - {{id: a}}\n  - {{id: b}}\n"
            ))
            .unwrap();
            let node = |id: &str| foremain_workgraph::reconcile::NodeStatus {
                id: id.into(),
                owner: "unassigned".into(),
                outcome: foremain_workgraph::reconcile::Outcome::OnTrack,
                ..Default::default()
            };
            let s = Status {
                program: "app".into(),
                nodes: vec![node("a"), node("b")],
                coupling: Some(Block {
                    hold,
                    held: vec![Held {
                        node: "app/b".into(),
                        on: "lock:deploy".into(),
                        kind: SubKind::Lock,
                        waits_on: vec!["app/a".into()],
                        expected_h: 2.0,
                        remaining_h: 3.0,
                        since: 0,
                        until: 7200,
                        offer_to: None,
                        offer_after: None,
                    }],
                    ..Block::default()
                }),
                ..Status::default()
            };
            vec![(g, s)]
        };
        // A pass that starts every ready item but those it has no room for.
        let cards = |grants: &str, hold: bool, no_room: &[&str]| {
            let a = hunger::allowed(None, &Limits::default(), 1, 0);
            let (_, r) = pass_with_holds(Some(&pass(grants, hold)), None, 60, |ready| {
                let mut r = goldilocks::pass(&[], None, &[], &a, &Limits::default(), 20, 300, 0);
                r.cards = ready
                    .unwrap()
                    .iter()
                    .filter(|x| !no_room.contains(&x.id.as_str()))
                    .map(|x| Card {
                        kind: Kind::Start,
                        subject: x.id.clone(),
                        machine: None,
                        account: None,
                        why: String::new(),
                    })
                    .collect();
                r
            });
            r.cards
                .iter()
                .map(|c| format!("{} {}", c.kind.word(), c.subject))
                .collect::<Vec<_>>()
        };
        // The first starts, so the second waits for it.
        assert_eq!(cards("start", true, &[]), ["start app/a", "hold app/b"]);
        assert_eq!(
            cards("start", false, &[]),
            ["start app/a", "start app/b", "hold app/b"]
        );
        // No machine or account takes the first: the second starts.
        assert_eq!(cards("start", true, &["app/a"]), ["start app/b"]);
        assert_eq!(cards("start", false, &["app/a"]), ["start app/b"]);
        // The program does not grant `start`: its card starts nothing.
        assert_eq!(cards("", true, &[]), ["start app/a", "start app/b"]);
        // Nothing starts at all: nothing is held.
        assert_eq!(
            cards("start", true, &["app/a", "app/b"]),
            Vec::<String>::new()
        );
    }

    #[test]
    fn no_register_is_off_and_says_how_to_set_it() {
        let t = tempfile::tempdir().unwrap();
        assert_eq!(
            entries(&t.path().join("none")).unwrap(),
            Vec::<Entry>::new()
        );
        let a = hunger::allowed(None, &Limits::default(), 1, 0);
        let r = goldilocks::pass(&[], None, &[], &a, &Limits::default(), 20, 300, 0);
        let text = show_lines(None, None, &a, &r, &[], 1, SHOWN, 0).join("\n");
        assert!(
            text.starts_with("hunger  [off]  low  medium  high  max"),
            "{text}"
        );
        assert!(text.contains("foremain hunger set <level>"), "{text}");
        assert!(text.contains("ready work: not known"), "{text}");
        assert!(text.contains("shadow mode"), "{text}");
    }

    #[test]
    fn the_keeper_logs_a_report_only_when_its_proposals_change() {
        let t = tempfile::tempdir().unwrap();
        let log = t.path().join("goldilocks.jsonl");
        assert!(last_report(&log).is_none());
        let a = hunger::allowed(None, &Limits::default(), 0, 0);
        let r = goldilocks::pass(&[], None, &[], &a, &Limits::default(), 20, 300, 5);
        foremain_sys::fsx::append_line(&log, &serde_json::to_string(&r).unwrap(), LOG_CAP).unwrap();
        let back = last_report(&log).unwrap();
        assert!(back.same_cards(&r));
        assert_eq!(back.at, 5);
    }
}
