//! Fleet failover (design 45.5): proposing the move of a severed
//! machine's lanes, approving and applying it, and starting moved lanes on
//! the machines that now hold them.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use foremain_core::fleet::{self, FleetConfig, Lease, Liveness, MachineFile, Move, MoveState};
use foremain_core::session_view::Row;

use crate::fleet_cmd::Store;
use crate::sessions::limits::{self, Panes};

/// How many status lines a plan carries per lane.
const PLAN_TAIL: usize = 5;

/// How long one git command for a lane's checkout may run.
const GIT_TIMEOUT: Duration = Duration::from_secs(300);

/// The answer that approves a move's ask.
pub const APPROVE: &str = "approve";

fn id_ok(id: &str) -> bool {
    fleet::lane_name_ok(id)
}

impl Store {
    fn move_path(&self, id: &str) -> PathBuf {
        self.dir.join("moves").join(format!("{id}.yaml"))
    }

    /// A move in this clone.
    pub fn read_move(&self, id: &str) -> Result<Move, String> {
        if !id_ok(id) {
            return Err(format!(
                "{id:?} is not a move id\nfix: foremain fleet status lists the moves"
            ));
        }
        let path = self.move_path(id);
        let text = std::fs::read_to_string(&path).map_err(|e| {
            format!("no move {id}: {e}\nfix: foremain fleet sync, then foremain fleet status lists the moves")
        })?;
        serde_norway::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Write a move into the clone (the next sync pushes it).
    pub fn write_move(&self, m: &Move) -> Result<(), String> {
        let path = self.move_path(&m.id);
        let text = serde_norway::to_string(m).map_err(|e| e.to_string())?;
        foremain_sys::fsx::ensure_private_dir(&self.dir.join("moves"))
            .map_err(|e| e.to_string())?;
        foremain_sys::fsx::write_atomic(
            &path,
            text.as_bytes(),
            foremain_sys::fsx::Mode::Private,
            foremain_sys::fsx::Durability::Atomic,
        )
        .map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Every move in this clone, oldest id first; a file that does not
    /// parse is skipped.
    pub fn moves(&self) -> Vec<Move> {
        let Ok(rd) = std::fs::read_dir(self.dir.join("moves")) else {
            return Vec::new();
        };
        let mut out: Vec<Move> = rd
            .flatten()
            .filter_map(|e| std::fs::read_to_string(e.path()).ok())
            .filter_map(|t| serde_norway::from_str::<Move>(&t).ok())
            .collect();
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out
    }

    /// The last `n` lines of a lane's status log.
    pub fn status_tail(&self, lane: &str, n: usize) -> Vec<String> {
        let Ok(t) = std::fs::read_to_string(self.lane_dir(lane).join("status.md")) else {
            return Vec::new();
        };
        let lines: Vec<String> = t
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(str::to_owned)
            .collect();
        lines[lines.len().saturating_sub(n)..].to_vec()
    }
}

/// The plan for `machine` from this clone (design 45.5). Refused when the
/// machine is this one, has no heartbeat, or is not severed.
pub fn propose(
    ctx: &crate::sessions::ctx::Ctx,
    store: &Store,
    config: &FleetConfig,
    machine: &str,
) -> Result<Move, String> {
    let now = ctx.now;
    let d = config.durations()?;
    if machine == store.machine {
        return Err(format!(
            "{machine} is this machine\nwhy: a failover plan moves a severed machine's lanes to the others (design 45.5)\nfix: run it on another machine of the fleet"
        ));
    }
    let files = store.machines();
    let Some(severed) = files.iter().find(|f| f.machine == machine) else {
        return Err(format!(
            "{machine} has no heartbeat in the fleet store\nfix: foremain fleet status lists the machines"
        ));
    };
    if let Liveness::Live(age) = fleet::liveness(severed.at, now, d.severed_after) {
        return Err(format!(
            "{machine} is live: heard {} ago\nwhy: only a severed machine's lanes move (heartbeat older than fleet.severed_after)\nfix: foremain fleet status",
            foremain_core::session_view::ago(now, now - age)
        ));
    }
    let inputs = crate::place::inputs(ctx, config, Some(store))?;
    let live: Vec<MachineFile> = inputs
        .machines
        .iter()
        .filter(|f| f.machine != machine)
        .filter(|f| {
            matches!(
                fleet::liveness(f.at, now, d.severed_after),
                Liveness::Live(_)
            )
        })
        .cloned()
        .collect();
    let leases = store.leases();
    if !leases.iter().any(|l| l.owner == machine) {
        return Err(format!(
            "{machine} holds no lane's lease: there is nothing to move\nfix: foremain lane list"
        ));
    }
    let tails: BTreeMap<String, Vec<String>> = leases
        .iter()
        .filter(|l| l.owner == machine)
        .map(|l| (l.lane.clone(), store.status_tail(&l.lane, PLAN_TAIL)))
        .collect();
    let mut m = fleet::plan(
        severed,
        &leases,
        &live,
        &inputs.register,
        &inputs.rules,
        &tails,
        &store.machine,
        now,
    );
    for ml in &mut m.lanes {
        let brief =
            std::fs::read_to_string(store.lane_dir(&ml.lane).join("brief.md")).unwrap_or_default();
        brief.trim_end().clone_into(&mut ml.brief);
        ml.branches_on_remote = remote_branches(store, &ml.repo).map(|heads| {
            ml.branches
                .iter()
                .filter(|b| heads.contains(*b))
                .cloned()
                .collect()
        });
    }
    Ok(m)
}

/// The branch names the repository's remote has, read with `git ls-remote`;
/// `None` when the repository names no remote or it cannot be read.
fn remote_branches(store: &Store, repo: &str) -> Option<Vec<String>> {
    let repo = repo.trim();
    if repo.is_empty() || !(repo.contains(':') || repo.starts_with('/')) {
        return None;
    }
    let out = crate::tools::common::git_t(
        &store.dir,
        &["ls-remote", "--heads", "--", repo],
        Duration::from_secs(30),
    )
    .ok()?;
    Some(
        out.lines()
            .filter_map(|l| {
                l.split_whitespace()
                    .nth(1)?
                    .strip_prefix("refs/heads/")
                    .map(str::to_owned)
            })
            .collect(),
    )
}

/// The lines that describe a move.
pub fn describe(m: &Move) -> Vec<String> {
    let mut out = vec![format!(
        "move {}: {} lane(s) of {} (last heard {}), {}",
        m.id,
        m.lanes.len(),
        m.machine,
        m.last_heard,
        match m.state {
            MoveState::Proposed => "proposed".to_owned(),
            MoveState::Applied => format!(
                "applied {} by {}{}",
                m.applied_at.as_deref().unwrap_or("?"),
                m.approved_by.as_deref().unwrap_or("?"),
                match m
                    .lanes
                    .iter()
                    .filter(|l| l.to.is_none() && l.waits.is_some())
                    .count()
                {
                    0 => String::new(),
                    n => format!(", {n} lane(s) wait for room"),
                }
            ),
        }
    )];
    for l in &m.lanes {
        let to = l.to.as_deref().unwrap_or("no room");
        let waits = l
            .waits
            .as_deref()
            .filter(|_| l.to.is_none())
            .map(|w| format!("      waits: {w}"));
        let prs: Vec<String> = l.prs.iter().map(|p| format!("#{p}")).collect();
        out.push(format!(
            "  {} -> {to}{}{}",
            l.lane,
            if l.branches.is_empty() {
                String::new()
            } else {
                format!(" · {}", l.branches.join(", "))
            },
            if prs.is_empty() {
                String::new()
            } else {
                format!(" · {}", prs.join(", "))
            }
        ));
        if let Some(on) = &l.branches_on_remote {
            for b in l.branches.iter().filter(|b| !on.contains(*b)) {
                out.push(format!("      branch {b} is not on the remote"));
            }
        }
        out.extend(waits);
        if let Some(first) = l.brief.lines().find(|x| !x.trim().is_empty()) {
            out.push(format!("      brief: {first}"));
        }
        for s in &l.last_sessions {
            out.push(format!("      last session: {s}"));
        }
        for s in &l.status_tail {
            out.push(format!("      status: {s}"));
        }
    }
    out
}

/// Apply a proposed move (design 45.5): each lane whose lease still has the
/// severed machine as owner, at the generation the plan read, moves to its
/// target. Returns the move and a line per lane.
pub fn apply(
    store: &Store,
    config: &FleetConfig,
    id: &str,
    approved_by: &str,
    now: i64,
) -> Result<(Move, Vec<String>), String> {
    let ttl = config.durations()?.lease_ttl;
    let mut m = store.read_move(id)?;
    if m.state == MoveState::Applied {
        return Err(format!(
            "move {id} was applied {} by {}\nfix: foremain lane list shows who holds each lane now",
            m.applied_at.as_deref().unwrap_or("?"),
            m.approved_by.as_deref().unwrap_or("?")
        ));
    }
    if let Some(f) = store
        .machines()
        .into_iter()
        .find(|f| f.machine == m.machine)
        && f.at > foremain_core::time::parse_utc_seconds(&m.last_heard).unwrap_or(i64::MIN)
    {
        return Err(format!(
            "{} has written a heartbeat since move {id} was proposed (last heard {}, plan read {})\nwhy: the machine is back, and moving its lanes now would leave two machines working them (design 45.5)\nfix: foremain fleet status; propose again with foremain fleet failover plan {} if it falls silent again",
            m.machine,
            foremain_core::time::utc_seconds(f.at),
            m.last_heard,
            m.machine
        ));
    }
    let mut notes = Vec::new();
    let (machine, id) = (m.machine.clone(), m.id.clone());
    let proposed = m.proposed_at.clone();
    for ml in &mut m.lanes {
        let mut l = match movable(&machine, &proposed, ml, store.read_lease(&ml.lane)?) {
            Ok(l) => l,
            Err(why) => {
                ml.waits = None;
                notes.push(format!("{}: skipped, {why}", ml.lane));
                continue;
            }
        };
        let Some(to) = &ml.to else {
            notes.push(format!(
                "{}: no machine has room; it stays with {machine} and is placed when one has: {}",
                ml.lane,
                ml.waits.as_deref().unwrap_or("no machine is a candidate")
            ));
            continue;
        };
        l.transfer(to, Some(&id), now, ttl);
        store.write_lease(&l)?;
        notes.push(format!(
            "{}: {machine} -> {to} (generation {})",
            ml.lane, l.generation
        ));
    }
    m.state = MoveState::Applied;
    m.approved_by = Some(approved_by.to_owned());
    m.applied_at = Some(foremain_core::time::utc_seconds(now));
    store.write_move(&m)?;
    Ok((m, notes))
}

/// The lease of a lane that may still move in the move of `machine`,
/// proposed at `proposed`: the lease is still the machine's at the
/// generation the plan read, and was not renewed after the proposal. A
/// renewal means the lane is being worked there: `lane take` by its holder
/// renews the lease with no new generation and no heartbeat. `Err` says why
/// the lane may not move.
fn movable(
    machine: &str,
    proposed: &str,
    ml: &fleet::MoveLane,
    lease: Option<Lease>,
) -> Result<Lease, String> {
    let l = lease.ok_or("the lane has no lease now")?;
    let proposed = foremain_core::time::parse_utc_seconds(proposed).unwrap_or(i64::MAX);
    if l.owner != machine || l.generation != ml.generation {
        return Err(format!(
            "the lease changed since the plan: {} holds it at generation {}",
            l.owner, l.generation
        ));
    }
    if foremain_core::time::parse_utc_seconds(&l.renewed_at).is_some_and(|r| r > proposed) {
        return Err(format!(
            "{machine} renewed its lease at {} after the plan",
            l.renewed_at
        ));
    }
    Ok(l)
}

/// Raise the ask for a proposed move in the needs-you queue; returns its id.
pub fn raise_ask(ctx: &crate::sessions::ctx::Ctx, m: &Move) -> Result<String, String> {
    let moved = m.lanes.iter().filter(|l| l.to.is_some()).count();
    let r = foremain_core::ask::Raise {
        harness: "foremain".into(),
        session_id: format!("fleet-{}", m.id),
        session: "fleet failover".into(),
        machine: ctx.machine.clone(),
        repo: None,
        title: format!(
            "Move {moved} lane(s) of {} to the rest of the fleet?",
            m.machine
        ),
        why: describe(m).join("\n"),
        options: vec![format!("*{APPROVE}"), "leave them".into()],
        if_silent: format!(
            "the lanes stay with {}; foremain fleet failover apply {} moves them",
            m.machine, m.id
        ),
        attribution: foremain_core::team::Attribution::default(),
        route: "self".into(),
    };
    crate::sessions::asks::raise(&ctx.asks(), &r, ctx.now * 1000).map(|a| a.id)
}

/// The answer to a move's ask on this machine, when a person gave one.
fn ask_answer(ctx: &crate::sessions::ctx::Ctx, ask_id: &str) -> Option<String> {
    let mut skipped = Vec::new();
    crate::sessions::asks::load_dir(&ctx.asks(), &mut skipped)
        .into_iter()
        .find(|l| l.ask.id == ask_id)
        .filter(|l| l.ask.status == foremain_core::ask::AskStatus::Answered)
        .and_then(|l| l.ask.answer)
}

/// The harnesses a moved lane can start in, with the program each runs.
pub const HARNESSES: &[(&str, &str)] = &[("claude-code", "claude"), ("codex", "codex")];

/// Where moved lanes' checkouts live on this machine:
/// `${XDG_STATE_HOME}/foremain/lanes`.
pub fn lanes_dir(store: &Store) -> PathBuf {
    store
        .dir
        .parent()
        .map_or_else(|| store.dir.join("lanes-work"), |p| p.join("lanes"))
}

/// Where a lane's checkout lives on this machine.
pub fn checkout_dir(store: &Store, lane: &str) -> PathBuf {
    lanes_dir(store).join(lane)
}

fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    crate::tools::common::git_t(dir, args, GIT_TIMEOUT)
}

/// The lane's checkout, cloned or fetched, on its first branch; returns the
/// checkout and the branch.
fn prepare_checkout(
    store: &Store,
    lease: &Lease,
    repo: &str,
) -> Result<(PathBuf, Option<String>), String> {
    let dir = checkout_dir(store, &lease.lane);
    if dir.join(".git").exists() {
        git(&dir, &["fetch", "-q", "origin"])?;
    } else {
        let parent = dir.parent().unwrap_or(&dir);
        foremain_sys::fsx::ensure_private_dir(parent).map_err(|e| e.to_string())?;
        let target = dir.to_string_lossy().into_owned();
        git(parent, &["clone", "-q", "--", repo, &target])?;
    }
    let branch = lease.branches.first().cloned();
    if let Some(b) = &branch {
        crate::fleet_cmd::branch_name_ok(&dir, b)?;
        // A branch already here keeps its commits: it moves forward to the
        // remote only when that is a fast-forward (design 45.5).
        let remote = format!("origin/{b}");
        let on_remote = git(
            &dir,
            &[
                "rev-parse",
                "-q",
                "--verify",
                &format!("refs/remotes/{remote}"),
            ],
        )
        .is_ok();
        let local = git(
            &dir,
            &["rev-parse", "-q", "--verify", &format!("refs/heads/{b}")],
        )
        .is_ok();
        if local {
            git(&dir, &["checkout", "-q", b])?;
            if on_remote {
                let _ = git(&dir, &["merge", "-q", "--ff-only", &remote]);
            }
        } else if on_remote {
            git(&dir, &["checkout", "-q", "-b", b, &remote])?;
        } else {
            git(&dir, &["checkout", "-q", "-b", b])?;
        }
    }
    Ok((dir, branch))
}

/// What starting a lane made.
#[derive(Debug, Clone)]
pub struct Started {
    /// The lane's checkout.
    pub checkout: PathBuf,
    /// The branch checked out.
    pub branch: Option<String>,
    /// The launcher script.
    pub script: PathBuf,
    /// The account directory the session starts under, when one has room.
    pub account: Option<String>,
    /// The session id it starts with, when the harness takes one
    /// (`claude --session-id`); its launcher exports it as
    /// `FOREMAIN_SESSION` (design 49.3).
    pub session: Option<String>,
    /// Why the checkout has no lease on its room (design 52.1), when taking
    /// one failed. The lane runs all the same.
    pub no_lease: Option<String>,
}

/// Prepare a lane to run here (design 45.5): its checkout, fetched from the
/// lane's repository, on its first branch; its first prompt, the brief with
/// where the lane came from; its launcher script on the account `prefer`
/// names while it has room, otherwise on the account with the most room.
/// Opens it in a terminal tab named after the lane when `launch` is set.
pub fn start_lane(
    ctx: &crate::sessions::ctx::Ctx,
    store: &Store,
    lease: &Lease,
    harness: &str,
    launch: bool,
    prefer: Option<&str>,
) -> Result<Started, String> {
    let Some((_, program)) = HARNESSES.iter().find(|(h, _)| *h == harness) else {
        return Err(format!(
            "harness {harness:?} cannot start a lane yet\nfix: use one of {}",
            HARNESSES
                .iter()
                .map(|(h, _)| *h)
                .collect::<Vec<_>>()
                .join(", ")
        ));
    };
    let repo = lease.repo.trim();
    if !fleet::cloneable(repo) {
        return Err(format!(
            "lane {} names no repository foremAIn can clone ({repo:?})\nwhy: a moved lane is started from its repository's remote (design 45.5)\nfix: foremain lane take {} --repo <remote URL or path>",
            lease.lane, lease.lane
        ));
    }
    let (dir, branch) = prepare_checkout(store, lease, repo)?;
    let no_lease =
        crate::tools::room::for_lane(&ctx.state, &lease.lane, &dir, branch.as_deref()).err();
    let brief =
        std::fs::read_to_string(store.lane_dir(&lease.lane).join("brief.md")).unwrap_or_default();
    let from = lease.moved_from.as_deref().map_or_else(String::new, |f| {
        format!(
            " It ran on {f} until that machine went silent{}; any rescue branch rescue/{f}/{} holds work it had not pushed.",
            lease.move_id.as_deref().map_or_else(String::new, |m| format!(" (move {m})")),
            lease.lane
        )
    });
    let prompt = format!(
        "{}\n\nYou carry lane {} on {}, generation {} of its lease.{from} Run `foremain lane show {}` for its lease and status log before you start.\n",
        brief.trim_end(),
        lease.lane,
        store.machine,
        lease.generation,
        lease.lane
    );
    let launch_dir = ctx.launch_dir();
    foremain_sys::fsx::ensure_private_dir(&launch_dir).map_err(|e| e.to_string())?;
    let prompt_path = launch_dir.join(format!("lane-{}.prompt.md", lease.lane));
    std::fs::write(&prompt_path, prompt).map_err(|e| format!("{}: {e}", prompt_path.display()))?;
    // The launcher exports the account's directory as CLAUDE_CONFIG_DIR, so
    // only a harness whose spec reads that variable starts on an account.
    let spec = foremain_adapters::Harness::parse(harness).map(foremain_adapters::spec);
    let reads_account_dir = spec
        .and_then(|s| s.config_dir)
        .is_some_and(|c| c.var == "CLAUDE_CONFIG_DIR");
    let account = reads_account_dir
        .then(|| account_for(ctx, prefer))
        .flatten();
    // A harness that takes an id starts with one chosen here, so the
    // launcher can tie every process of the session to it.
    let session = spec
        .and_then(|s| s.launch?.session_id)
        .and_then(|flag| Some((flag, crate::sessions::handoff::new_session_id()?)));
    let mut argv = vec![(*program).to_owned()];
    if let Some((flag, id)) = &session {
        argv.extend([(*flag).to_owned(), id.clone()]);
    }
    let mut script = foremain_core::recover::launcher_script(
        &dir.to_string_lossy(),
        &argv,
        Some(&prompt_path.to_string_lossy()),
        account.as_deref(),
    );
    if let Some((_, id)) = &session {
        script = foremain_core::recover::with_session(&script, id);
    }
    let window = window_record(ctx, &lease.lane);
    let script = foremain_core::recover::with_window_record(&script, &window.to_string_lossy());
    let script_path = launch_dir.join(format!("lane-{}.sh", lease.lane));
    crate::hook::state::write_private(&script_path, script.as_bytes())
        .map_err(|e| format!("{}: {e}", script_path.display()))?;
    // Empty until the launcher runs; absent when no window was asked for, so
    // the start check leaves the lane alone.
    let _ = std::fs::remove_file(&window);
    if launch {
        crate::hook::state::write_private(&window, b"")
            .map_err(|e| format!("{}: {e}", window.display()))?;
        let in_tmux = ctx.env.get("TMUX").is_some();
        let term = crate::sessions::terminal::pick(
            None,
            ctx.config.terminal.as_deref(),
            &ctx.home,
            in_tmux,
        )?;
        term.open(&[crate::sessions::terminal::Tab {
            script: script_path.clone(),
            name: lease.lane.clone(),
        }])?;
    }
    Ok(Started {
        checkout: dir,
        branch,
        script: script_path,
        account,
        session: session.map(|(_, id)| id),
        no_lease,
    })
}

/// The account directory a lane starts under: the one `prefer` names while
/// it has room, otherwise the one with the most room; `None` when no
/// account has room or none is known.
fn account_for(ctx: &crate::sessions::ctx::Ctx, prefer: Option<&str>) -> Option<String> {
    let cache = crate::sessions::accounts::read(ctx)?;
    let rooms = limits::rooms(&cache, &[]);
    let policy = foremain_core::capacity::Policy::default();
    prefer
        .and_then(|p| {
            rooms
                .iter()
                .find(|r| r.name == p && foremain_core::capacity::has_room(r, &policy))
        })
        .or_else(|| foremain_core::capacity::most_room(&rooms, &policy))
        .map(|r| r.dir.clone())
}

/// The keeper's failover pass (design 45.5), on each heartbeat after the
/// sync: as the proposer, propose a move for each machine severed past
/// `fleet.failover_after` that has none for its last heartbeat, raising
/// the ask or, with `fleet.auto_approve`, applying it; apply proposed moves
/// whose ask a person approved; start each lane moved here that has no
/// session yet; and check that each lane started here reached its prompt.
/// Returns lines for the keeper's log.
pub fn keeper_pass(
    ctx: &crate::sessions::ctx::Ctx,
    config: &FleetConfig,
    store: &Store,
    rows: &[Row],
) -> Vec<String> {
    let mut log = Vec::new();
    let Ok(d) = config.durations() else {
        return log;
    };
    let now = ctx.now;
    let files = store.machines();
    let mut live: Vec<&str> = files
        .iter()
        .filter(|f| {
            matches!(
                fleet::liveness(f.at, now, d.severed_after),
                Liveness::Live(_)
            )
        })
        .map(|f| f.machine.as_str())
        .collect();
    if !live.contains(&store.machine.as_str()) {
        live.push(store.machine.as_str());
    }
    let moves = store.moves();
    let leases = store.leases();
    if fleet::proposer(&live).as_deref() == Some(store.machine.as_str()) {
        for f in &files {
            if !fleet::failover_due(f.at, now, d.severed_after, d.failover_after) {
                continue;
            }
            let heard = foremain_core::time::utc_seconds(f.at);
            if moves
                .iter()
                .any(|m| m.machine == f.machine && m.last_heard == heard)
                || !leases.iter().any(|l| l.owner == f.machine)
            {
                continue;
            }
            match propose_and_offer(ctx, config, store, &f.machine) {
                Ok(lines) => log.extend(lines),
                Err(e) => log.push(format!("fleet failover {}: {e}", f.machine)),
            }
        }
        log.extend(place_waiting(ctx, config, store));
    }
    for m in store.moves() {
        if m.state != MoveState::Proposed || m.proposed_by != store.machine {
            continue;
        }
        let Some(ask) = &m.ask else { continue };
        if ask_answer(ctx, ask).is_some_and(|a| a.trim().eq_ignore_ascii_case(APPROVE)) {
            match apply(store, config, &m.id, &format!("answer to ask {ask}"), now) {
                Ok((_, notes)) => log.extend(
                    notes
                        .into_iter()
                        .map(|n| format!("fleet move {}: {n}", m.id)),
                ),
                Err(e) => log.push(format!("fleet move {}: {e}", m.id)),
            }
        }
    }
    log.extend(start_moved_lanes(ctx, store, rows, config.launch));
    log.extend(check_started_lanes(ctx, store, rows, &limits::terminals()));
    log
}

/// Place again each lane an applied move left with no room (design 45.5,
/// 48.4), while the severed machine is still silent and the lane's lease is
/// still its at the generation the plan read. A lane that finds a machine
/// moves there as the plan would have moved it, and the move records the
/// target; one that still finds none is named again only when a machine's
/// reason changes.
fn place_waiting(
    ctx: &crate::sessions::ctx::Ctx,
    config: &FleetConfig,
    store: &Store,
) -> Vec<String> {
    let mut log = Vec::new();
    let files = store.machines();
    for mut m in store.moves() {
        if m.state != MoveState::Applied || m.lanes.iter().all(|l| l.to.is_some()) {
            continue;
        }
        let heard = foremain_core::time::parse_utc_seconds(&m.last_heard).unwrap_or(i64::MIN);
        if files.iter().any(|f| f.machine == m.machine && f.at > heard) {
            continue;
        }
        let (waiting, stopped) = still_waiting(store, &mut m, &mut log);
        let placed =
            !waiting.is_empty() && place_lanes(ctx, config, store, &mut m, waiting, &mut log);
        if (stopped || placed)
            && let Err(e) = store.write_move(&m)
        {
            log.push(format!("fleet move {}: {e}", m.id));
        }
    }
    log
}

/// The lanes of an applied move that still wait for room, each by its index
/// with its lease, and whether the move changed: a lane that may no longer
/// move stays where it is now, and is named once.
fn still_waiting(
    store: &Store,
    m: &mut Move,
    log: &mut Vec<String>,
) -> (Vec<(usize, Lease)>, bool) {
    let mut waiting = Vec::new();
    let mut changed = false;
    for (i, ml) in m.lanes.iter_mut().enumerate() {
        if ml.to.is_some() {
            continue;
        }
        let lease = match store.read_lease(&ml.lane) {
            Ok(l) => l,
            Err(e) => {
                log.push(format!("fleet move {}: {}: {e}", m.id, ml.lane));
                continue;
            }
        };
        match movable(&m.machine, &m.proposed_at, ml, lease) {
            Ok(l) => waiting.push((i, l)),
            Err(why) => {
                if ml.waits.take().is_some() {
                    log.push(format!(
                        "fleet move {}: {}: no longer waits for room: {why}",
                        m.id, ml.lane
                    ));
                    changed = true;
                }
            }
        }
    }
    (waiting, changed)
}

/// Give each waiting lane of a move to a live machine with room, or record
/// why it still waits. Returns whether the move changed.
fn place_lanes(
    ctx: &crate::sessions::ctx::Ctx,
    config: &FleetConfig,
    store: &Store,
    m: &mut Move,
    waiting: Vec<(usize, Lease)>,
    log: &mut Vec<String>,
) -> bool {
    let now = ctx.now;
    let read = config
        .durations()
        .and_then(|d| Ok((d, crate::place::inputs(ctx, config, Some(store))?)));
    let (d, inputs) = match read {
        Ok(x) => x,
        Err(e) => {
            log.push(format!("fleet move {}: {e}", m.id));
            return false;
        }
    };
    let live: Vec<MachineFile> = inputs
        .machines
        .iter()
        .filter(|f| f.machine != m.machine)
        .filter(|f| {
            matches!(
                fleet::liveness(f.at, now, d.severed_after),
                Liveness::Live(_)
            )
        })
        .cloned()
        .collect();
    let names: Vec<String> = waiting.iter().map(|(_, l)| l.lane.clone()).collect();
    let answers = fleet::place(
        &names,
        &live,
        &inputs.register,
        &inputs.rules,
        &store.machine,
        now,
    );
    let mut changed = false;
    for ((i, mut l), a) in waiting.into_iter().zip(answers) {
        let ml = &mut m.lanes[i];
        if let Some(to) = a.to {
            l.transfer(&to, Some(&m.id), now, d.lease_ttl);
            if let Err(e) = store.write_lease(&l) {
                log.push(format!("fleet move {}: {}: {e}", m.id, ml.lane));
                continue;
            }
            log.push(format!(
                "fleet move {}: {}: {} -> {to} (generation {}), now that a machine has room",
                m.id, ml.lane, m.machine, l.generation
            ));
            ml.to = Some(to);
            ml.waits = None;
            changed = true;
        } else {
            let why = fleet::no_room(&a).unwrap_or_default();
            if !ml
                .waits
                .as_deref()
                .is_some_and(|w| fleet::same_reason(w, &why))
            {
                log.push(format!(
                    "fleet move {}: {}: still no machine has room; it stays with {}: {why}",
                    m.id, ml.lane, m.machine
                ));
                ml.waits = Some(why);
                changed = true;
            }
        }
    }
    changed
}

/// Where a lane's launcher records its window: `<tty> <pid>`.
fn window_record(ctx: &crate::sessions::ctx::Ctx, lane: &str) -> PathBuf {
    ctx.launch_dir().join(format!("lane-{lane}.tty"))
}

/// How long a started lane has to reach its prompt before a person is asked.
const PROMPT_WITHIN_SECS: i64 = 600;

/// What one look at a started lane's window found.
#[derive(Debug, PartialEq, Eq)]
enum Look {
    /// Its harness is at its prompt.
    AtPrompt,
    /// The folder-trust check for the lane's own checkout: these keys
    /// answer it.
    Trust(Vec<foremain_core::capacity::Key>),
    /// A dialog a person has to answer.
    Dialog(String),
    /// None of these yet.
    NotYet,
}

/// Read a started lane's window. Only the folder-trust check is answered,
/// and only when it names the lane's own checkout: every other dialog is a
/// person's.
fn look(text: &str, checkout: &Path) -> Look {
    use foremain_core::capacity::{self, Dialog};
    let real = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    match capacity::detect_dialog(text) {
        Some(d @ Dialog::FolderTrust { .. }) => {
            let Dialog::FolderTrust { path, home } = &d else {
                return Look::NotYet;
            };
            if *home || path.is_empty() || real(Path::new(path)) != real(checkout) {
                return Look::Dialog(format!(
                    "the folder-trust check names {path:?}, not the lane's checkout {}",
                    checkout.display()
                ));
            }
            capacity::answer(&d, text).map_or_else(
                || Look::Dialog("the folder-trust check shows no option that trusts it".into()),
                Look::Trust,
            )
        }
        Some(d) => Look::Dialog(format!("a dialog is open: {d:?}")),
        None if capacity::at_prompt(text) => Look::AtPrompt,
        None => Look::NotYet,
    }
}

/// Check each lane started here, once per start, until its session shows or
/// its window is at the harness's prompt (design 48.5). A folder-trust check
/// for the lane's own checkout is answered; any other dialog, a window that
/// closed, and a lane with no prompt after [`PROMPT_WITHIN_SECS`] each raise
/// one ask. Lanes started without a window are not checked.
fn check_started_lanes(
    ctx: &crate::sessions::ctx::Ctx,
    store: &Store,
    rows: &[Row],
    terminals: &[Box<dyn Panes>],
) -> Vec<String> {
    let mut log = Vec::new();
    let marks = start_marks(ctx);
    for l in store.leases() {
        if l.owner != store.machine {
            continue;
        }
        let name = format!("{}-{}", l.lane, l.generation);
        let marked = |suffix: &str| {
            std::fs::read_to_string(marks.join(format!("{name}{suffix}")))
                .is_ok_and(|at| at == l.taken_at)
        };
        let Ok(window) = std::fs::read_to_string(window_record(ctx, &l.lane)) else {
            continue;
        };
        if !marked("") || marked(".seen") {
            continue;
        }
        let mark = |suffix: &str| {
            let _ = std::fs::write(marks.join(format!("{name}{suffix}")), l.taken_at.as_bytes());
        };
        if crate::fleet_cmd::lane_has_session(&l, rows) {
            mark(".seen");
            continue;
        }
        let late = std::fs::metadata(marks.join(&name))
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .is_some_and(|t| ctx.now - t.as_secs().cast_signed() > PROMPT_WITHIN_SECS);
        let (tty, pid) = window.trim().split_once(' ').unwrap_or_default();
        let open = pid.parse().is_ok_and(crate::tools::procs_pid_alive);
        // The terminal device of a closed window can be another's by now, so
        // a pane is read only while the launcher's process lives.
        let pane = open
            .then(|| {
                terminals.iter().find_map(|t| {
                    let pane = t.list().into_iter().find(|p| p.tty == tty)?;
                    Some((t, pane.id))
                })
            })
            .flatten();
        let text = pane.as_ref().map_or_default(|(t, id)| t.text(id));
        let trouble = match look(&text, &checkout_dir(store, &l.lane)) {
            Look::AtPrompt => {
                mark(".seen");
                continue;
            }
            Look::Trust(keys) if !late => {
                if let Some((t, id)) = &pane {
                    log.push(match keys.iter().try_for_each(|k| t.send(id, k)) {
                        Ok(()) => format!(
                            "fleet: lane {}: answered the folder-trust check for its checkout",
                            l.lane
                        ),
                        Err(e) => format!("fleet: lane {}: {e}", l.lane),
                    });
                }
                continue;
            }
            Look::Trust(_) => "the folder-trust check stays open after it was answered".into(),
            Look::Dialog(d) => d,
            Look::NotYet if !window.is_empty() && !open => "its window closed".into(),
            Look::NotYet if late => format!(
                "it reached no prompt within {} minutes",
                PROMPT_WITHIN_SECS / 60
            ),
            Look::NotYet => continue,
        };
        if marked(".stuck") {
            continue;
        }
        log.push(format!(
            "fleet: lane {} started but has no prompt: {trouble}",
            l.lane
        ));
        if raise_no_prompt(ctx, &l, &trouble, &text).is_ok() {
            mark(".stuck");
        }
    }
    log
}

/// Raise an ask for a lane whose window opened and whose harness is not at
/// its prompt, with the last lines the window shows.
fn raise_no_prompt(
    ctx: &crate::sessions::ctx::Ctx,
    l: &Lease,
    trouble: &str,
    text: &str,
) -> Result<String, String> {
    let shown: Vec<&str> = text.lines().filter(|x| !x.trim().is_empty()).collect();
    let last = shown[shown.len().saturating_sub(8)..].join("\n");
    let why = if last.is_empty() {
        trouble.to_owned()
    } else {
        format!("{trouble}\nIts window shows:\n{last}")
    };
    raise_start_ask(
        ctx,
        l,
        format!("Lane {} started but is not at its prompt", l.lane),
        why,
        format!(
            "the lane waits in its window; foremain lane restart {} starts it again, foremain lane release {} gives it up",
            l.lane, l.lane
        ),
    )
}

/// Raise an ask for a moved lane that did not start here.
fn raise_start_failed(
    ctx: &crate::sessions::ctx::Ctx,
    l: &Lease,
    e: &str,
) -> Result<String, String> {
    raise_start_ask(
        ctx,
        l,
        format!("Lane {} moved here but did not start", l.lane),
        e.to_owned(),
        format!(
            "the keeper keeps trying; foremain lane start {} starts it by hand, foremain lane release {} gives it up",
            l.lane, l.lane
        ),
    )
}

/// Raise an ask about a lane's start on this machine.
fn raise_start_ask(
    ctx: &crate::sessions::ctx::Ctx,
    l: &Lease,
    title: String,
    why: String,
    if_silent: String,
) -> Result<String, String> {
    let r = foremain_core::ask::Raise {
        harness: "foremain".into(),
        session_id: format!("fleet-start-{}", l.lane),
        session: "fleet failover".into(),
        machine: ctx.machine.clone(),
        repo: None,
        title,
        why,
        options: vec!["fixed".into(), "release it".into()],
        if_silent,
        attribution: foremain_core::team::Attribution::default(),
        route: "self".into(),
    };
    crate::sessions::asks::raise(&ctx.asks(), &r, ctx.now * 1000).map(|a| a.id)
}

/// Propose a move for `machine`, write it, and raise its ask or apply it.
fn propose_and_offer(
    ctx: &crate::sessions::ctx::Ctx,
    config: &FleetConfig,
    store: &Store,
    machine: &str,
) -> Result<Vec<String>, String> {
    let mut m = propose(ctx, store, config, machine)?;
    let mut log = vec![format!(
        "fleet failover: proposed move {} for {machine}",
        m.id
    )];
    if config.auto_approve {
        store.write_move(&m)?;
        let (_, notes) = apply(store, config, &m.id, "auto", ctx.now)?;
        log.extend(
            notes
                .into_iter()
                .map(|n| format!("fleet move {}: {n}", m.id)),
        );
    } else {
        m.ask = Some(raise_ask(ctx, &m)?);
        store.write_move(&m)?;
    }
    Ok(log)
}

/// Where a lease generation's start lock and started mark live.
fn start_marks(ctx: &crate::sessions::ctx::Ctx) -> PathBuf {
    ctx.keeper_dir().join("fleet-started")
}

/// Who holds a lease generation's start here.
#[derive(Debug)]
pub enum Claim {
    /// This process: start the lane, then call [`StartClaim::started`].
    Ours(StartClaim),
    /// Another live process is starting it now.
    Starting,
    /// It started here already.
    Started,
}

/// The claim on starting one lease generation on this machine: a file
/// created only when absent, holding the claiming process's id. A person's
/// `lane start` and the keeper's pass both take it, so the lane starts
/// once. Dropping it without [`StartClaim::started`] removes the file and
/// leaves the generation for the keeper to try again; the file of a
/// process that died is taken over.
#[derive(Debug)]
pub struct StartClaim {
    starting: PathBuf,
    mark: PathBuf,
    taken_at: String,
}

impl StartClaim {
    /// Record that the generation started; dropping lets the claim go.
    pub fn started(self) {
        let _ = std::fs::write(&self.mark, self.taken_at.as_bytes());
    }
}

impl Drop for StartClaim {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.starting);
    }
}

/// Create `path` holding this process's id; false when it exists.
fn create_claim(path: &Path) -> Result<bool, String> {
    use std::io::Write as _;
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
    {
        Ok(mut f) => f
            .write_all(std::process::id().to_string().as_bytes())
            .map(|()| true)
            .map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// Claim the start of `lease`'s generation here. The mark holds the lease's
/// `taken_at`, so a lane released and taken again at the same generation is
/// a new start; an empty mark, as written before, counts as started.
pub fn claim_start(ctx: &crate::sessions::ctx::Ctx, lease: &Lease) -> Result<Claim, String> {
    let marks = start_marks(ctx);
    foremain_sys::fsx::ensure_private_dir(&marks)
        .map_err(|e| format!("{}: {e}", marks.display()))?;
    let name = format!("{}-{}", lease.lane, lease.generation);
    let starting = marks.join(format!("{name}.starting"));
    if !create_claim(&starting)? {
        let holder = std::fs::read_to_string(&starting).unwrap_or_default();
        let alive = holder
            .trim()
            .parse::<i64>()
            .is_ok_and(crate::tools::procs_pid_alive);
        // A claim still being written has no id yet for a moment.
        let writing = holder.is_empty()
            && std::fs::metadata(&starting)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|d| d < Duration::from_secs(10));
        if alive || writing {
            return Ok(Claim::Starting);
        }
        if std::fs::read_to_string(&starting).ok().as_ref() == Some(&holder) {
            let _ = std::fs::remove_file(&starting);
        }
        if !create_claim(&starting)? {
            return Ok(Claim::Starting);
        }
    }
    let claim = StartClaim {
        starting,
        mark: marks.join(&name),
        taken_at: lease.taken_at.clone(),
    };
    if let Ok(was) = std::fs::read_to_string(&claim.mark)
        && (was.is_empty() || was == lease.taken_at)
    {
        return Ok(Claim::Started);
    }
    Ok(Claim::Ours(claim))
}

/// Start each lane leased here by a move or a placement (design 48.5) that
/// has no session here yet, once per lease generation.
fn start_moved_lanes(
    ctx: &crate::sessions::ctx::Ctx,
    store: &Store,
    rows: &[Row],
    launch: bool,
) -> Vec<String> {
    let mut log = Vec::new();
    let marks = start_marks(ctx);
    let register = crate::place::register(&crate::place::register_dir(Some(store), &ctx.state))
        .unwrap_or_else(|e| {
            log.push(format!("fleet: placements register: {e}"));
            Vec::new()
        });
    for l in store.leases() {
        if l.owner != store.machine || crate::fleet_cmd::lane_has_session(&l, rows) {
            continue;
        }
        let placed = crate::place::placed_here(&register, &store.machine, &l);
        if l.move_id.is_none() && placed.is_none() {
            continue;
        }
        let claim = match claim_start(ctx, &l) {
            Ok(Claim::Ours(c)) => c,
            Ok(Claim::Starting | Claim::Started) => continue,
            Err(e) => {
                log.push(format!("fleet: lane {}: {e}", l.lane));
                continue;
            }
        };
        // A placement carries how `lane start` asked for it to start.
        let account = placed.and_then(|p| p.account.as_deref());
        let harness = placed
            .and_then(|p| p.harness.as_deref())
            .unwrap_or("claude-code");
        let launch = launch && !placed.is_some_and(|p| p.no_launch);
        match start_lane(ctx, store, &l, harness, launch, account) {
            Ok(s) => {
                claim.started();
                log.push(format!(
                    "fleet: started lane {} in {}",
                    l.lane,
                    s.checkout.display()
                ));
                if let Some(e) = &s.no_lease {
                    log.push(format!(
                        "fleet: lane {}: no lease on its folder: {e}",
                        l.lane
                    ));
                }
            }
            Err(e) => {
                // Tried again on each pass; a person hears of it once per
                // lease generation.
                log.push(format!(
                    "fleet: lane {} did not start, trying again: {e}",
                    l.lane
                ));
                let asked = marks.join(format!("{}-{}.asked", l.lane, l.generation));
                if !asked.exists() && raise_start_failed(ctx, &l, &e).is_ok() {
                    let _ = std::fs::write(&asked, b"");
                }
            }
        }
    }
    log
}

#[cfg(test)]
mod tests {
    use super::*;
    use foremain_core::capacity::Key;

    fn sh_git(dir: &Path, args: &[&str]) {
        let ok = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .status()
            .unwrap();
        assert!(ok.success(), "git {args:?}");
    }

    #[test]
    fn a_keeper_pass_during_a_persons_start_leaves_the_lane_to_it() {
        let t = tempfile::tempdir().unwrap();
        let ctx = crate::sessions::ctx::Ctx {
            home: t.path().to_path_buf(),
            state: t.path().join("state"),
            env: foremain_bus::Env::from_pairs(std::iter::empty::<(&str, &str)>()),
            now: 1_000_000,
            machine: "host-a".into(),
            config: crate::sessions::ctx::SessionsConfig::default(),
            probe: Box::new(crate::sessions::ctx::System),
            user_config: std::sync::OnceLock::new(),
        };
        let store = Store {
            dir: t.path().join("clone"),
            repo: String::new(),
            branch: "foremain/fleet".into(),
            machine: "host-a".into(),
        };
        // A lane leased here by a move, as the keeper starts; it names no
        // repository, so the keeper's start fails at once.
        let (mut l, _) = fleet::take(
            None,
            "host-a",
            "l1",
            &fleet::TakeRequest::default(),
            999_000,
            600,
        )
        .unwrap();
        l.move_id = Some("m1".into());
        store.write_lease(&l).unwrap();
        let tried = |log: &[String]| log.iter().any(|x| x.contains("lane l1 did not start"));

        // The person's start holds the claim: the keeper's pass leaves it.
        let Claim::Ours(person) = claim_start(&ctx, &l).unwrap() else {
            panic!("the first claim is the person's")
        };
        assert!(matches!(claim_start(&ctx, &l), Ok(Claim::Starting)));
        assert_eq!(
            start_moved_lanes(&ctx, &store, &[], false),
            Vec::<String>::new()
        );
        // A start that failed lets it go: the keeper tries on its next pass.
        drop(person);
        assert!(tried(&start_moved_lanes(&ctx, &store, &[], false)));
        // A start that worked marks it: neither starts it again.
        let c = match claim_start(&ctx, &l).unwrap() {
            Claim::Ours(c) => c,
            other => panic!("free after the keeper's failed start: {other:?}"),
        };
        c.started();
        assert!(matches!(claim_start(&ctx, &l), Ok(Claim::Started)));
        assert_eq!(
            start_moved_lanes(&ctx, &store, &[], false),
            Vec::<String>::new()
        );
        // The claim of a process that died is taken over.
        let starting = start_marks(&ctx).join("l1-1.starting");
        let mut later = l.clone();
        later.taken_at = foremain_core::time::utc_seconds(1_000_400);
        std::fs::write(&starting, i32::MAX.to_string()).unwrap();
        assert!(matches!(claim_start(&ctx, &later), Ok(Claim::Ours(_))));
        assert!(!starting.exists(), "dropped, the claim is gone");
        // The same generation taken again later is a new start; an empty
        // mark, as written before, still counts as started.
        let mut again = l.clone();
        again.taken_at = foremain_core::time::utc_seconds(1_000_500);
        assert!(matches!(claim_start(&ctx, &again), Ok(Claim::Ours(_))));
        std::fs::write(start_marks(&ctx).join("l1-1"), b"").unwrap();
        assert!(matches!(claim_start(&ctx, &again), Ok(Claim::Started)));
    }

    /// One pane, with the keys sent to it.
    struct OnePane {
        tty: &'static str,
        text: std::rc::Rc<std::cell::RefCell<String>>,
        sent: std::rc::Rc<std::cell::RefCell<Vec<Key>>>,
    }
    impl Panes for OnePane {
        fn list(&self) -> Vec<limits::Pane> {
            vec![limits::Pane {
                id: "%1".into(),
                tty: self.tty.into(),
            }]
        }
        fn text(&self, _: &str) -> String {
            self.text.borrow().clone()
        }
        fn foreground(&self, _: &str) -> Option<String> {
            None
        }
        fn send(&self, _: &str, key: &Key) -> Result<(), String> {
            self.sent.borrow_mut().push(key.clone());
            Ok(())
        }
    }

    const RULE: &str = "────────────────────────────────────────";

    fn trust_check(path: &str) -> String {
        format!(
            "{RULE}\n Accessing workspace:\n\n {path}\n\n ❯ No, exit\n   Yes, I trust this folder\n\n enter to confirm · esc to cancel\n"
        )
    }

    /// A context for `host-a` at `now`, with its files under `dir`.
    fn host_a(dir: &Path, now: i64) -> crate::sessions::ctx::Ctx {
        crate::sessions::ctx::Ctx {
            home: dir.to_path_buf(),
            state: dir.join("state"),
            env: foremain_bus::Env::from_pairs(std::iter::empty::<(&str, &str)>()),
            now,
            machine: "host-a".into(),
            config: crate::sessions::ctx::SessionsConfig::default(),
            probe: Box::new(crate::sessions::ctx::System),
            user_config: std::sync::OnceLock::new(),
        }
    }

    #[test]
    fn a_started_lane_is_checked_until_its_prompt_shows() {
        let t = tempfile::tempdir().unwrap();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
            .cast_signed();
        let mut ctx = host_a(t.path(), now);
        let store = Store {
            dir: t.path().join("clone"),
            repo: String::new(),
            branch: "foremain/fleet".into(),
            machine: "host-a".into(),
        };
        let (text, sent) = (
            std::rc::Rc::new(std::cell::RefCell::new(String::new())),
            std::rc::Rc::new(std::cell::RefCell::new(Vec::new())),
        );
        let panes: Vec<Box<dyn Panes>> = vec![Box::new(OnePane {
            tty: "/dev/pts/7",
            text: text.clone(),
            sent: sent.clone(),
        })];
        foremain_sys::fsx::ensure_private_dir(&ctx.launch_dir()).unwrap();
        // Start a lane whose launcher recorded `window`.
        let start = |ctx: &crate::sessions::ctx::Ctx, lane: &str, window: &str| {
            let (l, _) = fleet::take(
                None,
                "host-a",
                lane,
                &fleet::TakeRequest::default(),
                now,
                600,
            )
            .unwrap();
            store.write_lease(&l).unwrap();
            let Claim::Ours(c) = claim_start(ctx, &l).unwrap() else {
                panic!("a new lane is free to start")
            };
            c.started();
            std::fs::write(window_record(ctx, lane), window).unwrap();
        };
        let asks = |ctx: &crate::sessions::ctx::Ctx, lane: &str| {
            start_marks(ctx).join(format!("{lane}-1.stuck")).exists()
        };
        let seen = |ctx: &crate::sessions::ctx::Ctx, lane: &str| {
            start_marks(ctx).join(format!("{lane}-1.seen")).exists()
        };
        let here = format!("/dev/pts/7 {}\n", std::process::id());

        // The trust check for its own checkout is answered, with no ask.
        start(&ctx, "l1", &here);
        *text.borrow_mut() = trust_check(&checkout_dir(&store, "l1").to_string_lossy());
        let log = check_started_lanes(&ctx, &store, &[], &panes);
        assert!(
            log[0].contains("answered the folder-trust check"),
            "{log:?}"
        );
        assert_eq!(*sent.borrow(), [Key::Down, Key::Enter]);
        assert!(!asks(&ctx, "l1") && !seen(&ctx, "l1"));
        // At its prompt it is done, and never read again.
        *text.borrow_mut() = format!("{RULE}\n❯ \n{RULE}\n");
        assert_eq!(
            check_started_lanes(&ctx, &store, &[], &panes),
            Vec::<String>::new()
        );
        assert!(seen(&ctx, "l1"));

        // The trust check for another folder is a person's, asked once.
        sent.borrow_mut().clear();
        start(&ctx, "l2", &here);
        *text.borrow_mut() = trust_check("/srv/other");
        assert_eq!(check_started_lanes(&ctx, &store, &[], &panes).len(), 1);
        assert!(asks(&ctx, "l2") && sent.borrow().is_empty());
        assert_eq!(
            check_started_lanes(&ctx, &store, &[], &panes),
            Vec::<String>::new()
        );
        store.remove_lease("l2").unwrap();

        // A window whose launcher ended is closed; its pane is not read,
        // since another window can have its terminal device by now.
        start(&ctx, "l3", &format!("/dev/pts/7 {}\n", i32::MAX));
        *text.borrow_mut() = format!("{RULE}\n❯ \n{RULE}\n");
        let log = check_started_lanes(&ctx, &store, &[], &panes);
        assert!(log[0].contains("its window closed"), "{log:?}");
        assert!(asks(&ctx, "l3") && !seen(&ctx, "l3"));
        store.remove_lease("l3").unwrap();

        // A window that shows neither is given ten minutes.
        start(&ctx, "l4", &here);
        *text.borrow_mut() = "Select login method:".into();
        assert_eq!(
            check_started_lanes(&ctx, &store, &[], &panes),
            Vec::<String>::new()
        );
        ctx.now += PROMPT_WITHIN_SECS + 60;
        let log = check_started_lanes(&ctx, &store, &[], &panes);
        assert!(log[0].contains("no prompt within 10 minutes"), "{log:?}");
        assert!(asks(&ctx, "l4"));
        // It reached its prompt after all: done.
        *text.borrow_mut() = format!("{RULE}\n❯ \n{RULE}\n");
        assert_eq!(
            check_started_lanes(&ctx, &store, &[], &panes),
            Vec::<String>::new()
        );
        assert!(seen(&ctx, "l4"));
        assert!(sent.borrow().is_empty());
    }

    #[test]
    fn a_lease_repository_that_looks_like_an_option_is_never_one() {
        // The store's clone has an origin, so a bare `ls-remote <option>`
        // would list origin and run the option's command.
        let t = tempfile::tempdir().unwrap();
        let remote = t.path().join("fleet.git");
        sh_git(
            t.path(),
            &["init", "-q", "--bare", remote.to_str().unwrap()],
        );
        let clone = t.path().join("clone");
        sh_git(
            t.path(),
            &[
                "clone",
                "-q",
                remote.to_str().unwrap(),
                clone.to_str().unwrap(),
            ],
        );
        let store = Store {
            dir: clone,
            repo: remote.to_string_lossy().into_owned(),
            branch: "foremain/fleet".into(),
            machine: "host-a".into(),
        };
        let marker = t.path().join("ran");
        let repo = format!("--upload-pack=touch {}; true:", marker.display());
        let _ = remote_branches(&store, &repo);
        assert!(!marker.exists(), "ls-remote ran {repo:?} as an option");
    }
}
