//! `foremain lane` (design 45.4): lanes and their leases in the fleet
//! store. A lease says which machine may work a lane; taking one goes
//! through the remote, so two machines that take the same lane at once
//! end with one holder: the one that pushed first.

use clap::{Arg, ArgAction, ArgMatches, Command};
use foremain_core::fleet::{self, FleetConfig, Lease, TakeRequest, Taken};
use foremain_core::placement::Kind;

use crate::fleet_cmd::Store;
use crate::fleet_failover::Claim;
use crate::repo::{Ctx, Io};
use crate::say;

/// How many lines of a lane's status log `lane show` prints.
const STATUS_TAIL: usize = 20;

fn lane_arg() -> Arg {
    Arg::new("lane").required(true).value_name("LANE")
}

fn harness_arg() -> Arg {
    Arg::new("harness")
        .long("harness")
        .value_name("HARNESS")
        .default_value("claude-code")
        .value_parser(["claude-code", "codex"])
}

fn no_launch_arg() -> Arg {
    Arg::new("no-launch")
        .long("no-launch")
        .action(ArgAction::SetTrue)
        .help("Prepare the checkout and launcher; open no terminal tab")
}

/// `foremain lane`.
pub fn command() -> Command {
    Command::new("lane")
        .about("Lanes and their leases in the fleet store: which machine may work each lane (design 45.4)")
        .subcommand_required(true)
        .subcommand(
            Command::new("take")
                .about("Take a lane's lease, or renew it; refused while another machine holds it")
                .arg(lane_arg())
                .arg(Arg::new("repo").long("repo").value_name("REPO").help("The lane's repository: a remote URL or owner/name"))
                .arg(Arg::new("branch").long("branch").value_name("BRANCH").action(ArgAction::Append).help("A branch the lane works on (repeatable)"))
                .arg(
                    Arg::new("pr")
                        .long("pr")
                        .value_name("N")
                        .action(ArgAction::Append)
                        .value_parser(clap::value_parser!(u64))
                        .help("A pull request the lane works on (repeatable)"),
                )
                .arg(Arg::new("session").long("session").value_name("ID").help("The session carrying the lane: its session id or tab name")),
        )
        .subcommand(
            Command::new("start")
                .about("Take a lane's lease and start it here; with --place, on the machine with the most headroom (design 48)")
                .arg(lane_arg())
                .arg(Arg::new("repo").long("repo").value_name("REPO").help("The lane's repository: a remote URL or owner/name"))
                .arg(Arg::new("branch").long("branch").value_name("BRANCH").action(ArgAction::Append).help("A branch the lane works on (repeatable)"))
                .arg(Arg::new("place").long("place").action(ArgAction::SetTrue).conflicts_with("on").help("Place it by the rule of design 48: the machine and account with the most measured headroom"))
                .arg(Arg::new("on").long("on").value_name("MACHINE").help("Lease it to this machine, without the rule"))
                .arg(harness_arg())
                .arg(no_launch_arg()),
        )
        .subcommand(
            Command::new("place")
                .about("Where a lane would start now, and why each other machine would not take it; writes nothing")
                .arg(lane_arg())
                .arg(Arg::new("restart").long("restart").action(ArgAction::SetTrue).help("Place it as a restart, held by the deployment's limits alone"))
                .arg(crate::output::json_flag()),
        )
        .subcommand(
            Command::new("restart")
                .about("Start again a lane whose session has ended, on the machine with the most headroom")
                .arg(lane_arg())
                .arg(Arg::new("here").long("here").action(ArgAction::SetTrue).help("Keep it on this machine"))
                .arg(harness_arg())
                .arg(no_launch_arg()),
        )
        .subcommand(
            Command::new("release")
                .about("Give up a lane's lease this machine holds")
                .arg(lane_arg()),
        )
        .subcommand(
            Command::new("fold")
                .about("Mark the lane's rescue branches folded in, so fleet status stops listing them")
                .arg(lane_arg()),
        )
        .subcommand(
            Command::new("show")
                .about("A lane's lease, brief and status log, as of this machine's last sync")
                .arg(lane_arg()),
        )
        .subcommand(
            Command::new("list")
                .about("Every lane's lease: holder, generation and expiry, as of this machine's last sync")
                .arg(crate::output::json_flag()),
        )
}

/// Run `foremain lane <verb>`.
pub fn run(m: &ArgMatches, ctx: &Ctx, io: &mut Io<'_>) -> u8 {
    let (store, config) = match crate::fleet_cmd::store_and_config(ctx) {
        Ok(x) => x,
        Err(e) => {
            say!(io.err, "foremain lane: {e}");
            return 1;
        }
    };
    let ttl = match config.durations() {
        Ok(d) => d.lease_ttl,
        Err(e) => {
            say!(io.err, "foremain lane: {e}");
            return 1;
        }
    };
    let now = ctx.now.unix;
    let Some((verb, sm)) = m.subcommand() else {
        return 2;
    };
    if verb == "list" {
        return list(sm, &store, now, io);
    }
    let lane = sm.get_one::<String>("lane").map_or("", String::as_str);
    if !fleet::lane_name_ok(lane) {
        say!(
            io.err,
            "foremain lane {verb}: {lane:?} cannot name a lane\nwhy: a lane is a directory of the fleet store\nfix: use letters, digits, '-', '_' and '.'"
        );
        return 1;
    }
    let r = match verb {
        "take" => take(sm, &store, lane, now, ttl, io),
        "start" if sm.get_flag("place") || sm.contains_id("on") => {
            placed_start(sm, ctx, &store, &config, lane, How::Start, io)
        }
        "start" => start(sm, ctx, &store, lane, now, ttl, io),
        "restart" => placed_start(sm, ctx, &store, &config, lane, How::Restart, io),
        "place" => show_place(sm, ctx, &store, &config, lane, io),
        "release" => release(&store, lane, io),
        "fold" => fold(&store, lane, io),
        "show" => show(&store, lane, now, io),
        _ => return 2,
    };
    match r {
        Ok(()) => 0,
        Err(e) => {
            say!(io.err, "foremain lane {verb}: {e}");
            1
        }
    }
}

fn request(m: &ArgMatches) -> TakeRequest {
    TakeRequest {
        repo: m.try_get_one::<String>("repo").ok().flatten().cloned(),
        session: m.try_get_one::<String>("session").ok().flatten().cloned(),
        prs: m
            .try_get_many::<u64>("pr")
            .ok()
            .flatten()
            .map_or_else(Vec::new, |v| v.copied().collect()),
        branches: m
            .try_get_many::<String>("branch")
            .ok()
            .flatten()
            .map_or_else(Vec::new, |v| v.cloned().collect()),
    }
}

fn take(
    m: &ArgMatches,
    store: &Store,
    lane: &str,
    now: i64,
    ttl: i64,
    io: &mut Io<'_>,
) -> Result<(), String> {
    let req = request(m);
    store.sync().map_err(|e| unreachable_store(&e))?;
    for b in &req.branches {
        crate::fleet_cmd::branch_name_ok(&store.dir, b)?;
    }
    let existing = store.read_lease(lane)?;
    let (lease, how) = fleet::take(existing.as_ref(), &store.machine, lane, &req, now, ttl)?;
    store.write_lease(&lease)?;
    store.sync().map_err(|e| unreachable_store(&e))?;
    let held = store.read_lease(lane)?;
    if held
        .as_ref()
        .is_none_or(|h| h.owner != store.machine || h.generation != lease.generation)
    {
        let who = held.map_or_else(|| "no machine".to_owned(), |h| h.owner);
        return Err(format!(
            "another machine took lane {lane} first; {who} holds it now\nwhy: two machines took it at once, and the one that pushed first holds it (design 45.4)\nfix: foremain lane show {lane}"
        ));
    }
    let word = match how {
        Taken::New => "taken",
        Taken::Renewed => "renewed",
        Taken::FromExpired => "taken over from an expired lease",
    };
    say!(
        io.out,
        "lane {lane}: {word} by {} (generation {}), expires {}",
        lease.owner,
        lease.generation,
        lease.expires_at
    );
    Ok(())
}

fn start(
    m: &ArgMatches,
    ctx: &Ctx,
    store: &Store,
    lane: &str,
    now: i64,
    ttl: i64,
    io: &mut Io<'_>,
) -> Result<(), String> {
    take(m, store, lane, now, ttl, io)?;
    let lease = store
        .read_lease(lane)?
        .ok_or_else(|| format!("lane {lane} has no lease after the take"))?;
    let sctx = crate::sessions::ctx::Ctx::from_repo(ctx)?;
    // A person may start a generation that started before; only a start
    // under way stops this one.
    let claim = match crate::fleet_failover::claim_start(&sctx, &lease)? {
        Claim::Ours(c) => Some(c),
        Claim::Started => None,
        Claim::Starting => return Err(starting_now(lane, &lease)),
    };
    let harness = m
        .get_one::<String>("harness")
        .map_or("claude-code", String::as_str);
    let s = crate::fleet_failover::start_lane(
        &sctx,
        store,
        &lease,
        harness,
        !m.get_flag("no-launch"),
        None,
    )?;
    if let Some(c) = claim {
        c.started();
    }
    started_lines(&s, io);
    Ok(())
}

/// The refusal while another process starts `lane` here.
fn starting_now(lane: &str, lease: &Lease) -> String {
    format!(
        "lane {lane} (generation {}) is being started here by another process, most likely the keeper\nwhy: a lane generation starts once on a machine (design 48.5)\nfix: foremain lane show {lane}",
        lease.generation
    )
}

fn started_lines(s: &crate::fleet_failover::Started, io: &mut Io<'_>) {
    say!(io.out, "checkout  {}", s.checkout.display());
    if let Some(b) = &s.branch {
        say!(io.out, "branch    {b}");
    }
    if let Some(a) = &s.account {
        say!(io.out, "account   {a}");
    }
    if let Some(id) = &s.session {
        say!(io.out, "session   {id}");
    }
    say!(io.out, "launcher  {}", s.script.display());
    if let Some(e) = &s.no_lease {
        say!(io.err, "warning: no lease on the checkout's folder: {e}");
    }
}

/// Which command places the lane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum How {
    /// `lane start --place` or `--on`: a new lane, or a restart of a lane
    /// this machine holds.
    Start,
    /// `lane restart`: a lane with a lease whose session has ended.
    Restart,
}

/// `lane start --place`, `lane start --on` and `lane restart` (design
/// 48.5): place the lane, write its lease for the target, and start it here
/// when the target is this machine; another target's keeper starts it on
/// its next sync.
fn placed_start(
    m: &ArgMatches,
    ctx: &Ctx,
    store: &Store,
    config: &FleetConfig,
    lane: &str,
    how: How,
    io: &mut Io<'_>,
) -> Result<(), String> {
    let sctx = crate::sessions::ctx::Ctx::from_repo(ctx)?;
    let now = sctx.now;
    let ttl = config.durations()?.lease_ttl;
    let req = request(m);
    store.sync().map_err(|e| unreachable_store(&e))?;
    for b in &req.branches {
        crate::fleet_cmd::branch_name_ok(&store.dir, b)?;
    }
    let existing = store.read_lease(lane)?;
    let kind = match (&existing, how) {
        (None, How::Restart) => {
            return Err(format!(
                "lane {lane} has no lease, so there is nothing to restart\nfix: foremain lane start {lane} --place"
            ));
        }
        (None, How::Start) => Kind::New,
        (Some(_), _) => Kind::Restart,
    };
    if let Some(l) = existing.as_ref().filter(|l| l.owner == store.machine) {
        let cache = crate::sessions::accounts::read(&sctx);
        let rows = crate::sessions::top::local_rows(&sctx, cache.as_ref());
        if crate::fleet_cmd::lane_has_session(l, &rows) {
            return Err(format!(
                "lane {lane} still has a session running here\nwhy: a lane is restarted only after its session has ended (design 48.2)\nfix: foremain lane show {lane}"
            ));
        }
    }
    let mut inputs = crate::place::inputs(&sctx, config, Some(store))?;
    let (target, account, headroom) = if let Some(on) = m.try_get_one::<String>("on").ok().flatten()
    {
        if on != &store.machine && !inputs.machines.iter().any(|f| &f.machine == on) {
            return Err(format!(
                "{on} has no heartbeat in the fleet store\nfix: foremain fleet status lists the machines"
            ));
        }
        (on.clone(), None, None)
    } else {
        if m.try_get_one::<bool>("here").ok().flatten().copied() == Some(true) {
            inputs.machines.retain(|f| f.machine == store.machine);
        }
        let a = crate::place::answer(&inputs, lane, kind, now);
        let Some(to) = a.to.clone() else {
            let mut msg = format!(
                "lane {lane} waits: {}",
                a.waits.as_deref().unwrap_or("no machine is a candidate")
            );
            for s in &a.machines {
                if let Some(w) = &s.why_not {
                    msg.push_str(&format!("\n  {:<20} {w}", s.machine));
                }
            }
            msg.push_str(&format!(
                "\nfix: foremain lane place {lane}; or foremain lane start {lane} --on <machine> to skip the rule"
            ));
            return Err(msg);
        };
        (to, a.account, a.headroom)
    };
    let launch = crate::place::Launch {
        harness: m.get_one::<String>("harness").cloned(),
        no_launch: m.get_flag("no-launch"),
    };
    let placed = crate::place::commit(
        store,
        lane,
        kind,
        &target,
        account.as_deref(),
        headroom,
        &launch,
        &req,
        now,
        ttl,
    )?;
    let posted = crate::place::bus_line(&placed.line);
    say!(io.out, "{posted} (generation {})", placed.lease.generation);
    crate::place::post(&sctx, &posted);
    if target != store.machine {
        say!(
            io.out,
            "{target} starts it on its next fleet sync; foremain lane show {lane} shows where it stands"
        );
        return Ok(());
    }
    start_placed_here(&sctx, store, &placed, &launch, account.as_deref(), io)
}

/// Start a lane placed on this machine, unless the keeper's pass took the
/// start first: it may have seen the placement before this point, and the
/// claim lets one of the two start it (design 48.5).
fn start_placed_here(
    sctx: &crate::sessions::ctx::Ctx,
    store: &Store,
    placed: &crate::place::Placed,
    launch: &crate::place::Launch,
    account: Option<&str>,
    io: &mut Io<'_>,
) -> Result<(), String> {
    let lane = &placed.lease.lane;
    let claim = match crate::fleet_failover::claim_start(sctx, &placed.lease)? {
        Claim::Ours(c) => c,
        Claim::Starting | Claim::Started => {
            say!(
                io.out,
                "the keeper on {} took this start; foremain lane show {lane} shows where it stands",
                store.machine
            );
            return Ok(());
        }
    };
    let s = crate::fleet_failover::start_lane(
        sctx,
        store,
        &placed.lease,
        launch.harness.as_deref().unwrap_or("claude-code"),
        !launch.no_launch,
        account,
    )?;
    claim.started();
    started_lines(&s, io);
    Ok(())
}

/// `lane place`: where the lane would go, and why each other machine would
/// not take it. Writes nothing.
fn show_place(
    m: &ArgMatches,
    ctx: &Ctx,
    store: &Store,
    config: &FleetConfig,
    lane: &str,
    io: &mut Io<'_>,
) -> Result<(), String> {
    let sctx = crate::sessions::ctx::Ctx::from_repo(ctx)?;
    let inputs = crate::place::inputs(&sctx, config, Some(store))?;
    let kind = if m.get_flag("restart") || store.read_lease(lane)?.is_some() {
        Kind::Restart
    } else {
        Kind::New
    };
    let a = crate::place::answer(&inputs, lane, kind, sctx.now);
    let back = crate::status_links::back(&sctx, |i| vec![(lane.to_owned(), i.of_name(lane))]);
    if m.get_flag("json") {
        let doc = serde_json::to_value(&a).map_err(|e| e.to_string())?;
        crate::output::write_json(
            io.out,
            &crate::output::stamped(
                foremain_core::schema::Output::LanePlace,
                &crate::status_links::with_back(doc, back.as_ref()),
            ),
        );
        return Ok(());
    }
    for l in place_lines(&a) {
        say!(io.out, "{l}");
    }
    crate::status_links::say_back(back.as_ref(), io);
    Ok(())
}

/// The text of `lane place`.
fn place_lines(a: &foremain_core::placement::Answer) -> Vec<String> {
    let kind = match a.kind {
        Kind::New => "new lane",
        Kind::Restart => "restart",
    };
    let mut out = vec![match (&a.to, &a.waits) {
        (Some(to), _) => format!(
            "lane {} ({kind}): goes to {to}{}{}",
            a.lane,
            a.account
                .as_deref()
                .map_or_else(String::new, |x| format!(" on account {x}")),
            a.headroom
                .map_or_else(String::new, |h| format!(", headroom {h:.2}"))
        ),
        (None, w) => format!(
            "lane {} ({kind}): waits: {}",
            a.lane,
            w.as_deref().unwrap_or("no machine is a candidate")
        ),
    }];
    for s in &a.machines {
        let head = s
            .headroom
            .map_or_else(|| "-".to_owned(), |h| format!("{h:.2}"));
        let tail = s.why_not.clone().unwrap_or_else(|| {
            s.account
                .as_deref()
                .map_or_else(String::new, |x| format!("account {x}"))
        });
        out.push(format!(
            "  {:<20} headroom {head:>5}  load {:.2}/{:.2}  free {}  pending {}  {tail}",
            s.machine, s.load_per_core, s.high, s.free, s.pending
        ));
    }
    for n in &a.not_started {
        out.push(format!("  not started: {n}"));
    }
    out
}

fn release(store: &Store, lane: &str, io: &mut Io<'_>) -> Result<(), String> {
    release_here(store, lane)?;
    say!(io.out, "lane {lane}: released by {}", store.machine);
    Ok(())
}

/// What a release gave up: enough to take the lane back.
#[derive(Debug)]
pub(crate) struct Released {
    pub lease: Lease,
    held: Option<crate::fleet_return::Held>,
}

/// Give up `lane`'s lease, which this machine must hold, and sync. When
/// the sync fails the lease stays on the remote, so it is put back here
/// too: otherwise this machine would no longer hold a lane whose session
/// it keeps, and the lane would be started again beside it.
pub(crate) fn release_here(store: &Store, lane: &str) -> Result<Released, String> {
    // A return check between the steps below would read the lane as held
    // and find no lease, and stand down from it: the check waits.
    let _lock = store.return_lock()?;
    store.sync().map_err(|e| unreachable_store(&e))?;
    let Some(lease) = store.read_lease(lane)? else {
        return Err(format!("lane {lane} has no lease\nfix: foremain lane list"));
    };
    if lease.owner != store.machine {
        return Err(format!(
            "{} holds lane {lane}, not {}\nwhy: only the holder gives up a lease (design 45.4)\nfix: run foremain lane release {lane} on {}",
            lease.owner, store.machine, lease.owner
        ));
    }
    // Off the record of lanes held here first, then the lease: a lane
    // whose lease is gone is never still on the record.
    let mut held = store.held();
    let was = held.remove(lane);
    if was.is_some() {
        store.set_held(&held)?;
    }
    store.remove_lease(lane)?;
    let released = Released { lease, held: was };
    if let Err(e) = store.sync() {
        put_back(store, &released)?;
        return Err(unreachable_store(&e));
    }
    Ok(released)
}

/// Write a released lease and its record back into the clone.
fn put_back(store: &Store, r: &Released) -> Result<(), String> {
    store.write_lease(&r.lease)?;
    if let Some(h) = &r.held {
        let mut held = store.held();
        held.insert(r.lease.lane.clone(), h.clone());
        store.set_held(&held)?;
    }
    Ok(())
}

/// Take back a lease this machine released a moment ago, unless another
/// machine has taken the lane since.
pub(crate) fn take_back(store: &Store, r: &Released) -> Result<(), String> {
    let lane = &r.lease.lane;
    let _lock = store.return_lock()?;
    store.sync().map_err(|e| unreachable_store(&e))?;
    match store.read_lease(lane)? {
        Some(l) if l.owner == store.machine => return Ok(()),
        Some(l) => return Err(format!("{} took lane {lane} meanwhile", l.owner)),
        None => {}
    }
    put_back(store, r)?;
    store.sync().map_err(|e| unreachable_store(&e))?;
    Ok(())
}

fn fold(store: &Store, lane: &str, io: &mut Io<'_>) -> Result<(), String> {
    store.sync().map_err(|e| unreachable_store(&e))?;
    match store.read_lease(lane)? {
        Some(l) if l.owner == store.machine => {}
        Some(l) => {
            return Err(format!(
                "{} holds lane {lane}\nwhy: the lane's holder folds its rescues in (design 45.6)\nfix: run foremain lane fold {lane} on {}",
                l.owner, l.owner
            ));
        }
        None => return Err(format!("lane {lane} has no lease\nfix: foremain lane list")),
    }
    let n = store.fold(lane)?;
    store.sync().map_err(|e| unreachable_store(&e))?;
    say!(io.out, "lane {lane}: {n} rescue branch(es) marked folded");
    Ok(())
}

fn show(store: &Store, lane: &str, now: i64, io: &mut Io<'_>) -> Result<(), String> {
    let lease = store.read_lease(lane)?;
    match &lease {
        Some(l) => {
            say!(io.out, "lane {lane}");
            say!(
                io.out,
                "  holder      {} (generation {})",
                l.owner,
                l.generation
            );
            say!(
                io.out,
                "  expires     {} ({})",
                l.expires_at,
                expiry_word(l, now)
            );
            if !l.repo.is_empty() {
                say!(io.out, "  repository  {}", l.repo);
            }
            if !l.branches.is_empty() {
                say!(io.out, "  branches    {}", l.branches.join(", "));
            }
            if !l.prs.is_empty() {
                let prs: Vec<String> = l.prs.iter().map(|p| format!("#{p}")).collect();
                say!(io.out, "  pulls       {}", prs.join(", "));
            }
            if let Some(s) = &l.session {
                say!(io.out, "  session     {s}");
            }
            if let Some(f) = &l.moved_from {
                let by = l
                    .move_id
                    .as_deref()
                    .map_or_else(String::new, |m| format!(" by move {m}"));
                say!(io.out, "  moved from  {f}{by}");
            }
        }
        None => say!(io.out, "lane {lane}: no lease"),
    }
    let dir = store.lane_dir(lane);
    if let Ok(brief) = std::fs::read_to_string(dir.join("brief.md")) {
        say!(io.out, "\nbrief ({})", dir.join("brief.md").display());
        say!(io.out, "{}", brief.trim_end());
    }
    if let Ok(status) = std::fs::read_to_string(dir.join("status.md")) {
        let lines: Vec<&str> = status.lines().collect();
        let tail = &lines[lines.len().saturating_sub(STATUS_TAIL)..];
        say!(io.out, "\nstatus, last {} line(s)", tail.len());
        for l in tail {
            say!(io.out, "{l}");
        }
    }
    if lease.is_none() && !dir.is_dir() {
        return Err(format!(
            "no lane {lane} in the fleet store\nfix: foremain lane list"
        ));
    }
    Ok(())
}

/// One lease in `lane list --json`.
#[derive(serde::Serialize)]
struct Listed<'a> {
    #[serde(flatten)]
    lease: &'a Lease,
    expired: bool,
}

fn list(m: &ArgMatches, store: &Store, now: i64, io: &mut Io<'_>) -> u8 {
    let leases = store.leases();
    if m.get_flag("json") {
        let lanes: Vec<Listed<'_>> = leases
            .iter()
            .map(|l| Listed {
                lease: l,
                expired: l.expired(now),
            })
            .collect();
        crate::output::write_json(
            io.out,
            &crate::output::stamped(
                foremain_core::schema::Output::LaneList,
                &serde_json::json!({ "lanes": lanes }),
            ),
        );
        return 0;
    }
    if leases.is_empty() {
        say!(io.out, "no lane has a lease");
    }
    for l in &leases {
        say!(
            io.out,
            "{:<24} {:<16} generation {:<3} {}",
            l.lane,
            l.owner,
            l.generation,
            expiry_word(l, now)
        );
    }
    0
}

fn expiry_word(l: &Lease, now: i64) -> String {
    let at = l.expires();
    if at == i64::MIN {
        return "expiry unreadable, counted as expired".to_owned();
    }
    if l.expired(now) {
        format!("expired {} ago", foremain_core::session_view::ago(now, at))
    } else {
        format!("expires in {}", foremain_core::session_view::ago(at, now))
    }
}

fn unreachable_store(e: &str) -> String {
    format!(
        "{e}\nwhy: a lease is taken and given up through the fleet store's remote, so every machine sees one holder\nfix: run foremain fleet sync to see why the store does not sync, then try again"
    )
}
