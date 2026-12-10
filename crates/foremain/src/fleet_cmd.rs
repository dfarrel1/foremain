//! `foremain fleet` (design 45): the fleet store, a branch of the team's
//! git remote that every machine keeps a clone of. A machine writes only
//! its own files and the files of lanes it leases, so a sync is fetch,
//! replay this machine's changes on the fetched tip, and a push without
//! force, retried when another machine pushed first (45.2).

use std::path::{Path, PathBuf};
use std::time::Duration;

use clap::{ArgMatches, Command};
use foremain_core::fleet::{self, FleetConfig, Liveness, MachineFile};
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
        for attempt in 1..=ATTEMPTS {
            let on_remote = self.fetch()?;
            if on_remote {
                let base = self.remote_ref();
                if let Err(e) = self.git(&["rebase", "-q", &base]) {
                    let _ = self.git(&["rebase", "--abort"]);
                    return Err(format!(
                        "{e}\nwhy: another machine changed a file this machine also changed; each machine writes only its own files (design 45.2)\nfix: look at the conflict in {} and remove this machine's change to the other machine's file",
                        self.dir.display()
                    ));
                }
                let ahead = self.git(&["rev-list", "--count", &format!("{base}..HEAD")])?;
                if ahead.trim() == "0" {
                    return Ok(Synced {
                        pushed: false,
                        attempts: attempt - 1,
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
    let config = config_of(ctx)?;
    let machine = crate::sessions::ctx::machine_name(&ctx.bus_env());
    Store::from_config(&config, &ctx.vars, &machine)?.ok_or_else(|| {
        "the fleet store is not configured\nwhy: fleet.repo names the git remote that holds it (design 45.9)\nfix: set fleet.repo in config.yaml to a remote every machine can push to".to_owned()
    })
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
        say!(
            io.out,
            "{:<16} {:<11} {heard} · {} session(s)",
            r.machine,
            r.state,
            r.sessions
        );
    }
    0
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
        _ => run_verb(m, &store, io),
    }
}

fn run_verb(m: &ArgMatches, store: &Store, io: &mut Io<'_>) -> u8 {
    match m.subcommand_name() {
        Some("path") => {
            say!(io.out, "{}", store.dir.display());
            0
        }
        Some("sync") => match store.sync() {
            Ok(s) if s.pushed => {
                say!(
                    io.out,
                    "fleet: pushed to {} ({} attempt(s))",
                    store.branch,
                    s.attempts
                );
                0
            }
            Ok(_) => {
                say!(io.out, "fleet: up to date with {}", store.branch);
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
    let loaded = crate::user_config::load(ctx.env.vars());
    let config = match loaded.or_default().parse_section::<FleetConfig>("fleet") {
        Ok(c) => c.unwrap_or_default(),
        Err(e) => return Some(format!("fleet: {e}")),
    };
    let store = match Store::from_config(&config, ctx.env.vars(), &ctx.machine) {
        Ok(Some(s)) => s,
        Ok(None) => return None,
        Err(e) => return Some(format!("fleet: {e}")),
    };
    let every = match config.durations() {
        Ok(d) => d.heartbeat,
        Err(e) => return Some(format!("fleet: {e}")),
    };
    if let Err(e) = store.ensure() {
        return Some(format!("fleet: {e}"));
    }
    if store
        .own_heartbeat_at()
        .is_none_or(|at| ctx.now - at >= every)
    {
        let file = heartbeat_of(ctx);
        if let Err(e) = store.write_heartbeat(&file) {
            return Some(format!("fleet: {e}"));
        }
    }
    store.sync().err().map(|e| format!("fleet: {e}"))
}

/// A session row as a heartbeat carries it: its text through the
/// redaction of design 39.6, since the store is a git branch whose history
/// keeps every version (45.10).
pub fn redacted(r: foremain_core::session_view::Row) -> foremain_core::session_view::Row {
    // Every string, as the phone surface redacts its output (serve), then
    // the fields that name the session rather than describe it put back.
    let Ok(mut v) = serde_json::to_value(&r) else {
        return r;
    };
    foremain_core::redact::json_strings(&mut v, &foremain_core::redact::text);
    let Ok(mut out) = serde_json::from_value::<foremain_core::session_view::Row>(v) else {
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
    let config = crate::user_config::load(ctx.env.vars())
        .or_default()
        .parse_section::<FleetConfig>("fleet")
        .ok()??;
    let severed_after = config.durations().ok()?.severed_after;
    let store = Store::from_config(&config, ctx.env.vars(), &ctx.machine).ok()??;
    Some((store, severed_after))
}

/// This machine's heartbeat now: what `top --json` prints here.
pub fn heartbeat_of(ctx: &crate::sessions::ctx::Ctx) -> MachineFile {
    let cache = crate::sessions::accounts::read(ctx);
    MachineFile {
        schema_version: fleet::MACHINE_SCHEMA_VERSION,
        machine: ctx.machine.clone(),
        at: ctx.now,
        top: foremain_core::session_view::Snapshot {
            schema_version: foremain_core::session_view::SCHEMA_VERSION,
            machine: ctx.machine.clone(),
            sessions: crate::sessions::top::local_rows(ctx, cache.as_ref())
                .into_iter()
                .map(redacted)
                .collect(),
            resources: Some(crate::peripheral::resources::sample(&ctx.state, ctx.now)),
        },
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
    fn heartbeat_rows_are_redacted() {
        let row: foremain_core::session_view::Row = serde_json::from_value(serde_json::json!({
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
}
