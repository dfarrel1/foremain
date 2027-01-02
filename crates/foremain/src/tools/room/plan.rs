//! `room plan` (design 53.6): the planned free room of this machine's disk
//! and memory for the next 24 hours, in shadow mode: it reads, plans,
//! judges and logs, and starts, delays and ends nothing.
//!
//! The curve, its crossing, other use and the deviation check are the pure
//! functions of `foremain_workgraph::resources`; here they are given what
//! this machine reads. The disk is the file system of the home folder, with
//! the leases on it (52); the nodes are those of the graphs in `dag.graphs`
//! that a lease on it serves, drawn from the forecast of their graph's
//! state.
//!
//! Below foremAIn's state folder, in `room/`: `readings.jsonl`, a reading
//! a minute at most, of which a day is read; `plan.jsonl`, each curve and
//! deviation when it differs from the last; `plan.lock`, held by the one
//! pass that runs; and `plan-at`, when the keeper last started one.

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt, OpenOptionsExt as _};
use std::path::Path;
use std::time::{Duration, Instant};

use clap::{Arg, ArgAction, ArgMatches, Command};
use foremain_core::room::{GIB, Lease, Phase, Until};
use foremain_workgraph::resources::learn::{Priors, learn};
use foremain_workgraph::resources::measured::{By, Measure, Measured, other_use};
use foremain_workgraph::resources::nodes::Planned;
use foremain_workgraph::resources::resource::Kind;
use foremain_workgraph::resources::watch::{Look, Off, Rule, Sample, Watch};
use foremain_workgraph::resources::{self as plan, Curve, Grid, Hold, Machine, Reading};
use serde::{Deserialize, Serialize};

use crate::tools::common::refuse_to;

/// A reading is taken once a minute at most.
pub(super) const EVERY_SECS: i64 = 60;
/// A folder is walked at most this often; its figure is carried between.
const WALK_SECS: i64 = 600;
/// Readings older than this are not read.
const DAY_SECS: i64 = 24 * 3600;
/// Crossings this close to each other are the same one.
const SAME_SECS: i64 = 15 * 60;
/// A curve in force is made again after this long, whatever happens.
const CURVE_SECS: i64 = 3600;
/// `readings.jsonl` is kept near this size.
const READINGS_CAP: u64 = 2 * 1024 * 1024;
/// `plan.jsonl` is kept near this size: a week of curves an hour apart.
const PLAN_CAP: u64 = 8 * 1024 * 1024;
/// The resources planned here. The processor only orders candidates, and
/// its floor comes with placement (53.2).
const PLANNED: [Kind; 2] = [Kind::Disk, Kind::Memory];

#[allow(clippy::cast_precision_loss)]
fn gib(bytes: u64) -> f64 {
    bytes as f64 / GIB as f64
}

/// What one lease's folder held, and when it was walked.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
struct Walked {
    /// GiB; `None` when it could not be read.
    gib: Option<f64>,
    at: i64,
}

/// One reading of this machine.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Read {
    at: i64,
    /// Free on the disk of the home folder, GiB.
    disk: Option<f64>,
    /// Memory a new process can have, GiB.
    memory: Option<f64>,
    /// By lease.
    #[serde(default)]
    leases: BTreeMap<String, Walked>,
}

impl Read {
    fn free(&self, r: Kind) -> Option<f64> {
        match r {
            Kind::Disk => self.disk,
            Kind::Memory => self.memory,
            _ => None,
        }
    }
}

/// One line of `plan.jsonl`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "what", rename_all = "snake_case")]
enum Logged {
    /// A curve put in force.
    Curve {
        at: i64,
        resource: Kind,
        curve: Curve,
    },
    /// A deviation raised, and the crossing of the curve made anew.
    Deviation {
        at: i64,
        resource: Kind,
        off: Off,
        /// The new curve's crossing on its 10th percentile; `None` when it
        /// has none, and the deviation ends there.
        early: Option<i64>,
    },
}

pub fn command() -> Command {
    Command::new("plan")
        .about("This machine's planned free disk and memory for 24 hours and when they reach the floor; plans and logs only, in shadow mode")
        .arg(
            Arg::new("machine")
                .long("machine")
                .value_name("NAME")
                .help("Add the leases and nodes with planned and measured use side by side, and other use with its rate"),
        )
        .arg(
            Arg::new("record")
                .long("record")
                .action(ArgAction::SetTrue)
                .help("Keep the reading and log curves and deviations (the keeper's pass)"),
        )
        .arg(crate::output::json_flag().help("Print the curves"))
}

/// What a pass knows of one resource.
struct Plan {
    resource: Kind,
    curve: Curve,
    /// What the curve in force says of the newest reading.
    look: Look,
    /// The curve in force was made again.
    new: bool,
    /// Free now.
    free: Option<f64>,
    holds: Vec<Hold>,
    planned: Planned,
    other: plan::Other,
}

#[allow(clippy::too_many_lines)]
pub fn run(m: &ArgMatches, ctx: &crate::repo::Ctx, io: &mut crate::repo::Io<'_>) -> u8 {
    let refuse = |io: &mut crate::repo::Io<'_>, what: &str, why: &str, fix: &str| {
        refuse_to(io.err, "room plan", what, why, fix)
    };
    let machine = ctx.host.clone();
    if let Some(n) = m.get_one::<String>("machine").filter(|n| **n != machine) {
        return refuse(
            io,
            &format!("{n} is not planned here"),
            "a machine's room is read on that machine, and the heartbeat does not carry it yet",
            &format!("run foremain room plan on {n}"),
        );
    }
    let state = match ctx.vars.paths().state() {
        Ok(s) => s,
        Err(e) => {
            return refuse(
                io,
                "no state folder",
                &e.to_string(),
                "set XDG_STATE_HOME or HOME",
            );
        }
    };
    let Some(home) = ctx.vars.paths().home().map(Path::to_path_buf) else {
        return refuse(io, "no disk to plan", "HOME is not set", "set HOME");
    };
    let room = state.join("room");
    let record = m.get_flag("record");
    let _held = if record {
        match try_lock(&room) {
            Ok(Some(h)) => Some(h),
            Ok(None) => {
                crate::say!(io.out, "room plan: a pass runs already");
                return 0;
            }
            Err(e) => {
                return refuse(
                    io,
                    "cannot keep the reading",
                    &e,
                    "see that the state folder can be written",
                );
            }
        }
    } else {
        None
    };
    let now = foremain_sys::clock::unix_secs();
    let mut reads = read_readings(&room, now);
    if record
        && reads
            .last()
            .is_some_and(|r| (0..EVERY_SECS).contains(&(now - r.at)))
    {
        crate::say!(io.out, "room plan: read less than a minute ago");
        return 0;
    }
    let device = fs::metadata(&home).map(|meta| MetadataExt::dev(&meta)).ok();
    let (leases, _) = super::leases(&super::leases_in(&state));
    let leases: Vec<Lease> = leases
        .into_iter()
        .filter(|l| Some(l.device) == device)
        .collect();
    let read = take_reading(&home, &leases, reads.last(), now);
    if record {
        let line = serde_json::to_string(&read).unwrap_or_default();
        if let Err(e) =
            foremain_sys::fsx::append_line(&room.join("readings.jsonl"), &line, READINGS_CAP)
        {
            crate::say!(
                io.err,
                "room plan: {}: {e}",
                room.join("readings.jsonl").display()
            );
        }
    }
    reads.push(read);
    let floor = match super::take::floor_of(ctx.user_config()) {
        Ok(f) => gib(f),
        Err(e) => {
            return refuse(
                io,
                "no floor for the disk",
                &e,
                "mend section fleet of the user config",
            );
        }
    };
    let mem_floor = gib(crate::peripheral::resources::read(now).mem_total) / 10.0;
    let logged = read_log(&room);
    let mut problems = Vec::new();
    let graphs = graphs(ctx, &state, &leases, now, &mut problems);
    let plans: Vec<Plan> = PLANNED
        .iter()
        .map(|&r| {
            let floor = if r == Kind::Disk { floor } else { mem_floor };
            one(r, &machine, floor, &leases, &reads, &graphs, &logged, now)
        })
        .collect();
    if record {
        for p in &plans {
            for l in log_lines(p, now) {
                let line = serde_json::to_string(&l).unwrap_or_default();
                if let Err(e) =
                    foremain_sys::fsx::append_line(&room.join("plan.jsonl"), &line, PLAN_CAP)
                {
                    crate::say!(
                        io.err,
                        "room plan: {}: {e}",
                        room.join("plan.jsonl").display()
                    );
                }
            }
        }
    }
    for p in &problems {
        crate::say!(io.err, "room plan: {p}");
    }
    if m.get_flag("json") {
        let curves: Vec<&Curve> = plans.iter().map(|p| &p.curve).collect();
        // On one line: 289 points a curve.
        let out = serde_json::json!({
            "schema_version": 1,
            "machine": machine,
            "curves": curves,
        });
        crate::say!(
            io.out,
            "{}",
            serde_json::to_string(&out).unwrap_or_default()
        );
        return 0;
    }
    let mut plans = plans;
    // The nearest crossing first.
    plans.sort_by_key(|p| p.curve.crossing.early.unwrap_or(i64::MAX));
    for p in &plans {
        crate::say!(io.out, "{}", line(&machine, p, now));
        if m.get_one::<String>("machine").is_some() {
            for d in detail(p) {
                crate::say!(io.out, "  {d}");
            }
        }
    }
    0
}

/// The one pass that may run, or `None` when another holds it.
fn try_lock(room: &Path) -> Result<Option<fs::File>, String> {
    let p = room.join("plan.lock");
    let err = |e: std::io::Error| format!("{}: {e}", p.display());
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(room)
        .map_err(err)?;
    let f = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(&p)
        .map_err(err)?;
    match f.try_lock() {
        Ok(()) => Ok(Some(f)),
        Err(fs::TryLockError::WouldBlock) => Ok(None),
        Err(fs::TryLockError::Error(e)) => Err(err(e)),
    }
}

/// The readings of the last day, oldest first; a line that cannot be read
/// is left out.
fn read_readings(room: &Path, now: i64) -> Vec<Read> {
    let text = fs::read_to_string(room.join("readings.jsonl")).unwrap_or_default();
    let mut reads: Vec<Read> = text
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .filter(|r: &Read| r.at > now - DAY_SECS && r.at <= now + EVERY_SECS)
        .collect();
    reads.sort_by_key(|r| r.at);
    reads
}

/// The lines of `plan.jsonl` that can be read, oldest first.
fn read_log(room: &Path) -> Vec<Logged> {
    let text = fs::read_to_string(room.join("plan.jsonl")).unwrap_or_default();
    text.lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}

/// This machine now: free disk and memory, and each lease's folder, walked
/// again once its last figure is older than [`WALK_SECS`].
fn take_reading(home: &Path, leases: &[Lease], last: Option<&Read>, now: i64) -> Read {
    let walked = leases
        .iter()
        .map(|l| {
            let before = last
                .and_then(|r| r.leases.get(&l.id))
                .filter(|w| now - w.at < WALK_SECS);
            let w = before.copied().unwrap_or_else(|| {
                let until = Instant::now() + Duration::from_secs(super::disk::MEASURE_SECS);
                let used = super::disk::size(Path::new(&l.path), l.device, until);
                Walked {
                    gib: match used {
                        foremain_core::resource::Use::Known(b) => Some(gib(b)),
                        _ => None,
                    },
                    at: now,
                }
            });
            (l.id.clone(), w)
        })
        .collect();
    let r = crate::peripheral::resources::read(now);
    Read {
        at: now,
        disk: crate::tools::common::free_bytes(home).map(gib),
        memory: (r.mem_total > 0).then(|| gib(r.mem_available)),
        leases: walked,
    }
}

/// A graph of `dag.graphs` with its draws.
struct Drawn {
    graph: foremain_workgraph::WorkGraph,
    done: BTreeMap<String, i64>,
    spans: BTreeMap<String, Vec<foremain_workgraph::forecast::Span>>,
    /// Its nodes that a lease here serves, on this machine.
    on: BTreeMap<String, String>,
    /// What its kinds take, as the file states: no measured run is kept
    /// yet to learn from.
    priors: Priors,
}

/// The graphs of `dag.graphs` with a node that a lease here serves.
fn graphs(
    ctx: &crate::repo::Ctx,
    state: &Path,
    leases: &[Lease],
    now: i64,
    problems: &mut Vec<String>,
) -> Vec<Drawn> {
    let cfg = match ctx
        .user_config()
        .or_default()
        .parse_section::<crate::dag::Config>("dag")
    {
        Ok(c) => c.unwrap_or_default(),
        Err(e) => {
            problems.push(format!("dag: {e}; no node is counted"));
            return Vec::new();
        }
    };
    let mut out = Vec::new();
    for f in &cfg.graphs {
        let g = match crate::dag::load_graph(Path::new(f)) {
            Ok(l) => l.graph,
            Err(p) => {
                problems.push(format!("{f}: {}", p.join("; ")));
                continue;
            }
        };
        let on: BTreeMap<String, String> = g
            .nodes
            .iter()
            .filter(|n| {
                leases
                    .iter()
                    .any(|l| l.node.as_deref() == Some(&g.full_id(&n.id)))
            })
            .map(|n| (n.id.clone(), ctx.host.clone()))
            .collect();
        if on.is_empty() {
            continue;
        }
        let file = crate::dag::state_dir(state, &g.program).join("state.json");
        let st: foremain_workgraph::reconcile::State = match fs::read_to_string(&file) {
            Ok(t) => match serde_json::from_str(&t) {
                Ok(s) => s,
                Err(e) => {
                    problems.push(format!("{}: {e}", file.display()));
                    continue;
                }
            },
            Err(_) => foremain_workgraph::reconcile::State::default(),
        };
        let (done, spans) = foremain_workgraph::reconcile::draws(&g, &st, now);
        let priors = learn(&g, &[], &BTreeMap::new(), now);
        out.push(Drawn {
            graph: g,
            done,
            spans,
            on,
            priors,
        });
    }
    out
}

/// One lease as the curve takes it: what its folder holds, what it may
/// still take, and when it ends, when that is known.
fn hold(l: &Lease, w: Option<&Walked>, machine: &str) -> Hold {
    let used = w.and_then(|w| w.gib).unwrap_or(0.0);
    #[allow(clippy::cast_precision_loss)]
    let promised = l.gib as f64;
    Hold {
        id: l.id.clone(),
        on: machine.to_owned(),
        node: l.node.clone(),
        used,
        still: if l.phase == Phase::Ending {
            0.0
        } else {
            (promised - used).max(0.0)
        },
        ends: match l.until {
            Until::Days { days } => Some(l.taken_at.saturating_add(i64::from(days) * 86_400)),
            _ => None,
        },
    }
}

/// The readings of one resource, with what each lease held.
fn readings(reads: &[Read], r: Kind) -> Vec<Reading> {
    reads
        .iter()
        .filter_map(|x| {
            Some(Reading {
                at: x.at,
                free: x.free(r)?,
                used: if r == Kind::Disk {
                    x.leases.iter().map(|(id, w)| (id.clone(), w.gib)).collect()
                } else {
                    BTreeMap::new()
                },
            })
        })
        .collect()
}

/// What each lease was measured to hold, for its node.
fn measures(leases: &[Lease], reads: &[Read]) -> Measured {
    let mut all = Vec::new();
    for l in leases {
        let mut seen = None;
        for w in reads.iter().filter_map(|x| x.leases.get(&l.id)) {
            if seen == Some(w.at) {
                continue;
            }
            seen = Some(w.at);
            all.push(Measure {
                of: l.id.clone(),
                by: By::Lease,
                node: l.node.clone(),
                resource: Kind::Disk,
                amount: w.gib,
                at: w.at,
                after_end: None,
            });
        }
    }
    Measured::new(&all)
}

#[allow(clippy::too_many_arguments)]
fn one(
    r: Kind,
    machine: &str,
    floor: f64,
    leases: &[Lease],
    reads: &[Read],
    graphs: &[Drawn],
    logged: &[Logged],
    now: i64,
) -> Plan {
    let readings = readings(reads, r);
    let other = other_use(&readings);
    let newest = reads.last();
    let free = newest.and_then(|x| x.free(r));
    let m = Machine {
        name: machine.to_owned(),
        free: free.unwrap_or(0.0),
        floor,
        other,
    };
    let holds: Vec<Hold> = if r == Kind::Disk {
        leases
            .iter()
            .map(|l| hold(l, newest.and_then(|x| x.leases.get(&l.id)), machine))
            .collect()
    } else {
        Vec::new()
    };
    let measured = if r == Kind::Disk {
        measures(leases, reads)
    } else {
        Measured::default()
    };
    let mut planned = Planned::default();
    for d in graphs {
        planned.add(
            &d.graph, r, &d.on, &d.spans, &d.done, &d.priors, &measured, now,
        );
    }
    let fresh = plan::curve(
        &m,
        &planned.work,
        &holds,
        &planned.spans,
        now,
        Grid::default(),
    );
    let in_force = logged.iter().rev().find_map(|l| match l {
        Logged::Curve {
            resource, curve, ..
        } if *resource == r => Some(curve),
        _ => None,
    });
    let samples: Vec<Sample> = readings.iter().map(Sample::from).collect();
    let (look, new) = judge(in_force, &fresh, &samples, now, &Rule::of(r));
    Plan {
        resource: r,
        curve: if new {
            fresh
        } else {
            in_force.cloned().unwrap_or(fresh)
        },
        look,
        new,
        free,
        holds,
        planned,
        other,
    }
}

/// What the curve in force says of the readings since it was made, the
/// newest last, and whether a new curve takes its place: when there is
/// none, it is older than [`CURVE_SECS`], the new one crosses, gives back
/// or leaves out otherwise, or a deviation is raised (53.4).
fn judge(
    in_force: Option<&Curve>,
    fresh: &Curve,
    samples: &[Sample],
    now: i64,
    rule: &Rule,
) -> (Look, bool) {
    let Some(c) = in_force.filter(|c| c.points.first().is_some_and(|p| now - p.at < CURVE_SECS))
    else {
        return (Look::Blind, true);
    };
    let made = c.points.first().map_or(now, |p| p.at);
    let since: Vec<Sample> = samples.iter().copied().filter(|s| s.at >= made).collect();
    let mut w = Watch::default();
    let mut look = Look::Blind;
    for i in 0..since.len() {
        look = w.look(c, &since[..=i], since[i].at, rule);
    }
    // A curve starts at its pass, so the time of a crossing moves on by
    // the minute; one within a quarter of an hour is the same crossing.
    let near = |a: Option<i64>, b: Option<i64>| match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => (a - b).abs() <= SAME_SECS,
        _ => false,
    };
    let differs = !near(c.crossing.early, fresh.crossing.early)
        || !near(c.crossing.likely, fresh.crossing.likely)
        || c.not_counted != fresh.not_counted
        || c.floor.to_bits() != fresh.floor.to_bits()
        || c.returns
            .iter()
            .map(|x| &x.id)
            .ne(fresh.returns.iter().map(|x| &x.id));
    (look, differs || matches!(look, Look::Raised(_)))
}

/// What a pass logs of one resource.
fn log_lines(p: &Plan, now: i64) -> Vec<Logged> {
    let mut out = Vec::new();
    if let Look::Raised(off) = p.look {
        out.push(Logged::Deviation {
            at: now,
            resource: p.resource,
            off,
            early: p.curve.crossing.early,
        });
    }
    if p.new {
        out.push(Logged::Curve {
            at: now,
            resource: p.resource,
            curve: p.curve.clone(),
        });
    }
    out
}

fn word(r: Kind) -> &'static str {
    match r {
        Kind::Disk => "disk",
        Kind::Memory => "memory",
        Kind::Processor => "processor",
        Kind::Account => "account",
    }
}

/// `3 h 10 min`, `25 min`.
fn span(secs: i64) -> String {
    let m = (secs.max(0) + 59) / 60;
    match (m / 60, m % 60) {
        (0, m) => format!("{m} min"),
        (h, m) => format!("{h} h {m:02} min"),
    }
}

/// The machine's line (53.6).
#[allow(clippy::many_single_char_names)]
fn line(machine: &str, p: &Plan, now: i64) -> String {
    let what = word(p.resource);
    let Some(free) = p.free else {
        return format!("{machine}  {what} not measured: its free room cannot be read");
    };
    let c = &p.curve;
    let mut s = format!("{machine}  {what} {free:.0} GiB free, ");
    s.push_str(&match (c.crossing.likely, c.crossing.early) {
        (_, None) => "no crossing in 24 h".to_owned(),
        (Some(l), Some(e)) => format!(
            "at the floor ({:.0}) in {}, as early as {}",
            c.floor,
            span(l - now),
            span(e - now)
        ),
        (None, Some(e)) => format!(
            "at the floor ({:.0}) as early as {}",
            c.floor,
            span(e - now)
        ),
    });
    if let Some(back) = c.returns.first() {
        s.push_str(&format!(
            "; in {} {} returns {:.0} GiB",
            span(back.at - now),
            if c.not_counted.contains(&back.id) || p.holds.iter().any(|h| h.id == back.id) {
                format!("the end of {}", back.id)
            } else {
                format!("the cleanup of {}", back.id)
            },
            back.amount
        ));
    }
    match c.not_counted.len() {
        0 => {}
        1 => s.push_str("; 1 node not counted"),
        n => s.push_str(&format!("; {n} nodes not counted")),
    }
    if let Look::Raised(_) | Look::Still = p.look {
        s.push_str("; off its plan");
    }
    s
}

/// The leases and nodes of one resource, planned and measured, and other
/// use (`--machine`).
fn detail(p: &Plan) -> Vec<String> {
    let mut out = Vec::new();
    for h in &p.holds {
        out.push(format!(
            "lease {}: holds {:.1} GiB, may take {:.1} more{}",
            h.id,
            h.used,
            h.still,
            h.node
                .as_ref()
                .map_or_else(String::new, |n| format!(", for {n}"))
        ));
    }
    for w in &p.planned.work {
        let peak = w.shape.as_ref().map_or_else(
            || "no plan".to_owned(),
            |s| format!("planned peak {:.1} GiB", plan_peak(s)),
        );
        let held = w.used.map_or_else(
            || "not measured".to_owned(),
            |u| format!("holds {u:.1} GiB"),
        );
        out.push(format!("node {}: {peak}, {held}", w.id));
    }
    if p.other.per_hour > 0.0 {
        #[allow(clippy::cast_possible_truncation)]
        let lasted = p.other.lasted as i64;
        out.push(format!(
            "other use: {:.1} GiB an hour for {}",
            p.other.per_hour,
            span(lasted)
        ));
    } else {
        out.push("other use: none".to_owned());
    }
    out
}

fn plan_peak(s: &plan::Shape) -> f64 {
    match &s.peak {
        plan::Size::Fixed(x) => *x,
        plan::Size::Fitted(f) => f.quantile(0.5),
    }
}

/// How often the keeper starts a pass.
const PASS_SECS: i64 = EVERY_SECS;

/// One keeper tick: with `room.plan` on, a pass runs as its own process a
/// minute apart, since walking the leased folders may take seconds.
pub fn keeper_pass(
    ctx: &crate::sessions::ctx::Ctx,
    start: impl FnOnce(&Path) -> std::io::Result<u32>,
) -> Option<String> {
    match super::config(ctx.user_config()) {
        Err(e) => return Some(format!("room: {e}; nothing is planned")),
        Ok(c) if !c.plan => return None,
        Ok(_) => {}
    }
    let mark = ctx.state.join("room/plan-at");
    let last = fs::read_to_string(&mark)
        .ok()
        .and_then(|t| t.trim().parse::<i64>().ok());
    if last.is_some_and(|l| (0..PASS_SECS).contains(&(ctx.now - l))) {
        return None;
    }
    let started = crate::hook::state::write_private(&mark, ctx.now.to_string().as_bytes())
        .and_then(|()| start(&ctx.state.join("room/plan.log")));
    // A pass a minute is not worth a line each in the keeper's log.
    started
        .err()
        .map(|e| format!("room: the plan did not start: {e}"))
}

/// Start `room plan --record` with its output in `log`.
pub fn start(log: &Path) -> std::io::Result<u32> {
    let file = crate::hook::state::open_log(log)?;
    let mut child = std::process::Command::new(std::env::current_exe()?)
        .args(["room", "plan", "--record"])
        .stdin(std::process::Stdio::null())
        .stdout(file.try_clone()?)
        .stderr(file)
        .spawn()?;
    let pid = child.id();
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(pid)
}

#[cfg(test)]
mod tests;
