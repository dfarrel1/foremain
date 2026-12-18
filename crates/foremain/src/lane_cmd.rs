//! `foremain lane` (design 45.4): lanes and their leases in the fleet
//! store. A lease says which machine may work a lane; taking one goes
//! through the remote, so two machines that take the same lane at once
//! end with one holder: the one that pushed first.

use clap::{Arg, ArgAction, ArgMatches, Command};
use foremain_core::fleet::{self, Lease, TakeRequest, Taken};

use crate::fleet_cmd::Store;
use crate::repo::{Ctx, Io};
use crate::say;

/// How many lines of a lane's status log `lane show` prints.
const STATUS_TAIL: usize = 20;

fn lane_arg() -> Arg {
    Arg::new("lane").required(true).value_name("LANE")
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
                .about("Take a lane's lease and start it here: its checkout on its branch, and a session with its brief")
                .arg(lane_arg())
                .arg(
                    Arg::new("harness")
                        .long("harness")
                        .value_name("HARNESS")
                        .default_value("claude-code")
                        .value_parser(["claude-code", "codex"]),
                )
                .arg(Arg::new("no-launch").long("no-launch").action(ArgAction::SetTrue).help("Prepare the checkout and launcher; open no terminal tab")),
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
        "start" => start(sm, ctx, &store, lane, now, ttl, io),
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

fn take(
    m: &ArgMatches,
    store: &Store,
    lane: &str,
    now: i64,
    ttl: i64,
    io: &mut Io<'_>,
) -> Result<(), String> {
    let req = TakeRequest {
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
    };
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
    let harness = m
        .get_one::<String>("harness")
        .map_or("claude-code", String::as_str);
    let s =
        crate::fleet_failover::start_lane(&sctx, store, &lease, harness, !m.get_flag("no-launch"))?;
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
    Ok(())
}

fn release(store: &Store, lane: &str, io: &mut Io<'_>) -> Result<(), String> {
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
    if held.remove(lane).is_some() {
        store.set_held(&held)?;
    }
    store.remove_lease(lane)?;
    store.sync().map_err(|e| unreachable_store(&e))?;
    say!(io.out, "lane {lane}: released by {}", store.machine);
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
