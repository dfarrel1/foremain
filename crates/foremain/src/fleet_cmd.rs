//! `foremain fleet` (design 45): the fleet store, a branch of the team's
//! git remote that every machine keeps a clone of. A machine writes only
//! its own files and the files of lanes it leases, so a sync is fetch,
//! replay this machine's changes on the fetched tip, and a push without
//! force, retried when another machine pushed first (45.2).

use std::path::{Path, PathBuf};
use std::time::Duration;

use clap::{ArgMatches, Command};
use foremain_core::fleet::{self, FleetConfig, Lease, Liveness, MachineFile};
use foremain_core::session_view::Row;
use foremain_git::Outcome;
use foremain_sys::ctx::Vars;
use foremain_sys::paths::Base;

use crate::repo::{Ctx, Io};
use crate::say;

/// How long one git command may run.
const GIT_TIMEOUT: Duration = Duration::from_secs(60);

/// How many times a push is tried when another machine pushed first.
const ATTEMPTS: usize = 3;

/// `foremain fleet`.
pub fn command() -> Command {
    Command::new("fleet")
        .about("The fleet store: what every machine shares so another can take over its work (design 45)")
        .subcommand_required(true)
        .subcommand(Command::new("sync").about("Fetch the fleet store, add this machine's changes and push them"))
        .subcommand(Command::new("path").about("Print the directory of this machine's clone of the fleet store"))
        .subcommand(
            Command::new("failover")
                .about("Move a severed machine's lanes to the machines with room (design 45.5)")
                .subcommand_required(true)
                .subcommand(
                    Command::new("plan")
                        .about("Propose moving a severed machine's lanes now; writes the move and raises the ask")
                        .arg(clap::Arg::new("machine").required(true).value_name("MACHINE")),
                )
                .subcommand(
                    Command::new("apply")
                        .about("Approve a proposed move and move its leases to their targets")
                        .arg(clap::Arg::new("id").required(true).value_name("ID")),
                ),
        )
        .subcommand(
            Command::new("status")
                .about("Every machine of the fleet: heard from or severed, the heartbeat's age, its sessions")
                .arg(crate::output::json_flag()),
        )
}

/// One machine's clone of the fleet store.
#[derive(Debug, Clone)]
pub struct Store {
    /// The clone's directory.
    pub dir: PathBuf,
    /// The remote.
    pub repo: String,
    /// The branch.
    pub branch: String,
    /// This machine's name; commits carry it.
    pub machine: String,
}

/// What one sync did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Synced {
    /// Whether this machine had changes to push.
    pub pushed: bool,
    /// Push attempts used (0 when there was nothing to push).
    pub attempts: usize,
    /// Files whose local change lost to another machine's version.
    pub dropped: Vec<String>,
}

impl Store {
    /// The store these variables configure; `Ok(None)` when `fleet.repo` is
    /// not set.
    pub fn from_config(
        config: &FleetConfig,
        vars: &Vars,
        machine: &str,
    ) -> Result<Option<Store>, String> {
        let Some(repo) = config.repo.clone().filter(|r| !r.trim().is_empty()) else {
            return Ok(None);
        };
        let branch = config.branch()?.to_owned();
        if machine.is_empty() || machine.contains(['/', '\\']) || machine.starts_with('.') {
            return Err(format!(
                "machine name {machine:?} cannot name a file in the fleet store"
            ));
        }
        let paths = vars.paths();
        let state = paths.base(Base::State).map_err(|e| e.to_string())?;
        Ok(Some(Store {
            dir: state.join("foremain/fleet"),
            repo,
            branch,
            machine: machine.to_owned(),
        }))
    }

    fn git(&self, args: &[&str]) -> Result<String, String> {
        git_in(&self.dir, args)
    }

    fn remote_ref(&self) -> String {
        format!("refs/remotes/origin/{}", self.branch)
    }

    /// Clone the store when this machine has none; start the branch when
    /// the remote has none.
    ///
    /// A clone counts as made only when its HEAD resolves to a commit. A
    /// directory left by a start that failed (the remote unreachable at the
    /// first fetch) is removed and the clone made again, so a machine first
    /// configured while offline joins the fleet on its first sync online.
    pub fn ensure(&self) -> Result<(), String> {
        if self.dir.join(".git").is_dir() {
            if self
                .git(&["rev-parse", "-q", "--verify", "HEAD^{commit}"])
                .is_ok()
            {
                return Ok(());
            }
            std::fs::remove_dir_all(&self.dir)
                .map_err(|e| format!("{}: {e}", self.dir.display()))?;
        }
        let r = self.start_clone();
        if r.is_err() {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
        r
    }

    fn start_clone(&self) -> Result<(), String> {
        foremain_sys::fsx::ensure_private_dir(&self.dir)
            .map_err(|e| format!("{}: {e}", self.dir.display()))?;
        self.git(&["init", "-q"])?;
        self.git(&["remote", "add", "origin", &self.repo])?;
        self.git(&["config", "user.name", &self.machine])?;
        let email = format!("{}@fleet.foremain.invalid", self.machine);
        self.git(&["config", "user.email", &email])?;
        if self.fetch()? {
            self.git(&["checkout", "-q", "-B", &self.branch, &self.remote_ref()])?;
        } else {
            self.git(&["checkout", "-q", "--orphan", &self.branch])?;
            self.git(&[
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "fleet: start the store",
            ])?;
        }
        Ok(())
    }

    /// Fetch the branch; false when the remote does not have it yet.
    fn fetch(&self) -> Result<bool, String> {
        let spec = format!("+refs/heads/{0}:refs/remotes/origin/{0}", self.branch);
        match foremain_git::git(
            ["fetch", "-q", "origin", &spec],
            Some(&self.dir),
            GIT_TIMEOUT,
        ) {
            Outcome::Success(_) => Ok(true),
            Outcome::Failed(o) if o.stderr.contains("couldn't find remote ref") => Ok(false),
            other => Err(crate::tools::common::describe("git fetch", &other)),
        }
    }

    /// Fetch, commit this machine's changes on the fetched tip and push;
    /// on a rejected push, fetch and replay again, up to three attempts.
    pub fn sync(&self) -> Result<Synced, String> {
        self.ensure()?;
        self.git(&["add", "-A"])?;
        if !self.git(&["status", "--porcelain"])?.trim().is_empty() {
            let msg = format!("fleet: {}", self.machine);
            self.git(&["commit", "-q", "-m", &msg])?;
        }
        let mut dropped: Vec<String> = Vec::new();
        for attempt in 1..=ATTEMPTS {
            let on_remote = self.fetch()?;
            if on_remote {
                let base = self.remote_ref();
                for d in self.rebase_onto(&base)? {
                    if !dropped.contains(&d) {
                        dropped.push(d);
                    }
                }
                let ahead = self.git(&["rev-list", "--count", &format!("{base}..HEAD")])?;
                if ahead.trim() == "0" {
                    return Ok(Synced {
                        pushed: false,
                        attempts: attempt - 1,
                        dropped,
                    });
                }
            }
            let dest = format!("HEAD:refs/heads/{}", self.branch);
            match foremain_git::git(
                ["push", "-q", "origin", &dest],
                Some(&self.dir),
                GIT_TIMEOUT,
            ) {
                Outcome::Success(_) => {
                    return Ok(Synced {
                        pushed: true,
                        attempts: attempt,
                        dropped,
                    });
                }
                Outcome::Failed(o) if rejected(&o.stderr) && attempt < ATTEMPTS => {}
                other => return Err(crate::tools::common::describe("git push", &other)),
            }
        }
        Err(format!(
            "git push: rejected {ATTEMPTS} times\nwhy: other machines kept pushing to {} first\nfix: run foremain fleet sync again",
            self.branch
        ))
    }
}

impl Store {
    /// Replay this machine's commits on `base`, settling every conflict
    /// (design 45.2): the remote's version of the file wins, so the
    /// machine that pushed first keeps its write, except that of two
    /// versions of a move record an applied one wins over a proposed one.
    /// A replay never stops half done, so one conflict never wedges later
    /// syncs. Returns the files whose local change was dropped.
    fn rebase_onto(&self, base: &str) -> Result<Vec<String>, String> {
        let mut dropped = Vec::new();
        let mut step = self.git(&["rebase", "-q", base]);
        for _ in 0..256 {
            let Err(e) = step else {
                return Ok(dropped);
            };
            let conflicted = self
                .git(&["diff", "--name-only", "--diff-filter=U"])
                .unwrap_or_default();
            let paths: Vec<String> = conflicted
                .lines()
                .filter(|l| !l.is_empty())
                .map(str::to_owned)
                .collect();
            if paths.is_empty() {
                let _ = self.git(&["rebase", "--abort"]);
                return Err(e);
            }
            for p in &paths {
                // During a rebase, stage 2 ("ours") is the remote's side and
                // stage 3 ("theirs") this machine's commit.
                let keep_local = p.starts_with("moves/") && {
                    let state = |stage: &str| {
                        self.git(&["show", &format!(":{stage}:{p}")])
                            .ok()
                            .and_then(|t| serde_norway::from_str::<fleet::Move>(&t).ok())
                            .map(|m| m.state)
                    };
                    state("3") == Some(fleet::MoveState::Applied)
                        && state("2") == Some(fleet::MoveState::Proposed)
                };
                let side = if keep_local { "--theirs" } else { "--ours" };
                if self.git(&["checkout", side, "--", p]).is_ok() {
                    self.git(&["add", "--", p])?;
                } else {
                    self.git(&["rm", "-q", "--", p])?;
                }
                if !keep_local {
                    dropped.push(p.clone());
                }
            }
            let staged = self.git(&["diff", "--cached", "--name-only"])?;
            step = if staged.trim().is_empty() {
                self.git(&["rebase", "--skip"])
            } else {
                self.git(&["-c", "core.editor=true", "rebase", "--continue"])
            };
        }
        let _ = self.git(&["rebase", "--abort"]);
        Err("git rebase: did not finish".to_owned())
    }

    /// `machines/<machine>.json` in this clone.
    fn machine_path(&self, machine: &str) -> PathBuf {
        self.dir.join("machines").join(format!("{machine}.json"))
    }

    /// Write this machine's heartbeat into the clone (the next sync pushes
    /// it).
    pub fn write_heartbeat(&self, file: &MachineFile) -> Result<(), String> {
        let path = self.machine_path(&self.machine);
        let text = serde_json::to_string_pretty(file).map_err(|e| e.to_string())? + "\n";
        foremain_sys::fsx::ensure_private_dir(path.parent().unwrap_or(&self.dir))
            .map_err(|e| e.to_string())?;
        foremain_sys::fsx::write_atomic(
            &path,
            text.as_bytes(),
            foremain_sys::fsx::Mode::Private,
            foremain_sys::fsx::Durability::Atomic,
        )
        .map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Every machine's heartbeat in this clone, by name; a file that does
    /// not parse is skipped.
    pub fn machines(&self) -> Vec<MachineFile> {
        let Ok(rd) = std::fs::read_dir(self.dir.join("machines")) else {
            return Vec::new();
        };
        let mut out: Vec<MachineFile> = rd
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
            .filter_map(|e| std::fs::read(e.path()).ok())
            .filter_map(|b| serde_json::from_slice::<MachineFile>(&b).ok())
            .collect();
        out.sort_by(|a, b| a.machine.cmp(&b.machine));
        out
    }

    /// This machine's own heartbeat time, when it has written one.
    pub fn own_heartbeat_at(&self) -> Option<i64> {
        let b = std::fs::read(self.machine_path(&self.machine)).ok()?;
        serde_json::from_slice::<MachineFile>(&b).ok().map(|f| f.at)
    }
}

impl Store {
    /// `lanes/<lane>/` in this clone.
    pub fn lane_dir(&self, lane: &str) -> PathBuf {
        self.dir.join("lanes").join(lane)
    }

    fn lease_path(&self, lane: &str) -> PathBuf {
        self.lane_dir(lane).join("lease.yaml")
    }

    /// The lane's lease in this clone; `Ok(None)` when it has none.
    pub fn read_lease(&self, lane: &str) -> Result<Option<Lease>, String> {
        let path = self.lease_path(lane);
        match std::fs::read_to_string(&path) {
            Ok(t) => {
                let l: Lease =
                    serde_norway::from_str(&t).map_err(|e| format!("{}: {e}", path.display()))?;
                if l.lane != lane {
                    return Err(format!(
                        "{}: names lane {:?}, not {lane}\nwhy: a lease is used only from the directory of its own lane, so its lane never names a path elsewhere (design 45.4)\nfix: correct or remove that file in the fleet store's repository, then foremain fleet sync",
                        path.display(),
                        l.lane
                    ));
                }
                Ok(Some(l))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    /// Write a lease into the clone (the next sync pushes it).
    pub fn write_lease(&self, lease: &Lease) -> Result<(), String> {
        if !fleet::lane_name_ok(&lease.lane) {
            return Err(format!("{:?} cannot name a lane", lease.lane));
        }
        let path = self.lease_path(&lease.lane);
        let text = serde_norway::to_string(lease).map_err(|e| e.to_string())?;
        foremain_sys::fsx::ensure_private_dir(&self.lane_dir(&lease.lane))
            .map_err(|e| e.to_string())?;
        foremain_sys::fsx::write_atomic(
            &path,
            text.as_bytes(),
            foremain_sys::fsx::Mode::Private,
            foremain_sys::fsx::Durability::Atomic,
        )
        .map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Remove a lane's lease from the clone.
    pub fn remove_lease(&self, lane: &str) -> Result<(), String> {
        let path = self.lease_path(lane);
        std::fs::remove_file(&path).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Every lease in this clone, by lane; a file that does not parse is
    /// skipped.
    pub fn leases(&self) -> Vec<Lease> {
        self.read_leases().leases
    }

    /// [`Store::leases`] with what could not be read. A lane without a
    /// lease file, and one named otherwise than its folder, is no fault.
    pub fn read_leases(&self) -> Leases {
        use std::io::ErrorKind::{NotADirectory, NotFound};
        let mut out = Leases::default();
        let dir = self.dir.join("lanes");
        let rd = match std::fs::read_dir(&dir) {
            Ok(rd) => rd,
            Err(e) => {
                if e.kind() != NotFound {
                    out.unread.push((None, format!("{}: {e}", dir.display())));
                }
                return out;
            }
        };
        for e in rd {
            let e = match e {
                Ok(e) => e,
                Err(e) => {
                    out.unread.push((None, format!("{}: {e}", dir.display())));
                    continue;
                }
            };
            let lane = e.file_name().to_string_lossy().into_owned();
            let path = e.path().join("lease.yaml");
            let read = match std::fs::read_to_string(&path) {
                Err(e) if matches!(e.kind(), NotFound | NotADirectory) => continue,
                Err(e) => Err(e.to_string()),
                Ok(t) => serde_norway::from_str::<Lease>(&t).map_err(|e| e.to_string()),
            };
            match read {
                Ok(l) if fleet::lane_name_ok(&l.lane) && l.lane == lane => out.leases.push(l),
                Ok(_) => {}
                Err(e) => out
                    .unread
                    .push((Some(lane), format!("{}: {e}", path.display()))),
            }
        }
        out.leases.sort_by(|a, b| a.lane.cmp(&b.lane));
        out.unread.sort();
        out
    }

    /// Renew every lease this machine holds whose lane has a session in
    /// `rows` (design 45.4): the session the lease names, or one whose tab
    /// or label is the lane's name. Returns the lanes renewed.
    pub fn renew_leases(&self, rows: &[Row], now: i64, ttl: i64) -> Result<Vec<String>, String> {
        let mut renewed = Vec::new();
        for mut l in self.leases() {
            if l.owner != self.machine || !lane_has_session(&l, rows) {
                continue;
            }
            l.renew(now, ttl);
            self.write_lease(&l)?;
            renewed.push(l.lane);
        }
        Ok(renewed)
    }
}

/// The leases of a clone.
#[derive(Debug, Clone, Default)]
pub struct Leases {
    /// Those that were read, by lane.
    pub leases: Vec<Lease>,
    /// The lane of each that could not be read, and why; no lane when the
    /// folder of all of them could not.
    pub unread: Vec<(Option<String>, String)>,
}

/// True when one of `rows` carries the lease's lane.
pub fn lane_has_session(l: &Lease, rows: &[Row]) -> bool {
    rows.iter().any(|r| {
        l.session
            .as_deref()
            .is_some_and(|s| r.session_id == s || r.tab.as_deref() == Some(s))
            || r.tab.as_deref() == Some(l.lane.as_str())
            || r.label == l.lane
    })
}

/// True when a push was refused because the remote moved on.
fn rejected(stderr: &str) -> bool {
    [
        "[rejected]",
        "non-fast-forward",
        "fetch first",
        "stale info",
    ]
    .iter()
    .any(|w| stderr.contains(w))
}

fn git_in(dir: &Path, args: &[&str]) -> Result<String, String> {
    crate::tools::common::git_t(dir, args, GIT_TIMEOUT)
}

/// The store the command's surroundings configure, or the refusal.
fn store_of(ctx: &Ctx) -> Result<Store, String> {
    store_and_config(ctx).map(|(s, _)| s)
}

/// The store and the `fleet` section, or the refusal.
pub fn store_and_config(ctx: &Ctx) -> Result<(Store, FleetConfig), String> {
    let config = config_of(ctx)?;
    let machine = crate::sessions::ctx::machine_name(&ctx.bus_env());
    let store = Store::from_config(&config, &ctx.vars, &machine)?.ok_or_else(|| {
        "the fleet store is not configured\nwhy: fleet.repo names the git remote that holds it (design 45.9)\nfix: set fleet.repo in config.yaml to a remote every machine can push to".to_owned()
    })?;
    Ok((store, config))
}

/// Refused unless `branch` is a name git gives a branch: it does not
/// start with `-`, and `git check-ref-format refs/heads/<branch>` passes
/// (no `..`, `@{`, control characters, ...). A lease's branches come from
/// the shared store and reach `git checkout` (design 45.4).
pub fn branch_name_ok(dir: &Path, branch: &str) -> Result<(), String> {
    let valid = !branch.starts_with('-')
        && crate::tools::common::git_t(
            dir,
            &["check-ref-format", &format!("refs/heads/{branch}")],
            Duration::from_secs(10),
        )
        .is_ok();
    if valid {
        Ok(())
    } else {
        Err(format!(
            "{branch:?} is not a branch name\nwhy: a lease's branches are checked out and pushed by name on other machines (design 45.4)\nfix: name the branch as git would: git check-ref-format --branch <name>"
        ))
    }
}

/// The store a git hook or `forge pr create` sees: from the caller's user
/// config and the machine name in `vars`; `None` when it is not configured.
fn store_for_hook(user: &foremain_core::user_config::UserConfig, vars: &Vars) -> Option<Store> {
    let config = user.parse_section::<FleetConfig>("fleet").ok()??;
    let machine = crate::sessions::ctx::machine_name(&foremain_bus::env::Env::from_vars(vars));
    Store::from_config(&config, vars, &machine).ok()?
}

/// Why `branch` of the repository at `remote_url` may not be pushed or
/// get a pull request from this machine: a lane leased to another machine
/// lists it (design 45.4). Read from this machine's clone, as of its last
/// sync; `None` when nothing stands in the way. `user` is the caller's
/// user config, read once through its context.
pub fn branch_refusal(
    user: &foremain_core::user_config::UserConfig,
    vars: &Vars,
    remote_url: &str,
    branch: &str,
) -> Option<String> {
    let store = store_for_hook(user, vars)?;
    let now = i64::try_from(crate::tools::common::now_secs()).unwrap_or(i64::MAX);
    let l = store
        .leases()
        .into_iter()
        .find(|l| l.lists_branch(remote_url, branch))?;
    if l.owner != store.machine {
        return Some(format!(
            "lane {} lists {branch}, and {} holds that lane's lease (generation {}, expires {})\nwhy: one machine works a lane at a time; this is the fleet store as of this machine's last sync (design 45.4)\nfix: foremain lane show {}; once the lease has expired, foremain lane take {} takes it here",
            l.lane, l.owner, l.generation, l.expires_at, l.lane, l.lane
        ));
    }
    if l.expired(now) {
        return Some(format!(
            "lane {} lists {branch}, and this machine's lease on it expired at {}\nwhy: while a lease is expired another machine may have taken the lane; a machine checks the lease before it resumes (design 45.4)\nfix: foremain fleet sync, then foremain lane take {} renews it when no other machine took it",
            l.lane, l.expires_at, l.lane
        ));
    }
    None
}

/// The refusal of a push whose pre-push standard input is `refs`, to the
/// remote at `remote_url`. The hook has no command context: it reads the
/// user config once, and only when the push names a branch.
pub fn push_refusal(vars: &Vars, remote_url: &str, refs: &[u8]) -> Option<String> {
    let refs = String::from_utf8_lossy(refs);
    let mut branches = refs
        .lines()
        .filter_map(|line| line.split_whitespace().nth(2)?.strip_prefix("refs/heads/"));
    let first = branches.next()?;
    let user = crate::user_config::load(vars).or_default();
    std::iter::once(first)
        .chain(branches)
        .find_map(|branch| branch_refusal(&user, vars, remote_url, branch))
}

fn config_of(ctx: &Ctx) -> Result<FleetConfig, String> {
    Ok(ctx
        .user_config()
        .required()?
        .parse_section::<FleetConfig>("fleet")?
        .unwrap_or_default())
}

/// One machine's line in `fleet status`.
#[derive(Debug, Clone, serde::Serialize)]
struct MachineStatus {
    machine: String,
    state: &'static str,
    heard_secs_ago: Option<i64>,
    sessions: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    capacity: Option<fleet::Capacity>,
}

/// The fleet as this clone sees it: every machine with a heartbeat, and
/// every machine of `sessions.machines` that has none (`never heard`).
fn fleet_status(
    store: &Store,
    configured: &[String],
    now: i64,
    severed_after: i64,
) -> Vec<MachineStatus> {
    let files = store.machines();
    let mut out: Vec<MachineStatus> = files
        .iter()
        .map(|f| {
            let (state, age) = match fleet::liveness(f.at, now, severed_after) {
                Liveness::Live(a) => ("live", a),
                Liveness::Severed(a) => ("severed", a),
            };
            MachineStatus {
                machine: f.machine.clone(),
                state,
                heard_secs_ago: Some(age),
                sessions: f.top.sessions.len(),
                capacity: f.capacity.clone(),
            }
        })
        .collect();
    for m in configured {
        if !files.iter().any(|f| &f.machine == m) {
            out.push(MachineStatus {
                machine: m.clone(),
                state: "never heard",
                heard_secs_ago: None,
                sessions: 0,
                capacity: None,
            });
        }
    }
    out.sort_by(|a, b| a.machine.cmp(&b.machine));
    out
}

fn status_cmd(m: &ArgMatches, ctx: &Ctx, store: &Store, io: &mut Io<'_>) -> u8 {
    let config = match config_of(ctx) {
        Ok(c) => c,
        Err(e) => {
            say!(io.err, "foremain fleet status: {e}");
            return 1;
        }
    };
    let severed_after = match config.durations() {
        Ok(d) => d.severed_after,
        Err(e) => {
            say!(io.err, "foremain fleet status: {e}");
            return 1;
        }
    };
    let configured =
        crate::sessions::ctx::load_config(ctx.user_config()).map_or_default(|c| c.machines);
    let rows = fleet_status(store, &configured, ctx.now.unix, severed_after);
    if m.get_flag("json") {
        crate::output::write_json(
            io.out,
            &crate::output::stamped(
                foremain_core::schema::Output::FleetStatus,
                &serde_json::json!({ "machines": rows }),
            ),
        );
        return 0;
    }
    if rows.is_empty() {
        say!(io.out, "fleet: no machine has written a heartbeat yet");
    }
    for mv in store.moves() {
        if let Some(first) = crate::fleet_failover::describe(&mv).first() {
            say!(io.out, "{first}");
        }
    }
    for r in store.unfolded() {
        let folded = store.folded(&r.lane);
        for b in r.branches.iter().filter(|b| !folded.contains(&b.sha)) {
            say!(
                io.out,
                "rescue {}: lane {} from {}, {} commit(s), not folded in by {}",
                b.branch,
                r.lane,
                r.machine,
                b.commits.len(),
                if r.new_owner.is_empty() {
                    "its holder"
                } else {
                    r.new_owner.as_str()
                }
            );
        }
    }
    for r in &rows {
        let heard = r.heard_secs_ago.map_or_else(
            || "never heard".to_owned(),
            |a| {
                format!(
                    "heard {} ago",
                    foremain_core::session_view::ago(ctx.now.unix, ctx.now.unix - a)
                )
            },
        );
        let room = r.capacity.as_ref().map_or_else(String::new, |c| {
            format!(
                " · {} of {} slot(s) free · {} GiB free{}",
                c.free_slots(),
                c.slots,
                c.free_disk_gib,
                if c.critical {
                    " · headroom critical"
                } else {
                    ""
                }
            )
        });
        say!(
            io.out,
            "{:<16} {:<11} {heard} · {} session(s){room}",
            r.machine,
            r.state,
            r.sessions
        );
    }
    0
}

fn failover_cmd(m: &ArgMatches, ctx: &Ctx, store: &Store, io: &mut Io<'_>) -> u8 {
    let r = (|| -> Result<Vec<String>, String> {
        let config = config_of(ctx)?;
        let sctx = crate::sessions::ctx::Ctx::from_repo(ctx)?;
        store.sync()?;
        let out = match m.subcommand() {
            Some(("plan", pm)) => {
                let machine = pm.get_one::<String>("machine").map_or("", String::as_str);
                let mut mv = crate::fleet_failover::propose(&sctx, store, &config, machine)?;
                let mut lines = Vec::new();
                if config.auto_approve {
                    store.write_move(&mv)?;
                    let (applied, notes) =
                        crate::fleet_failover::apply(store, &config, &mv.id, "auto", ctx.now.unix)?;
                    lines.extend(crate::fleet_failover::describe(&applied));
                    lines.extend(notes);
                } else {
                    mv.ask = Some(crate::fleet_failover::raise_ask(&sctx, &mv)?);
                    store.write_move(&mv)?;
                    lines.extend(crate::fleet_failover::describe(&mv));
                    lines.push(format!(
                        "approve: answer ask {} with approve, or run foremain fleet failover apply {}",
                        mv.ask.as_deref().unwrap_or("?"),
                        mv.id
                    ));
                }
                lines
            }
            Some(("apply", am)) => {
                let id = am.get_one::<String>("id").map_or("", String::as_str);
                let by = format!("foremain fleet failover apply on {}", store.machine);
                let (applied, notes) =
                    crate::fleet_failover::apply(store, &config, id, &by, ctx.now.unix)?;
                let mut lines = crate::fleet_failover::describe(&applied);
                lines.extend(notes);
                lines
            }
            _ => return Err("a verb: plan or apply".into()),
        };
        store.sync()?;
        Ok(out)
    })();
    match r {
        Ok(lines) => {
            for l in lines {
                say!(io.out, "{l}");
            }
            0
        }
        Err(e) => {
            say!(io.err, "foremain fleet failover: {e}");
            1
        }
    }
}

/// Run `foremain fleet <verb>`.
pub fn run(m: &ArgMatches, ctx: &Ctx, io: &mut Io<'_>) -> u8 {
    let store = match store_of(ctx) {
        Ok(s) => s,
        Err(e) => {
            say!(io.err, "foremain fleet: {e}");
            return 1;
        }
    };
    match m.subcommand() {
        Some(("status", sm)) => status_cmd(sm, ctx, &store, io),
        Some(("failover", fm)) => failover_cmd(fm, ctx, &store, io),
        Some(("sync", _)) => sync_cmd(ctx, &store, io),
        _ => run_verb(m, &store, io),
    }
}

/// `fleet sync`: one sync, with the return check around it (design 45.6).
fn sync_cmd(ctx: &Ctx, store: &Store, io: &mut Io<'_>) -> u8 {
    let _lock = match store.return_lock() {
        Ok(l) => l,
        Err(e) => {
            say!(io.err, "foremain fleet sync: {e}");
            return 1;
        }
    };
    let before = crate::fleet_return::held_before_sync(store);
    let code = run_verb_named("sync-plain", store, io);
    if code != 0 {
        return code;
    }
    let rows = crate::sessions::ctx::Ctx::from_repo(ctx).map_or_else(
        |_| Vec::new(),
        |s| crate::sessions::top::local_rows(&s, crate::sessions::accounts::read(&s).as_ref()),
    );
    match crate::fleet_return::check_after_sync(store, &before, &rows, ctx.now.unix) {
        Ok(lines) => {
            for l in lines {
                say!(io.out, "{l}");
            }
            0
        }
        Err(e) => {
            say!(io.err, "foremain fleet sync: {e}");
            1
        }
    }
}

fn run_verb(m: &ArgMatches, store: &Store, io: &mut Io<'_>) -> u8 {
    run_verb_named(m.subcommand_name().unwrap_or(""), store, io)
}

fn run_verb_named(verb: &str, store: &Store, io: &mut Io<'_>) -> u8 {
    match verb {
        "path" => {
            say!(io.out, "{}", store.dir.display());
            0
        }
        "sync-plain" => match store.sync() {
            Ok(s) => {
                for d in &s.dropped {
                    say!(
                        io.out,
                        "fleet: another machine's version of {d} won; this machine's change to it was dropped"
                    );
                }
                if s.pushed {
                    say!(
                        io.out,
                        "fleet: pushed to {} ({} attempt(s))",
                        store.branch,
                        s.attempts
                    );
                } else {
                    say!(io.out, "fleet: up to date with {}", store.branch);
                }
                0
            }
            Err(e) => {
                say!(io.err, "foremain fleet sync: {e}");
                1
            }
        },
        _ => 2,
    }
}

/// The keeper's pass (design 45.2, 45.3), every 60 seconds when the
/// store is configured: write this machine's heartbeat when the last one
/// is `fleet.heartbeat` old, then sync. Returns a line for the keeper's
/// log when something failed.
pub fn keeper_pass(ctx: &crate::sessions::ctx::Ctx) -> Option<String> {
    let config = match ctx
        .user_config()
        .or_default()
        .parse_section::<FleetConfig>("fleet")
    {
        Ok(c) => c.unwrap_or_default(),
        Err(e) => return Some(format!("fleet: {e}")),
    };
    let store = match Store::from_config(&config, ctx.env.vars(), &ctx.machine) {
        Ok(Some(s)) => s,
        Ok(None) => return None,
        Err(e) => return Some(format!("fleet: {e}")),
    };
    let d = match config.durations() {
        Ok(d) => d,
        Err(e) => return Some(format!("fleet: {e}")),
    };
    if let Err(e) = store.ensure() {
        return Some(format!("fleet: {e}"));
    }
    if store
        .own_heartbeat_at()
        .is_none_or(|at| ctx.now - at >= d.heartbeat)
    {
        // Leases are renewed as the remote has them, so a lease another
        // machine took while this one was away is not renewed here.
        let lock = match store.return_lock() {
            Ok(l) => l,
            Err(e) => return Some(format!("fleet: {e}")),
        };
        let before = crate::fleet_return::held_before_sync(&store);
        if let Err(e) = store.sync() {
            return Some(format!("fleet: {e}"));
        }
        let cache = crate::sessions::accounts::read(ctx);
        let rows = crate::sessions::top::local_rows(ctx, cache.as_ref());
        match crate::fleet_return::check_after_sync(&store, &before, &rows, ctx.now) {
            Ok(lines) => lines.iter().for_each(|l| eprintln!("keeper: fleet: {l}")),
            Err(e) => return Some(format!("fleet: {e}")),
        }
        drop(lock);
        let file = heartbeat_of(ctx, &config, &store);
        if let Err(e) = store.write_heartbeat(&file) {
            return Some(format!("fleet: {e}"));
        }
        if let Err(e) = store.renew_leases(&file.top.sessions, ctx.now, d.lease_ttl) {
            return Some(format!("fleet: {e}"));
        }
        for l in crate::fleet_failover::keeper_pass(ctx, &config, &store, &file.top.sessions) {
            eprintln!("keeper: {l}");
        }
        for l in crate::fleet_return::notify_holders(ctx, &store, &file.top.sessions) {
            eprintln!("keeper: {l}");
        }
    }
    store.sync().err().map(|e| format!("fleet: {e}"))
}

/// A session row as a heartbeat carries it: its text through the
/// redaction of design 39.6, since the store is a git branch whose history
/// keeps every version (45.10).
pub fn redacted(r: Row) -> Row {
    // Every string, as the phone surface redacts its output (serve), then
    // the fields that name the session rather than describe it put back.
    let Ok(mut v) = serde_json::to_value(&r) else {
        return r;
    };
    foremain_core::redact::json_strings(&mut v, &foremain_core::redact::text);
    let Ok(mut out) = serde_json::from_value::<Row>(v) else {
        return r;
    };
    out.machine = r.machine;
    out.harness = r.harness;
    out.session_id = r.session_id;
    out.account = r.account;
    out
}

/// The store and `fleet.severed_after` for `top`; `None` when the store
/// is not configured or the config does not parse.
pub fn store_for_top(ctx: &crate::sessions::ctx::Ctx) -> Option<(Store, i64)> {
    let config = ctx
        .user_config()
        .or_default()
        .parse_section::<FleetConfig>("fleet")
        .ok()??;
    let severed_after = config.durations().ok()?.severed_after;
    let store = Store::from_config(&config, ctx.env.vars(), &ctx.machine).ok()??;
    Some((store, severed_after))
}

/// This machine's heartbeat now: what `top --json` prints here, and its
/// capacity.
pub fn heartbeat_of(
    ctx: &crate::sessions::ctx::Ctx,
    config: &FleetConfig,
    store: &Store,
) -> MachineFile {
    let lanes = store
        .leases()
        .iter()
        .filter(|l| l.owner == store.machine && !l.expired(ctx.now))
        .count();
    heartbeat_with(ctx, config.slots, lanes)
}

/// This machine's heartbeat with `lanes` held: [`heartbeat_of`] without
/// a store, for a machine that has none (design 46).
pub fn heartbeat_with(
    ctx: &crate::sessions::ctx::Ctx,
    slots: Option<u32>,
    lanes: usize,
) -> MachineFile {
    let cache = crate::sessions::accounts::read(ctx);
    let sessions: Vec<_> = crate::sessions::top::local_rows(ctx, cache.as_ref())
        .into_iter()
        .map(redacted)
        .collect();
    let resources = crate::peripheral::resources::sample(&ctx.state, ctx.now);
    let accounts = cache.as_ref().map_or_else(Vec::new, |c| {
        crate::sessions::limits::rooms(c, &[])
            .into_iter()
            .map(|r| fleet::AccountRoom {
                sessions: sessions
                    .iter()
                    .filter(|s| s.account.as_deref() == Some(r.name.as_str()))
                    .count(),
                name: r.name,
                used_percent: r.used_percent,
                maxed: r.maxed,
            })
            .collect()
    });
    let capacity = capacity_of(&resources, &ctx.home, slots, lanes, accounts);
    MachineFile {
        schema_version: fleet::MACHINE_SCHEMA_VERSION,
        machine: ctx.machine.clone(),
        at: ctx.now,
        top: foremain_core::session_view::Snapshot {
            schema_version: foremain_core::session_view::SCHEMA_VERSION,
            machine: ctx.machine.clone(),
            sessions,
            resources: Some(resources),
        },
        capacity: Some(capacity),
    }
}

/// A machine's capacity from its resources (design 45.7): the slots
/// configured or a quarter of its cores, the lanes it holds, the free disk
/// of the filesystem holding `home`, and whether any headroom item is
/// critical.
pub fn capacity_of(
    res: &foremain_core::peripheral_resources::Resources,
    home: &Path,
    slots: Option<u32>,
    lanes: usize,
    accounts: Vec<fleet::AccountRoom>,
) -> fleet::Capacity {
    use foremain_core::peripheral_resources::Level;
    let home = home.to_string_lossy();
    let disk = res
        .disks
        .iter()
        .filter(|d| d.mount == "/" || home == d.mount || home.starts_with(&format!("{}/", d.mount)))
        .max_by_key(|d| d.mount.len());
    fleet::Capacity {
        slots: slots.unwrap_or_else(|| fleet::default_slots(res.cores)),
        lanes: u32::try_from(lanes).unwrap_or(u32::MAX),
        free_disk_gib: disk.map_or(0, |d| d.available >> 30),
        disk_unread: disk.is_none(),
        critical: res.headroom().iter().any(|i| i.level == Level::Critical),
        load_per_core: if res.cores > 0 {
            res.load5 / f64::from(res.cores)
        } else {
            0.0
        },
        accounts,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rejected_push_is_told_apart_from_other_failures() {
        assert!(rejected(
            " ! [rejected]        HEAD -> foremain/fleet (fetch first)"
        ));
        assert!(rejected(
            "error: failed to push some refs\nhint: non-fast-forward"
        ));
        assert!(!rejected("fatal: could not read from remote repository"));
    }

    #[test]
    fn no_repo_means_no_store_and_a_bad_machine_name_is_refused() {
        let vars = Vars::from_pairs([("HOME", "/h")]);
        let none = FleetConfig::default();
        assert!(Store::from_config(&none, &vars, "m").unwrap().is_none());
        let some = FleetConfig {
            repo: Some("/r.git".into()),
            ..FleetConfig::default()
        };
        let s = Store::from_config(&some, &vars, "host-a").unwrap().unwrap();
        assert_eq!(s.dir, PathBuf::from("/h/.local/state/foremain/fleet"));
        assert!(Store::from_config(&some, &vars, "../x").is_err());
    }

    #[test]
    fn leases_skip_a_lease_whose_lane_is_no_lane_name_or_not_its_directory() {
        let t = tempfile::tempdir().unwrap();
        let store = Store {
            dir: t.path().to_path_buf(),
            repo: "/r.git".into(),
            branch: "foremain/fleet".into(),
            machine: "host-a".into(),
        };
        let req = fleet::TakeRequest {
            repo: Some("acme/widgets".into()),
            session: None,
            prs: Vec::new(),
            branches: vec!["track/x".into()],
        };
        let plant = |dir: &str, lane: &str| {
            let (mut l, _) = fleet::take(None, "host-b", "x", &req, 0, 60).unwrap();
            l.lane = lane.into();
            let d = t.path().join("lanes").join(dir);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("lease.yaml"), serde_norway::to_string(&l).unwrap()).unwrap();
        };
        plant("fix-x", "fix-x");
        plant("escape", "../escape");
        plant("other", "fix-y");
        let lanes: Vec<String> = store.leases().into_iter().map(|l| l.lane).collect();
        assert_eq!(lanes, vec!["fix-x".to_owned()]);
        assert_eq!(store.read_leases().unread, []);

        std::fs::write(t.path().join("lanes/fix-x/lease.yaml"), "lane: [").unwrap();
        let read = store.read_leases();
        assert_eq!(read.leases, []);
        assert_eq!(read.unread.len(), 1);
        assert_eq!(read.unread[0].0.as_deref(), Some("fix-x"));
    }

    #[test]
    fn heartbeat_rows_are_redacted() {
        let row: Row = serde_json::from_value(serde_json::json!({
            "machine": "host-a", "harness": "claude-code", "session_id": "s1",
            "label": "x", "state": "idle", "named": false, "cwd": "/w",
            "active": 0, "spoke": 0,
            "last_prompt": "use token ghp_0123456789abcdefghijklmnopqrstuvwxyzAB please",
            "last_said": "ok"
        }))
        .unwrap();
        let mut row = row;
        row.waits = vec![
            serde_json::from_value(serde_json::json!({
                "on": "your answer: paste ghp_0123456789abcdefghijklmnopqrstuvwxyzAB"
            }))
            .unwrap(),
        ];
        let r = redacted(row);
        assert_eq!(
            (r.machine.as_str(), r.session_id.as_str()),
            ("host-a", "s1")
        );
        assert!(
            !r.waits[0].on.contains("ghp_0123456789"),
            "{}",
            r.waits[0].on
        );
        assert!(
            !r.last_prompt.contains("ghp_0123456789"),
            "{}",
            r.last_prompt
        );
    }

    #[test]
    fn a_full_temp_folder_in_memory_makes_the_machine_critical() {
        use foremain_core::peripheral_resources::{Resources, parse_df};
        let at = |free: u64| {
            let r = Resources {
                disks: parse_df(&format!(
                    "h\n/dev/sda1 1000 100 900 10% /\ntmpfs 1000 {} {free} 9% /tmp\n",
                    1000 - free
                )),
                ..Resources::default()
            };
            capacity_of(&r, Path::new("/srv/a"), None, 0, Vec::new()).critical
        };
        assert!(at(20) && !at(500));
    }

    #[test]
    fn capacity_reads_the_disk_under_home_and_a_quarter_of_the_cores() {
        use foremain_core::peripheral_resources::{Disk, Resources};
        let disk = |mount: &str, gib: u64| Disk {
            mount: mount.into(),
            total: 1000 << 30,
            available: gib << 30,
            ..Disk::default()
        };
        let res = Resources {
            cores: 16,
            load5: 4.0,
            disks: vec![disk("/", 50), disk("/data", 300), disk("/database", 1)],
            ..Resources::default()
        };
        let c = capacity_of(&res, Path::new("/data/alice"), None, 1, Vec::new());
        assert_eq!((c.slots, c.lanes, c.free_slots()), (4, 1, 3));
        assert_eq!(c.free_disk_gib, 300);
        assert!((c.load_per_core - 0.25).abs() < 1e-9);
        let c = capacity_of(&res, Path::new("/srv"), Some(2), 0, Vec::new());
        assert_eq!((c.slots, c.free_disk_gib), (2, 50));
        assert!(!c.disk_unread);
        let c = capacity_of(
            &Resources::default(),
            Path::new("/srv"),
            None,
            0,
            Vec::new(),
        );
        assert!(c.disk_unread);
    }
}
